//! Brushed strokes and symbol-instance staining in the renderer.
//!
//! A stroke with `brush: Some(name)` is painted as the filled art `vectorcraft_brush::stroke_pieces`
//! generates. Pieces are cached per (node id, stroke item, path) and validated by the path, the
//! stroke layer, the brush definition (an `Arc` from the per-frame parsed library) and, in the previews of
//! overprints and separations, the inks they show, so edits to any of them regenerate the art and nothing else does. The copies of an object that share its id
//! (symbol instances, inline graphics, repeat copies) have their own paths, so each keeps its own
//! pieces. The pieces keep their `Arc`s while they are cached, so their stroke outlines, live-effect
//! geometry and the evaluations of live objects come from the renderer's caches too. Brush art
//! leaves out the symbol instances and pattern paints whose art draws a brushed stroke, so when
//! the art of a symbol or pattern changes, the pieces of brushes and strokes that can show one are
//! made again. The pieces made for the last two sets of symbols and patterns are kept.

use std::cell::Cell;
use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::{Arc, Weak};

use craft_geom::{BezPath, PathEl, Point, Rect};
use vectorcraft_brush::{Brush, BrushKind};
use vectorcraft_color::{Swatch, SwatchGroup};
use vectorcraft_doc::overprint::DiscardWhite;
use vectorcraft_doc::{AppearanceItem, Document, Node, NodeKind, Shared, StrokeLayer, SymbolBoxes, brush_room::Reshaping};
use vello_cpu::RenderContext;

use crate::effects::BrushArtBaker;
use crate::frame::InlineSizes;
use crate::lru::{self, FrameCache};
use crate::node_checks::HeldThreeD;
use crate::proof::Separation;
use crate::{Frame, Renderer};

pub(crate) struct Entry {
    path: BezPath,
    stroke: StrokeLayer,
    brush: Arc<Brush>,
    pieces: Arc<Vec<Arc<Node>>>,
    /// The definitions the pieces were made with, when they can show symbol or pattern art
    /// ([`shows_definitions`]).
    definitions: Option<Arc<Definitions>>,
    /// The inline bounds used to lay out type before placing the pieces.
    inlines: InlineSizes,
    /// The plates of Separations Preview the pieces were separated for. Other plates take pieces of
    /// their own.
    separation: Option<Separation>,
    /// The whites that knock out in the art of an overprinting stroke ([`shows_overprinting`]).
    overprints: Option<Arc<DiscardWhite>>,
    /// Whether the art of an overprinting stroke holds one of those whites.
    knocks_out: bool,
    /// The cuts at the stroke limit counted while the pieces were made. Each use of the entry counts
    /// them again ([`add_brush_cuts`]).
    brush_cuts: u64,
}

/// Counts `n` more brush strokes cut at the limit ([`vectorcraft_brush::strokes_cut`]), for art
/// drawn from a cache.
pub(crate) fn add_brush_cuts(n: u64) {
    vectorcraft_brush::restore_strokes_cut(vectorcraft_brush::strokes_cut().wrapping_add(n));
}

/// What [`Renderer::brush_pieces`] gives.
struct BrushPieces {
    pieces: Arc<Vec<Arc<Node>>>,
    /// Whether the cache keeps the pieces.
    kept: bool,
    /// [`Entry::knocks_out`].
    knocks_out: bool,
}

/// Whether the art of stroke `st`'s brush shows overprinting: each paint of the art then darkens what is
/// below it ([`crate::effects::darken_overprinting_art`]), not the art as a whole. The stroke is marked in the
/// previews of overprints and in a document that prints them simulated
/// ([`vectorcraft_doc::overprint::darken_overprints`]). Not that of a stroke whose brush draws in its paint, a
/// white that Discard White Overprint knocks out.
fn shows_overprinting(st: &StrokeLayer) -> bool {
    st.darkened
}

/// The cache key of brush art: node id, stroke item index, [`path_key`] of the stroked path,
/// coverage mode, and whether the art blends with the modes of spot inks
/// ([`crate::proof::shows_spot_plates_alone`]).
type BrushKey = (u64, usize, u64, bool, bool);

/// The area of brush art ([`Renderer::brush_area`]) and what it was measured with: the path, the
/// stroke, the inputs of a raster of the object (the brush library among them), and the stroke
/// trimming key with the placed documents' reads revision.
pub(crate) struct ArtBounds {
    path: BezPath,
    stroke: StrokeLayer,
    inputs: crate::fx::Inputs,
    at: (u64, u64),
    /// `None` when the art paints nothing.
    area: Option<BrushArea>,
}

/// Where brush art paints.
#[derive(Clone)]
pub(crate) struct BrushArea {
    pub bounds: Rect,
    /// The outline of the art to fill non-zero, and whether the art can leave parts of it clear
    /// ([`crate::fx::pieces_outline`]), when it was asked for.
    pub outline: Option<(Arc<BezPath>, bool)>,
}

/// The names and art of a document's patterns and symbols ([`definitions`]), the art held weakly as
/// the pattern tiles hold theirs.
type Definitions = Vec<(String, Weak<Node>)>;

/// Can the brush art of `brush` along a stroke `st` show symbol or pattern art: does the stroke
/// paint with a pattern, or does the brush's own art show a symbol or a pattern?
fn shows_definitions(brush: &Brush, st: &StrokeLayer) -> bool {
    let art: Vec<&Node> = match &brush.kind {
        BrushKind::Art(a) => vec![&a.art],
        BrushKind::Scatter(s) => vec![&s.art],
        BrushKind::Pattern(p) => {
            [Some(&p.side), p.outer_corner.as_ref(), p.inner_corner.as_ref(), p.start.as_ref(), p.end.as_ref()].into_iter().flatten().collect()
        }
        BrushKind::Calligraphic(_) | BrushKind::Bristle(_) => vec![],
    };
    matches!(st.paint, vectorcraft_color::Paint::Pattern { .. }) || crate::fx::Reads::of_all(art.into_iter()).shows_definitions()
}

/// The names and art of `doc`'s patterns and symbols, in order.
fn definitions(doc: &Document) -> impl Iterator<Item = (&str, &Arc<Node>)> {
    doc.patterns.iter().flat_map(|p| p.art.iter().map(|a| (p.name.as_str(), a))).chain(doc.symbols.iter().map(|s| (s.name.as_str(), &s.art)))
}

/// The brushes looked up in a placed file.
struct FileBrushes {
    /// The file's document as read.
    file: Weak<Document>,
    /// By name (`None`: the file has none of that name), each with whether its art uses the file's
    /// images, patterns or symbols.
    brushes: HashMap<String, Option<(Arc<Brush>, bool)>>,
    /// The frame that last looked one up.
    used: u64,
    /// [`BrushCache::fonts`] of these brushes.
    fonts: Option<u64>,
}

/// Whether the fonts and hyphenation exceptions are those of `fonts`, or no brush is sized by type.
fn same_fonts(fonts: Option<u64>) -> bool {
    fonts.is_none_or(|fonts| fonts == vectorcraft_text::layout_inputs())
}

/// The whites that knock out in a document, with what they were read from: Discard White Overprint, the
/// swatches and the swatch groups. Placed files have their own.
struct Whites {
    on: bool,
    swatches: Shared<Vec<Swatch>>,
    groups: Shared<Vec<SwatchGroup>>,
    white: Arc<DiscardWhite>,
}

/// Parsed brush library and generated brush art.
pub(crate) struct BrushCache {
    /// What the document the library was read from stores of its brushes ([`vectorcraft_brush::stored_look`]).
    /// `None` before the first read.
    src: Option<[Option<vectorcraft_brush::serde_json::Value>; 2]>,
    /// Whether the library's open paths draw without their fills ([`Document::hides_open_fills`]).
    open_fills_hidden: bool,
    /// A hash of the local library and mounted reads, recorded by rasters with brushed strokes
    /// ([`crate::fx::Inputs`]).
    key: u64,
    mounted_src: Option<vectorcraft_doc::placed_document::PlacedBrushIdentity>,
    /// (frame stamp, document address) the library was last validated for.
    checked: (u64, usize),
    lib: HashMap<String, Arc<Brush>>,
    mounted: HashMap<String, HashMap<String, Arc<Brush>>>,
    /// The brushes drawn from placed files that the document does not mount, by placement
    /// ([`Self::file_brush`]).
    files: HashMap<String, FileBrushes>,
    /// The fonts and hyphenation exceptions ([`vectorcraft_text::layout_inputs`]) the library was read with,
    /// when type in the art of a brush sizes it ([`vectorcraft_brush::is_sized_by_type`]): with others, the
    /// library is read again, so that no art made with the brushes before is used.
    fonts: Option<u64>,
    /// Whether brush art or an opacity mask there has a visible plug-in effect.
    plugins: bool,
    /// Whether brush art or an opacity mask there holds a placed document, whose art can have
    /// plug-in effects.
    placed: bool,
    /// The definitions of the document the library was last validated for, then those it was
    /// validated for before them: one frame draws the document and its copy with the resources of
    /// the placed files read ([`Renderer::with_placed_resources`]) by turns.
    definitions: [Arc<Definitions>; 2],
    /// Applies the effects in the art drawn on a print plate, with one limit for the frame of this stamp.
    plate_effects: (u64, BrushArtBaker),
    /// Brush art per stroke and path.
    pub(crate) entries: FrameCache<BrushKey, Entry>,
    /// The areas of the brush art of strokes with effects of their own, kept apart from the art so
    /// that a frame that draws a kept image needs no art, whether or not `entries` has room for it.
    pub(crate) bounds: FrameCache<BrushKey, ArtBounds>,
    /// The whites that knock out in the document last drawn with overprinting brush art
    /// ([`Renderer::discard_white`]).
    white: Option<Whites>,
    /// How many times [`Renderer::brush_pieces`] made brush art.
    #[cfg(test)]
    pub(crate) made: usize,
    /// How many times [`Renderer::brush_area`] measured brush art, or [`Renderer::draw_shape_fx`] the
    /// painted bounds of a path that it keeps with brush art in them.
    #[cfg(test)]
    pub(crate) measured: usize,
}

impl Default for BrushCache {
    fn default() -> Self {
        Self {
            src: None,
            open_fills_hidden: false,
            key: 0,
            mounted_src: None,
            checked: (0, 0),
            lib: HashMap::new(),
            mounted: HashMap::new(),
            files: HashMap::new(),
            fonts: None,
            plugins: false,
            placed: false,
            definitions: Default::default(),
            plate_effects: Default::default(),
            entries: FrameCache::new(lru::made_budget(lru::BRUSH_BUDGET), 512),
            bounds: FrameCache::new(lru::BRUSH_BOUNDS_BUDGET, 0),
            white: None,
            #[cfg(test)]
            made: 0,
            #[cfg(test)]
            measured: 0,
        }
    }
}

// As in the writer, the first entry of a given name takes precedence.
fn index_brushes(brushes: Vec<Brush>) -> HashMap<String, Arc<Brush>> {
    let mut library = HashMap::new();
    for brush in brushes {
        library.entry(brush.name.clone()).or_insert_with(|| Arc::new(brush));
    }
    library
}

impl BrushCache {
    fn library(&mut self, doc: &Document, stamp: u64) {
        let key = (stamp, doc as *const Document as usize);
        if self.checked == key {
            return;
        }
        self.checked = key;
        let current = |set: &Definitions| set.iter().map(|(n, a)| (n.as_str(), a.as_ptr())).eq(definitions(doc).map(|(n, a)| (n, Arc::as_ptr(a))));
        if !current(&self.definitions[0]) {
            self.definitions.swap(0, 1);
            if !current(&self.definitions[0]) {
                self.definitions[0] = Arc::new(definitions(doc).map(|(n, a)| (n.to_string(), Arc::downgrade(a))).collect());
                let kept = &self.definitions;
                self.entries.retain(|e| e.definitions.as_ref().is_none_or(|set| kept.iter().any(|k| Arc::ptr_eq(k, set))));
            }
        }
        let cur = vectorcraft_brush::stored_look(doc);
        let mounted = doc.mounted_brush_identity();
        let hidden = doc.hides_open_fills();
        let same_source = self.src.as_ref().is_some_and(|s| s.each_ref().map(Option::as_ref) == cur) && self.mounted_src == mounted;
        if same_source && self.open_fills_hidden == hidden && same_fonts(self.fonts) {
            return;
        }
        self.src = Some(cur.map(|stored| stored.cloned()));
        self.mounted_src = mounted;
        self.open_fills_hidden = hidden;
        let mut hash = DefaultHasher::new();
        hidden.hash(&mut hash);
        cur.map(|stored| stored.map(|v| vectorcraft_brush::serde_json::to_string(v).unwrap_or_default())).hash(&mut hash);
        self.mounted_src.hash(&mut hash);

        self.lib = index_brushes(vectorcraft_brush::library(doc));
        self.mounted = vectorcraft_brush::mounted_libraries(doc)
            .map(|(key, brushes)| (key.to_owned(), brushes.into_iter().map(|(name, brush)| (name, Arc::new(brush))).collect()))
            .collect();
        let brushes = || self.lib.values().chain(self.mounted.values().flat_map(HashMap::values));
        self.plugins = brushes().any(|b| b.art().into_iter().any(crate::holds_plugin_effect));
        self.placed = brushes().any(|b| b.art().into_iter().any(crate::holds_placed_document));
        self.fonts = brushes().any(|b| vectorcraft_brush::is_sized_by_type(b)).then(vectorcraft_text::layout_inputs);
        self.fonts.hash(&mut hash);
        self.key = hash.finish();
    }

    /// The brush `stroke` draws with in `doc`, whose library was validated last ([`Self::library`]),
    /// and the stroke to draw ([`vectorcraft_brush::resolve_stroke`]).
    fn stroke<'a>(&mut self, doc: &Document, stroke: &'a StrokeLayer) -> Option<(Arc<Brush>, std::borrow::Cow<'a, StrokeLayer>)> {
        vectorcraft_brush::resolve_stroke(doc, stroke, |key, name| {
            let library = match key {
                Some(key) => match self.mounted.get(key.as_ref()) {
                    Some(library) => library,
                    None => return self.file_brush(doc, key, name),
                },
                None => &self.lib,
            };
            library.get(name).cloned().map(|brush| (brush, false))
        })
    }

    /// Brush `name` of the file placed under `key` and not mounted in `doc`, and whether its art uses
    /// the file's images, patterns or symbols, kept while the read of the file stays the same and
    /// the brushes are used ([`Self::sweep`]).
    fn file_brush(&mut self, doc: &Document, key: &str, name: &str) -> Option<(Arc<Brush>, bool)> {
        let file = doc.placed_brush_owner(key)?;
        let used = self.checked.0;
        if self.files.get(key).is_none_or(|kept| !std::ptr::eq(kept.file.as_ptr(), Arc::as_ptr(&file)) || !same_fonts(kept.fonts)) {
            self.files.retain(|_, kept| kept.file.strong_count() > 0);
            self.files.insert(key.to_owned(), FileBrushes { file: Arc::downgrade(&file), brushes: HashMap::new(), used, fonts: None });
        }
        let kept = self.files.get_mut(key)?;
        kept.used = used;
        if let Some(brush) = kept.brushes.get(name) {
            return brush.clone();
        }
        let brush = vectorcraft_brush::placed_brush_with_resources(doc, key, name);
        if brush.as_ref().is_some_and(|(brush, _)| vectorcraft_brush::is_sized_by_type(brush)) {
            kept.fonts = Some(vectorcraft_text::layout_inputs());
        }
        kept.brushes.insert(name.to_owned(), brush.clone());
        brush
    }

    /// End of frame `stamp`, a pattern tile's included: sweep the brush art, and drop the brushes of
    /// the placed files that no frame looked up for a few frames and no kept brush art was made with.
    pub(crate) fn sweep(&mut self, stamp: u64) {
        self.entries.sweep(stamp);
        self.bounds.sweep(stamp);
        self.files.retain(|_, kept| {
            let held = || kept.brushes.values().flatten().any(|(brush, _)| Arc::strong_count(brush) > 1);
            kept.file.strong_count() > 0 && (stamp.saturating_sub(kept.used) <= 3 || held())
        });
    }

    /// [`Self::key`] for the brush library `doc` holds (checked once a frame, `stamp`).
    pub(crate) fn library_key(&mut self, doc: &Document, stamp: u64) -> u64 {
        self.library(doc, stamp);
        self.key
    }

    /// Whether brush art has a visible plug-in effect, valid after [`Self::library_key`] for the frame.
    pub(crate) fn has_plugins(&self) -> bool {
        self.plugins
    }

    /// Whether brush art holds a placed document, valid after [`Self::library_key`] for the frame.
    pub(crate) fn has_placed_documents(&self) -> bool {
        self.placed
    }

    /// [`Self::library_key`] checked now, between frames: `doc` may be the document of the last
    /// frame, edited in place.
    pub(crate) fn library_key_now(&mut self, doc: &Document, stamp: u64) -> u64 {
        self.forget_document();
        self.library_key(doc, stamp)
    }

    /// Makes the next lookup check the library again: another document can have the address of the
    /// one checked last.
    pub(crate) fn forget_document(&mut self) {
        self.checked = (u64::MAX, 0);
    }
}

/// Cull bounds that allow for brush art reaching past the stroke (scatter, wide nibs), symbol
/// instances measured by their art from `symbols`, with the brushed strokes in that art. A path
/// whose live-effect plug-ins paint their pieces leaves that room past each piece
/// ([`crate::fx::painted_cull_bounds`]). A group or layer leaves that room past each of its
/// members, as the renderer measures a group by its members (`Renderer::bounds_of`). Hidden art is
/// measured as [`crate::fx::measuring_left_out`] measures it.
pub(crate) fn cull_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    cull_bounds_leaving(symbols, n, 0.0)
}

/// [`cull_bounds`] of `n`, a symbol instance or live object, with at least `room` left past it for
/// brush art. The room for the members of a live object is part of its box
/// ([`crate::fx::brushed_cull_bounds`]), so `room` comes on top of that room.
pub(crate) fn cull_bounds_leaving(symbols: &SymbolBoxes, n: &Node, room: f64) -> Option<Rect> {
    crate::fx::measuring_left_out(n, || measured_cull_bounds(symbols, n, room))
}

/// [`cull_bounds_leaving`] of `n`, measured as its visibility asks.
fn measured_cull_bounds(symbols: &SymbolBoxes, n: &Node, room: f64) -> Option<Rect> {
    // In Outline view an object is drawn, so measured, without its effects.
    let plain = {
        let _mode = crate::placed_document::enter_layer(n);
        crate::fx::plain_in_outline(n)
    };
    let n = plain.as_ref().unwrap_or(n);
    if let Some(b) = crate::fx::painted_cull_bounds(symbols, n) {
        return b;
    }
    let b = crate::fx::brushed_cull_bounds(symbols, n)?;
    let pad = pad(symbols, n).max(room);
    Some(b.inflate(pad, pad))
}

/// [`cull_bounds`] of path or compound path `n` made from `visual`, its visual bounds, when the
/// renderer measures it by those ([`crate::fx::path_cull_bounds`]); else `None`.
pub(crate) fn path_cull_bounds(symbols: &SymbolBoxes, n: &Node, visual: impl FnOnce() -> Option<Rect>) -> Option<Option<Rect>> {
    let b = crate::fx::path_cull_bounds(symbols, n, visual)?;
    Some(b.map(|b| {
        let pad = pad(symbols, n);
        b.inflate(pad, pad)
    }))
}

/// How far brush art can paint past `n`'s brushed strokes ([`vectorcraft_brush::reach`]), or past
/// the brushed strokes in the art of symbol instance `n` ([`vectorcraft_brush::instance_reach`])
/// and in the pieces live-effect plug-ins paint for that art
/// ([`crate::fx::instance_painted_brush`]), at the corners those strokes turn at, and 0 when none has
/// one. What live effects in the art of the brushes add counts, in the inline graphics of type `n` too
/// ([`live_art_reach`]). The exports leave the room for `n`'s own strokes and for its symbol's art too. 0 while
/// [`without_brush_art`] measures.
pub(crate) fn pad(symbols: &SymbolBoxes, n: &Node) -> f64 {
    pad_inside(symbols, n, Reshaping::Keeps)
}

/// [`pad`] without the room for the points brush art runs to at corners: how far the art's edges can
/// paint. Bounds that measure what is drawn leave this much, and hold the points by the art itself
/// ([`crate::output_bounds`]).
pub(crate) fn edge_pad(symbols: &SymbolBoxes, n: &Node) -> f64 {
    if BRUSH_ART_LEFT_OUT.get() {
        return 0.0;
    }
    let own = vectorcraft_brush::edge_reach(symbols, n);
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return own };
    let pieces = crate::fx::instance_painted_brush(symbols, n).map_or(0.0, |(width, room)| room.reach(width, 1.0));
    own.max(vectorcraft_brush::instance_edge_reach(symbols, n, symbol, *xf)).max(pieces)
}

/// [`pad`] of `n` in objects that do `around` to the corners of the art in them.
pub(crate) fn pad_inside(symbols: &SymbolBoxes, n: &Node, around: Reshaping) -> f64 {
    if BRUSH_ART_LEFT_OUT.get() || POINTS_LEFT_OUT.get() {
        return edge_pad(symbols, n);
    }
    let (room, effects) = room_inside(symbols, n, around);
    if effects { room + live_art_reach(symbols, n) } else { room }
}

/// [`pad_inside`] without the live effects in the art of the brushes, and whether that art can have them.
fn room_inside(symbols: &SymbolBoxes, n: &Node, around: Reshaping) -> (f64, bool) {
    let (own, own_effects) = vectorcraft_brush::reach_and_effects(symbols, n, around);
    let can_have = |c: &Node| vectorcraft_brush::room(symbols, c).can_have_effects();
    let effects = own_effects || crate::fx::shown_symbol_art_holds(symbols, n, "live effects in brushes", &can_have);
    let NodeKind::SymbolInstance { symbol, xf } = &n.kind else { return (own, effects) };
    let xf = *xf;
    let (pieces, painted_effects) = crate::fx::instance_painted_brush(symbols, n).map_or((0.0, false), |(width, room)| {
        // A plug-in can give its pieces any corner, as the tip of the art's own brushed strokes says.
        let tip = crate::fx::painted_brush_tip(symbols, symbol).max(symbols.instance_brush_tip(n, symbol));
        let tip = symbols.placed_brush_tip(n, symbol, tip, xf);
        (room.inside(around).reach(width, around.tip(tip)), room.can_have_effects())
    });
    let art = vectorcraft_brush::instance_reach(symbols, n, symbol, xf, around);
    (own.max(art).max(pieces), effects || painted_effects)
}

/// How far the brush art of `n`, or of the symbols it shows, paints past the paths it follows, when that art
/// has live effects ([`BrushArtBaker::reach_past_paths`]). Of an object with a Vector Halftone this is
/// the reach of the art that the halftone samples. The brushes are looked up once for `symbols`.
fn live_art_reach(symbols: &SymbolBoxes, n: &Node) -> f64 {
    use crate::effects::addons::halftone::{has_halftone, split};

    let (brushes, baker) = (vectorcraft_brush::BrushLookup::of(symbols), symbols.kept("effects in brushes", "", BrushArtBaker::default));
    let sampled = has_halftone(n).then(|| split(n).0);
    baker.reach_past_paths(symbols, &brushes, sampled.as_ref().unwrap_or(n))
}

/// Does `n` or the art of the symbol that it is an instance of draw a brushed stroke? One in the inline
/// graphics of type counts when its brush art can have live effects, which [`pad`] then leaves room for.
pub(crate) fn draws_brushed(symbols: &SymbolBoxes, n: &Node) -> bool {
    if BRUSH_ART_LEFT_OUT.get() {
        return false;
    }
    let (room, effects) = room_inside(symbols, n, Reshaping::Keeps);
    room > 0.0 || effects
}

/// Does `n`, an object in it or the art of a symbol they show draw a brushed stroke?
pub(crate) fn holds_brushed(symbols: &SymbolBoxes, n: &Node) -> bool {
    n.try_walk(&mut |c| if draws_brushed(symbols, c) { std::ops::ControlFlow::Break(()) } else { std::ops::ControlFlow::Continue(()) }).is_break()
}

thread_local! {
    /// Set while [`without_brush_art`] measures.
    static BRUSH_ART_LEFT_OUT: Cell<bool> = const { Cell::new(false) };
    /// Set while [`without_points`] measures.
    static POINTS_LEFT_OUT: Cell<bool> = const { Cell::new(false) };
}

/// What `measure` returns when [`pad`] is [`edge_pad`], so that what it sizes gets no room for points
/// that brush art may not draw. [`SymbolBoxes`] keep the reaches measured so apart from those culling
/// uses ([`leaves_points_out`]).
pub(crate) fn without_points<T>(measure: impl FnOnce() -> T) -> T {
    leaving_out(&POINTS_LEFT_OUT, true, measure)
}

/// What `measure` returns with the room for points in [`pad`], also when [`without_points`] measures: for
/// the box that drawing culls by.
pub(crate) fn with_points<T>(measure: impl FnOnce() -> T) -> T {
    leaving_out(&POINTS_LEFT_OUT, false, measure)
}

/// Is [`without_points`] measuring?
pub(crate) fn leaves_points_out() -> bool {
    POINTS_LEFT_OUT.get()
}

/// What `measure` returns when [`pad`], [`art_bounds`] and the art bounds of paths
/// ([`measures_brush_art`]) leave out brush art, so each brushed stroke is measured by its width.
/// [`SymbolBoxes`] keep what they measure: `measure` needs its own.
pub(crate) fn without_brush_art<T>(measure: impl FnOnce() -> T) -> T {
    leaving_out(&BRUSH_ART_LEFT_OUT, true, measure)
}

/// Is [`without_brush_art`] measuring on this thread?
pub(crate) fn leaves_brush_art_out() -> bool {
    BRUSH_ART_LEFT_OUT.get()
}

/// What `make` returns with brush art in every measure, also when [`without_brush_art`] measures: for
/// art that is kept for drawing.
pub(crate) fn with_brush_art<T>(make: impl FnOnce() -> T) -> T {
    leaving_out(&BRUSH_ART_LEFT_OUT, false, make)
}

fn leaving_out<T>(what: &'static std::thread::LocalKey<Cell<bool>>, out: bool, run: impl FnOnce() -> T) -> T {
    struct Restore(&'static std::thread::LocalKey<Cell<bool>>, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            self.0.set(self.1);
        }
    }
    let _restore = Restore(what, what.replace(out));
    run()
}

/// Do bounds take in brush art of `n`: it has a brushed stroke, and [`without_brush_art`] is not measuring?
pub(crate) fn measures_brush_art(n: &Node) -> bool {
    !BRUSH_ART_LEFT_OUT.get() && vectorcraft_brush::has_brush(n)
}

/// The visual bounds of `n` with the art its brushed strokes draw ([`vectorcraft_brush::expand`]).
/// `None` when it draws none, and while [`without_brush_art`] measures.
pub(crate) fn art_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    if !measures_brush_art(n) {
        return None;
    }
    vectorcraft_brush::without_counting_cuts(|| vectorcraft_brush::expand(symbols.document(), n))?.visual_bounds_with(symbols)
}

/// Do the cull bounds of `n` depend on brush definitions: does it, or an object in it, have a
/// brushed stroke, show a symbol whose art draws one, as an instance or an inline graphic, or have a
/// live-effect plug-in that paints pieces, which can have one?
pub(crate) fn measures_brushes(symbols: &SymbolBoxes, n: &Node) -> bool {
    let mut measures = crate::node_checks::holds_brush(n);
    if !measures {
        n.walk(&mut |c| {
            measures = measures
                || matches!(&c.kind, NodeKind::SymbolInstance { symbol, .. }
                    if symbols.instance_brush_width(c, symbol).is_some() || crate::fx::instance_painted_brush(symbols, c).is_some())
                || crate::fx::shown_symbol_art_holds(symbols, c, "own brushes", &crate::node_checks::has_own_brush)
        });
    }
    measures
}

pub use vectorcraft_brush::instance_art;

/// A hash of the kinds and points of `bp`'s elements. With the node id and the stroke item, it
/// forms the key of the brush art made along `bp`.
fn path_key(bp: &BezPath) -> u64 {
    let mut h = DefaultHasher::new();
    for el in bp.elements() {
        let (kind, points) = match *el {
            PathEl::MoveTo(p) => (0u8, [p, Point::ZERO, Point::ZERO]),
            PathEl::LineTo(p) => (1, [p, Point::ZERO, Point::ZERO]),
            PathEl::QuadTo(a, b) => (2, [a, b, Point::ZERO]),
            PathEl::CurveTo(a, b, c) => (3, [a, b, c]),
            PathEl::ClosePath => (4, [Point::ZERO; 3]),
        };
        kind.hash(&mut h);
        for p in points {
            (p.x.to_bits(), p.y.to_bits()).hash(&mut h);
        }
    }
    h.finish()
}

/// The key of the brush art along `bp` of the stroke that comes from item `source` of `n`.
fn brush_key(f: &Frame, n: &Node, bp: &BezPath, source: &AppearanceItem) -> BrushKey {
    // Coverage drawing can normalize an owned copy of a stroke. Identify its original item
    // so two brushed rows of the same node still have independent cached pieces.
    let idx = n.appearance.items.iter().position(|i| std::ptr::eq(i, source)).unwrap_or(usize::MAX);
    (n.id.0, idx, path_key(bp), f.opts.coverage_opacity, crate::proof::shows_spot_plates_alone(f.opts))
}

impl Renderer {
    /// The brush that stroke `st` draws with in the document of `f`, and the stroke to draw
    /// ([`BrushCache::stroke`]); `None` without a brush or when it is unknown.
    fn stroke_brush<'a>(&mut self, f: &Frame, st: &'a StrokeLayer) -> Option<(Arc<Brush>, std::borrow::Cow<'a, StrokeLayer>)> {
        st.brush.as_ref()?;
        self.brushes.library(f.doc, self.stamp);
        self.brushes.stroke(f.doc, st)
    }

    /// The whites of `doc` that Discard White Overprint knocks out: those the frame was prepared with, else read
    /// once while the setting and the swatches stay the same.
    fn discard_white(&mut self, doc: &Document) -> Arc<DiscardWhite> {
        if let Some(white) = self.proof_art.as_ref().and_then(|prepared| prepared.discard_white_for(doc)) {
            return white;
        }
        let on = doc.setup.discard_white_overprint;
        let same = |w: &Whites| w.on == on && Shared::ptr_eq(&w.swatches, &doc.swatches) && Shared::ptr_eq(&w.groups, &doc.swatch_groups);
        if let Some(kept) = self.brushes.white.as_ref().filter(|w| same(w)) {
            return kept.white.clone();
        }
        let white = Arc::new(DiscardWhite::of(doc));
        let (swatches, groups) = (doc.swatches.clone(), doc.swatch_groups.clone());
        self.brushes.white = Some(Whites { on, swatches, groups, white: white.clone() });
        white
    }

    /// Does a visible stroke of `n` draw with a brush whose art can be several shapes? The object's
    /// opacity then has to fade that art as a whole: folded into the paints, it would show the shapes
    /// through each other where they overlap, and those in groups would not take it. A Calligraphic
    /// brush draws one filled path.
    pub(crate) fn draws_brush_shapes(&mut self, f: &Frame, n: &Node) -> bool {
        n.appearance.items.iter().any(|i| match i {
            AppearanceItem::Stroke(st) if st.visible && !st.paint.is_none() && st.width > 0.0 => {
                self.stroke_brush(f, st).is_some_and(|(brush, _)| !matches!(brush.kind, BrushKind::Calligraphic(_)))
            }
            _ => false,
        })
    }

    /// Where the brush art of stroke `st` of `n` along `bp` paints, with its outline when `outlined`
    /// asks for it, measured once while it is used and nothing the art is made from or shows
    /// changes. `source` is the item of `n` that `st` comes from. `None` when the stroke has no
    /// brush or an unknown one, and when its art paints nothing.
    pub(crate) fn brush_area(
        &mut self,
        f: &Frame,
        n: &Node,
        bp: &BezPath,
        st: &StrokeLayer,
        source: &AppearanceItem,
        outlined: bool,
    ) -> Option<BrushArea> {
        st.brush.as_ref()?;
        // The inputs hold the key of the brush library, so a hit needs no brush: another document
        // drawn in the frame (a placed file) parses the library again with new brushes. The
        // inputs also hash the symbols' natural sizes.
        let inputs = self.raster_inputs(f, n, crate::fx::Reads::of(n));
        let at = (crate::effects::stroke::trim_key(), vectorcraft_doc::placed_document::reads_revision());
        let (key, stamp) = (brush_key(f, n, bp, source), self.stamp);
        if let Some(e) = self.brushes.bounds.get(&key, stamp)
            && e.at == at
            && e.inputs == inputs
            && e.stroke == *st
            && e.path == *bp
            && e.area.as_ref().is_none_or(|a| !outlined || a.outline.is_some())
        {
            return e.area.clone();
        }
        #[cfg(test)]
        {
            self.brushes.measured += 1;
        }
        // Drawing the art counts its cuts at the stroke limit and notes any stroke lobe fallback in it.
        let BrushPieces { pieces, .. } = vectorcraft_brush::without_counting_cuts(|| self.brush_pieces(f, n, bp, st, source))?;
        let area = crate::effects::stroke::without_lobe_fallback(|| {
            let bounds = crate::fx::pieces_bounds(f.symbols, &pieces)?;
            let outline = outlined.then(|| {
                let (outline, loose) = crate::fx::pieces_outline(f.symbols, &pieces, bounds, f.opts.solid_dashes);
                (Arc::new(outline), loose)
            });
            Some(BrushArea { bounds, outline })
        });
        if vectorcraft_effects::render_allowance::refused() {
            return area;
        }
        let outline = area.as_ref().and_then(|a| a.outline.as_ref()).map_or(0, |(g, _)| lru::path_bytes(g));
        let bytes = size_of::<(BrushKey, ArtBounds)>() + lru::path_bytes(bp) + outline;
        let entry = ArtBounds { path: bp.clone(), stroke: st.clone(), inputs, at, area: area.clone() };
        self.brushes.bounds.insert(key, entry, bytes, stamp);
        area
    }

    /// The brush art of stroke `st` of `n` along `bp`, from the brush cache when it holds it. `source`
    /// is the item of `n` that `st` comes from. `None` when the stroke has no brush or an unknown one.
    fn brush_pieces(&mut self, f: &Frame, n: &Node, bp: &BezPath, st: &StrokeLayer, source: &AppearanceItem) -> Option<BrushPieces> {
        let (brush, st) = self.stroke_brush(f, st)?;
        let st = st.as_ref();
        let (key, stamp) = (brush_key(f, n, bp, source), self.stamp);
        let separation = self.separation(f, f.doc);
        let overprints = shows_overprinting(st).then(|| self.discard_white(f.doc));
        let definitions = &self.brushes.definitions[0];
        if let Some(e) = self.brushes.entries.get(&key, stamp)
            && Arc::ptr_eq(&e.brush, &brush)
            && e.definitions.as_ref().is_none_or(|made_with| Arc::ptr_eq(made_with, definitions))
            && e.inlines.hold_in(f.doc)
            && e.separation == separation
            && e.overprints == overprints
            && e.stroke == *st
            && e.path == *bp
        {
            add_brush_cuts(e.brush_cuts);
            return Some(BrushPieces { pieces: e.pieces.clone(), kept: true, knocks_out: e.knocks_out });
        }
        #[cfg(test)]
        {
            self.brushes.made += 1;
        }
        // Separations Preview has changed the stroke's paint to that of the visible plates, so the art is
        // made from the paint it had before and separated then.
        let own = st.plate_source.as_deref().filter(|_| separation.is_some()).map(|paint| StrokeLayer { paint: paint.clone(), ..st.clone() });
        let cuts_before = vectorcraft_brush::strokes_cut();
        let mut made = vectorcraft_brush::stroke_pieces(f.doc, &brush, bp, own.as_ref().unwrap_or(st));
        let brush_cuts = vectorcraft_brush::strokes_cut().wrapping_sub(cuts_before);
        // Before the overprints: a paint whose mode becomes Normal overprints as any other.
        if crate::proof::shows_spot_plates_alone(f.opts) {
            made.iter_mut().for_each(crate::proof::blend_generated_on_spot_plates);
        }
        // While the paints have their own inks: a color with none on the visible plates looks white too.
        let mut knocks_out = false;
        if let Some(white) = &overprints {
            knocks_out = made.iter().any(|piece| vectorcraft_brush::art_knocks_out(piece, &|paint| white.discards(paint)));
            crate::effects::darken_overprinting_art(&mut made, &|paint| white.discards(paint));
        }
        let mut pieces: Vec<Arc<Node>> = made.into_iter().map(Arc::new).collect();
        let definitions = shows_definitions(&brush, st).then(|| definitions.clone());
        // A stroke whose paint is still its own is separated once an effect has used its whole color.
        if own.is_some() {
            let inputs = pieces.iter().any(|art| HeldThreeD::of(art).reads_definitions()).then(|| self.doc_inputs(f.doc));
            let three_d = inputs.as_ref().map(|inputs| inputs.three_d(f.doc));
            crate::proof::separate_generated(f.doc, f.opts, &mut pieces, three_d);
        }
        let pieces = Arc::new(pieces);
        let inlines = if vectorcraft_brush::is_sized_by_type(&brush) { InlineSizes::of_all(f.doc, brush.art()) } else { InlineSizes::default() };
        let bytes = size_of::<Entry>() + lru::path_bytes(bp) + inlines.bytes() + pieces.iter().map(|p| lru::node_bytes(p)).sum::<usize>();
        let entry = Entry {
            path: bp.clone(),
            stroke: st.clone(),
            brush,
            pieces: pieces.clone(),
            definitions,
            inlines,
            separation,
            overprints,
            knocks_out,
            brush_cuts,
        };
        let kept = self.brushes.entries.insert(key, entry, bytes, stamp);
        Some(BrushPieces { pieces, kept, knocks_out })
    }

    /// Paint stroke `st` of `n` (outline `bp`) with its brush. Returns false when the brush is
    /// unknown (the caller then draws a plain stroke). The brush of a placed file whose art uses
    /// images, patterns or symbols that the document does not hold gives way to the document's own
    /// brush of that name.
    pub(crate) fn draw_brush(
        &mut self,
        ctx: &mut RenderContext,
        f: &Frame,
        n: &Node,
        bp: &BezPath,
        st: &StrokeLayer,
        source: &AppearanceItem,
    ) -> bool {
        let (BrushPieces { pieces, kept, knocks_out }, blend) = if let Some(plate) = f.brush_plate {
            let Some((brush, st)) = self.stroke_brush(f, st) else { return false };
            // The effects in the art apply in its own colors, before it takes the plate's ink.
            if self.brushes.plate_effects.0 != self.stamp {
                self.brushes.plate_effects = (self.stamp, Default::default());
            }
            let baker = &self.brushes.plate_effects.1;
            let effects = |pieces| baker.bake(f.doc, pieces);
            let mut used = 0;
            let mut budget = vectorcraft_brush::BrushSymbolBudget::new(&mut used, vectorcraft_doc::MAX_SYMBOL_NODES);
            budget.effects = Some(&effects);
            let (pieces, blend) = vectorcraft_brush::drawing_pieces_with_budget(f.doc, &brush, bp, &st, Some(plate), Default::default(), &mut budget);
            (BrushPieces { pieces: Arc::new(pieces.into_iter().map(Arc::new).collect()), kept: false, knocks_out: false }, blend)
        } else {
            let Some(made) = self.brush_pieces(f, n, bp, st, source) else { return false };
            // The paints of overprinting art darken what is below one by one.
            let blend = if shows_overprinting(st) { vectorcraft_color::BlendMode::Normal } else { st.blend };
            (made, blend)
        };
        let shows_overprints = f.brush_plate.is_none() && shows_overprinting(st);
        let mut draw = |r: &mut Self, c: &mut RenderContext, fr: &Frame| {
            let outer = std::mem::replace(&mut r.brush_overprints, shows_overprints);
            r.draw_brush_pieces(c, fr, &pieces, kept);
            r.brush_overprints = outer;
        };
        if st.opacity < 1.0 || blend != vectorcraft_color::BlendMode::Normal {
            self.render_queued(ctx);
            // On a drawn PostScript plate, brush art that overprints by itself shows the ink below too.
            let overprints = |plate: &vectorcraft_doc::BrushPlate| {
                st.overprint || plate.is_drawn() && pieces.iter().any(|p| vectorcraft_doc::overprint::any_overprints(p))
            };
            let overprints = f.brush_plate.map_or(shows_overprints, overprints);
            let blends = blend == vectorcraft_color::BlendMode::Normal && overprints;
            let editor_marks =
                f.editor_probe.is_some() && !f.neutral_editor_marks && pieces.iter().any(|p| crate::proof::raster_can_hold_editor_marks(f, p));
            // A piece without bounds leaves the group without them.
            let bounds = if blends || editor_marks {
                pieces.iter().map(|p| self.offscreen_bounds_of(f, p)).reduce(|a, b| Some(a?.union(b?))).flatten()
            } else {
                None
            };
            // Overprinting art whose paints can't reach what is below darkens it as a whole, unless a white
            // of it knocks out: that art covers what is below.
            let layer_blend = (shows_overprints && !knocks_out).then_some(st.blend);
            let comp = crate::group::Composite { blend, editor_marks, opacity: st.opacity, blends, layer_blend, bounds, ..Default::default() };
            self.group(ctx, f, comp, &mut draw);
        } else {
            draw(self, ctx, f);
        }
        true
    }

    /// Draw brush art `pieces`, each whatever its visibility and bounds. A piece that is a path
    /// without effects is drawn as `cur`. When the brush cache keeps the pieces (`kept`), their
    /// `Arc`s stay the same from frame to frame: such a path piece takes its stroke outlines from the
    /// stroke cache as on the fast path ([`Self::cached_stroke`]), and each piece is also drawn as
    /// `fx_owner` through [`Self::draw_kept_node`], so its live-effect geometry and, when it is a
    /// live object, its evaluation come from the caches. Pieces the cache does not keep are drawn as
    /// art made again ([`Self::made_again`]).
    fn draw_brush_pieces(&mut self, ctx: &mut RenderContext, f: &Frame, pieces: &[Arc<Node>], kept: bool) {
        let outer = (std::mem::replace(&mut self.made_again, !kept), self.cur.take());
        for p in pieces {
            if self.layer_is_full() {
                break;
            }
            self.render_queued(ctx);
            self.cur = (matches!(p.kind, NodeKind::Path { guide: false, .. }) && !crate::fx::has_fx(p)).then_some(p).cloned();
            if kept {
                let owner = self.fx_owner.replace(p.clone());
                self.draw_kept_node(ctx, f, p);
                self.fx_owner = owner;
            } else {
                self.draw_forced_arc(ctx, f, p);
            }
        }
        (self.made_again, self.cur) = outer;
    }
}

#[cfg(test)]
mod tests {
    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Node};

    use crate::{RenderOptions, Rendered, Renderer};

    fn doc_with_line(brush: Option<&str>, width: f64) -> Document {
        let mut d = Document::new(200.0, 100.0);
        let id = d.alloc_id();
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), width);
        ap.stroke_mut().unwrap().brush = brush.map(str::to_string);
        let n = Node::path(id, shapes::line((20.0, 50.0).into(), (180.0, 50.0).into()), ap);
        let l = d.layers[0].id;
        d.insert(Some(l), 0, n).unwrap();
        d
    }

    fn render(r: &mut Renderer, d: &Document) -> Rendered {
        r.render(d, 200, 100, Affine::IDENTITY, &RenderOptions { background: Some([255, 255, 255, 255]), ..Default::default() })
    }

    fn dark(p: [u8; 4]) -> bool {
        (p[0] as u32 + p[1] as u32 + p[2] as u32) < 200
    }

    /// A path at 50% draws its brush art as a group at 50% holding the path does, whatever the kind of
    /// the brush (#16207). The path crosses itself, so the shapes of the art overlap.
    #[test]
    fn object_opacity_fades_brush_art_as_a_whole() {
        let doc = |brush: &str, object: f32, group: f32| {
            let mut d = Document::new(200.0, 100.0);
            let (id, around) = (d.alloc_id(), d.alloc_id());
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0);
            ap.stroke_mut().unwrap().brush = Some(brush.into());
            let mut line = craft_geom::BezPath::new();
            line.move_to((20.0, 50.0));
            line.curve_to((240.0, -40.0), (-40.0, 140.0), (180.0, 50.0));
            line.line_to((40.0, 60.0));
            let mut n = Node::path(id, craft_geom::PathData::from_bezpath(&line), ap);
            n.opacity = object;
            let mut g = Node::group(around, vec![super::Arc::new(n)]);
            g.opacity = group;
            let l = d.layers[0].id;
            d.insert(Some(l), 0, g).unwrap();
            d
        };
        for brush in vectorcraft_brush::defaults() {
            let name = brush.name.as_str();
            let mut r = Renderer::new();
            let solid = render(&mut r, &doc(name, 1.0, 1.0)).pixels;
            let object = render(&mut r, &doc(name, 0.5, 1.0)).pixels;
            let group = render(&mut r, &doc(name, 1.0, 0.5)).pixels;
            assert_ne!(object, solid, "{name}: the path at 50% is as solid as at 100%");
            let off = object.iter().zip(&group).map(|(a, b)| a.abs_diff(*b)).max().unwrap_or(0);
            assert!(off <= 2, "{name}: the path at 50% is up to {off} levels off the group at 50%");
        }
    }

    /// A document whose brush has another seed name draws its own random variation with a renderer that drew the same
    /// brush list before, also where the stroke is part of an image kept for an effect.
    #[test]
    fn brush_art_follows_the_seed_name_of_its_brush() {
        use vectorcraft_brush::{Brush, BrushKind, Calligraphic, set_seed_name, store};
        for effect in [None, Some("stylize.dropShadow")] {
            let mut plain = doc_with_line(Some("Nib"), 1.0);
            let nib = Calligraphic { angle: 30.0, roundness: 20.0, size: 14.0, variation: [90.0, 0.0, 12.0], modes: None };
            store(&mut plain, &[Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(nib) }]);
            if let Some(id) = effect {
                let layer = plain.layers[0].id;
                let node = super::Arc::make_mut(&mut plain.children_mut(Some(layer)).unwrap()[0]);
                node.appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params: Default::default(), visible: true });
            }
            let mut seeded = plain.clone();
            set_seed_name(&mut seeded, "Nib", "Pen");
            let [of_plain, of_seeded] = [&plain, &seeded].map(|d| render(&mut Renderer::new(), d).pixels);
            assert!(of_plain != of_seeded, "{effect:?}: the two names vary differently");

            let mut r = Renderer::new();
            for (d, own, what) in [(&plain, &of_plain, "plain"), (&seeded, &of_seeded, "seeded"), (&plain, &of_plain, "plain again")] {
                assert!(render(&mut r, d).pixels == *own, "{effect:?}, {what}: the variation of the document drawn");
            }
        }
    }

    #[test]
    fn coverage_reuses_multiple_brush_rows_independently_of_the_regular_render() {
        let mut d = doc_with_line(Some("3 pt. Round"), 4.0);
        let layer = d.layers[0].id;
        let node = std::sync::Arc::make_mut(&mut d.children_mut(Some(layer)).unwrap()[0]);
        let first = node.appearance.stroke_mut().unwrap();
        first.opacity = 0.5;
        let mut second = first.clone();
        second.width = 12.0;
        second.opacity = 0.7;
        node.appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));

        let opts = RenderOptions { background: Some([255; 4]), coverage_opacity: true, ..Default::default() };
        let mut renderer = Renderer::new();
        let coverage = renderer.render(&d, 200, 100, Affine::IDENTITY, &opts);
        let first_count = renderer.brushes.made;
        assert!(first_count >= 2);
        render(&mut renderer, &d);
        let count = renderer.brushes.made;
        assert_eq!(renderer.render(&d, 200, 100, Affine::IDENTITY, &opts).pixels, coverage.pixels);
        assert_eq!(renderer.brushes.made, count, "both coverage rows remain cached after regular drawing");
    }

    #[test]
    fn brush_cache_tracks_mounts_and_reuses_unchanged_reads() {
        use super::{Arc, BrushCache, StrokeLayer};
        use vectorcraft_doc::placed_document::{PageBox, prime};
        use vectorcraft_doc::{ImageBlob, LinkInfo, NodeId, PlacedDocument};
        let frame = Rect::new(0.0, 0.0, 20.0, 20.0);
        let p = PlacedDocument {
            link: LinkInfo::new("brush-cache.vectorcraft"),
            key: "brush-cache-test".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 20.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let mut doc = Document::new(20.0, 20.0);
        let mut st = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        st.brush = Some("3 pt. Round".into());
        st.brush_placement = Some(Arc::from(p.key.as_str()));
        let mut cache = BrushCache::default();
        let ordinary = cache.library_key(&doc, 1);
        assert!(cache.stroke(&doc, &st).is_none());
        vectorcraft_brush::scope_placed_brushes(&mut doc);
        let empty = cache.library_key(&doc, 2);
        assert_ne!(ordinary, empty);
        assert!(cache.stroke(&doc, &st).is_none());

        let blob = ImageBlob::new("application/json", b"brush-cache".to_vec());
        prime(&p, blob.bytes.clone(), (Document::new(20.0, 20.0), Node::group(NodeId(0), vec![]), frame));
        doc.images.insert(p.key.clone(), blob);
        doc.mount_placed_resources([p.clone()]);
        let mounted = cache.library_key(&doc, 3);
        assert_ne!(empty, mounted);
        let (brush, _) = cache.stroke(&doc, &st).unwrap();
        assert_eq!(mounted, cache.library_key(&doc.clone(), 4));
        assert!(Arc::ptr_eq(&brush, &cache.stroke(&doc, &st).unwrap().0));
        doc.mount_placed_resources([p.clone()]);
        assert_eq!(mounted, cache.library_key(&doc, 5), "mounting the same read retains the library");
        assert!(Arc::ptr_eq(&brush, &cache.stroke(&doc, &st).unwrap().0));

        let blob = ImageBlob::new("application/json", b"brush-cache-updated".to_vec());
        let mut updated = Document::new(20.0, 20.0);
        vectorcraft_brush::store(&mut updated, &[]);
        prime(&p, blob.bytes.clone(), (updated, Node::group(NodeId(0), vec![]), frame));
        doc.images.insert(p.key.clone(), blob);
        doc.mount_placed_resources([p]);
        assert_ne!(mounted, cache.library_key(&doc, 6), "a replacement read drops stale brushes");
        assert!(cache.stroke(&doc, &st).is_none());
        doc.drop_placed_resources();
        assert_eq!(ordinary, cache.library_key(&doc, 7));
        assert!(cache.stroke(&doc, &st).is_none());
    }

    /// The document names the placement in its stroke but does not mount the file.
    #[test]
    fn the_brushes_of_a_placed_file_stay_only_while_they_are_used() {
        use super::{Arc, BrushCache, StrokeLayer};
        use vectorcraft_doc::placed_document::{PageBox, prime};
        use vectorcraft_doc::{ImageBlob, LinkInfo, NodeId, PlacedDocument};
        let p = PlacedDocument {
            link: LinkInfo::new("swept-brushes.vectorcraft"),
            key: "swept-brushes-test".into(),
            bounding: false,
            page_box: PageBox::Crop,
            width: 20.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let doc = Document::new(20.0, 20.0);
        let blob = ImageBlob::new("application/json", b"swept-brushes".to_vec());
        prime(&p, blob.bytes, (Document::new(20.0, 20.0), Node::group(NodeId(0), vec![]), Rect::new(0.0, 0.0, 20.0, 20.0)));
        let mut st = StrokeLayer::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK), 1.0);
        st.brush = Some("3 pt. Round".into());
        st.brush_placement = Some(Arc::from(p.key.as_str()));

        let mut cache = BrushCache::default();
        cache.library(&doc, 1);
        // `brush` stands for the kept brush art made with it.
        let (brush, _) = cache.stroke(&doc, &st).expect("the file has the default brushes");
        cache.sweep(5);
        cache.library(&doc, 6);
        assert!(Arc::ptr_eq(&brush, &cache.stroke(&doc, &st).unwrap().0), "brush art made with the brush can be used again");
        drop(brush);
        cache.sweep(9);
        assert_eq!(cache.files.len(), 1, "kept for a few frames without the stroke");
        cache.sweep(10);
        assert!(cache.files.is_empty(), "dropped after them");

        // The renderer of pattern tiles starts frames that it never ends.
        let mut r = Renderer::new();
        r.brushes.library(&doc, r.stamp);
        assert!(r.brushes.stroke(&doc, &st).is_some());
        crate::pattern::draw_blank_tile(&mut r, &doc);
        assert_eq!(r.brushes.files.len(), 1);
        for _ in 0..4 {
            crate::pattern::draw_blank_tile(&mut r, &doc);
        }
        assert!(r.brushes.files.is_empty(), "tiles let go of brushes they do not draw with");
    }

    /// A frame that shows placed files draws a document and a copy of it with more symbols by turns.
    #[test]
    fn brush_art_that_shows_symbols_is_kept_while_two_documents_draw_by_turns() {
        use std::sync::Arc;
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_doc::{NodeKind, Symbol};

        let square = |half: f64| {
            let shape = shapes::rectangle(Rect::new(-half, -half, half, half));
            Arc::new(Node::path(vectorcraft_doc::NodeId(0), shape, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0)))
        };
        let symbol = |name: &str, half| Symbol { dynamic: false, name: name.into(), art: square(half) };
        let mut d = doc_with_line(Some("Stamp"), 1.0);
        d.symbols.push(symbol("Square", 4.0));
        let art = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Square".into(), xf: Affine::IDENTITY });
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        // The copy draws a line of its own.
        let mut copy = d.clone();
        copy.symbols.push(symbol("Other", 4.0));
        let line = copy.layers[0].children().unwrap()[0].id;
        copy.node_mut(line).unwrap().transform(Affine::translate((0.0, 20.0)), false);

        let mut r = Renderer::new();
        let first = [render(&mut r, &d).pixels, render(&mut r, &copy).pixels];
        assert_ne!(first[0], first[1]);
        let made = r.brushes.made;
        assert_eq!(made, 2, "one line in each");
        assert!([render(&mut r, &d).pixels, render(&mut r, &copy).pixels] == first);
        assert_eq!(r.brushes.made, made, "both lines keep their art");

        d.symbols[0].art = square(8.0);
        assert_ne!(render(&mut r, &d).pixels, first[0]);
        assert_eq!(r.brushes.made, made + 1, "a symbol with other art makes the line's art again");
    }

    #[test]
    fn a_brushed_clipping_path_pads_only_the_instance_that_paints_it() {
        use std::sync::Arc;
        use vectorcraft_doc::{NodeKind, Symbol, SymbolOverride};

        let mut d = Document::new(200.0, 200.0);
        let mut ap = Appearance::basic(Paint::None, Paint::None, 4.0);
        ap.stroke_mut().unwrap().brush = Some("10 pt. Oval".into());
        let mask = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(100.0, 0.0, 110.0, 10.0)), ap);
        let clip = Node::new(d.alloc_id(), NodeKind::Group { children: vec![Arc::new(mask)], clip: true });
        let shown = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let art = Node::group(d.alloc_id(), vec![Arc::new(shown), Arc::new(clip)]);
        d.symbols.push(Symbol { dynamic: true, name: "Brushed mask".into(), art: Arc::new(art) });
        let plain = Node::new(d.alloc_id(), NodeKind::SymbolInstance { symbol: "Brushed mask".into(), xf: Affine::IDENTITY });
        let mut painted = plain.clone();
        painted.extras_mut().symbol_overrides =
            vec![SymbolOverride { path: vec![1, 0], stroke: Some(Paint::solid(Color::BLACK)), ..Default::default() }];
        let symbols = d.symbol_boxes();
        assert_eq!(super::pad(&symbols, &plain), 0.0);
        let room = super::pad(&symbols, &painted);
        assert!((room - 72.0 * 2f64.sqrt()).abs() < 1e-6, "16 × the 4 pt stroke + 8, out to the points of its corners: {room}");
    }

    #[test]
    fn calligraphic_brush_paints_wider_than_the_stroke() {
        let mut r = Renderer::new();
        let plain = render(&mut r, &doc_with_line(None, 1.0));
        assert!(!dark(plain.pixel(100, 53)));
        let d = doc_with_line(Some("10 pt. Oval"), 1.0);
        let img = render(&mut r, &d);
        assert!(dark(img.pixel(100, 50)) && dark(img.pixel(100, 52)), "brush art is painted: {:?}", img.pixel(100, 52));
        assert!(!dark(img.pixel(100, 60)));
        // Second frame hits the cache and paints the same.
        let again = render(&mut r, &d);
        assert_eq!(again.pixels, img.pixels);
    }

    #[test]
    fn art_brush_piece_applies_its_root_mask() {
        use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Colorization};
        use vectorcraft_doc::OpacityMask;

        let mut d = doc_with_line(Some("Masked art"), 1.0);
        let mut art = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, -5.0, 10.0, 5.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let black = Node::path(
            d.alloc_id(),
            shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 100.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        art.extras_mut().mask = Some(Box::new(OpacityMask::new(black, true)));
        let brush = Brush {
            name: "Masked art".into(),
            kind: BrushKind::Art(ArtBrush { art, scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() }),
        };
        vectorcraft_brush::store(&mut d, &[brush]);

        let mut renderer = Renderer::new();
        for _ in 0..2 {
            let img = render(&mut renderer, &d);
            assert_eq!(img.pixel(100, 50), [255, 255, 255, 255]);
        }
    }

    /// Brush entries check the symbol sizes used by point type in linked masks.
    #[test]
    fn brush_inline_sizes_follow_the_symbols_in_mask_type() {
        use super::{Arc, InlineSizes};
        use vectorcraft_doc::{CharStyle, NodeId, NodeKind, OpacityMask, Symbol, TextObject, TextRun, text::InlineArt};

        let mut doc = Document::new(100.0, 100.0);
        let shape = |width| {
            let look = Appearance::basic(Paint::solid(Color::WHITE), Paint::None, 0.0);
            Node::path(NodeId(1), shapes::rectangle(Rect::new(0.0, 0.0, width, 20.0)), look)
        };
        let mut text = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
        text.runs = vec![TextRun::inline(InlineArt::new("Block"), CharStyle::default())];
        let mask = Node::new(NodeId(2), NodeKind::Text(Box::new(text)));
        let art = shape(100.0).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        let sizes = InlineSizes::of_all(&doc, [&art]);
        assert!(sizes.hold_in(&doc));
        doc.symbols.push(Symbol { name: "Block".into(), art: Arc::new(shape(10.0)), dynamic: false });
        assert!(!sizes.hold_in(&doc));
        let sizes = InlineSizes::of_all(&doc, [&art]);
        assert!(sizes.hold_in(&doc));
        doc.symbols[0].art = Arc::new(shape(30.0));
        assert!(!sizes.hold_in(&doc));
    }

    /// A proof that preserves the colors' numbers proofs an art brush's own colors, as it proofs
    /// the document's: the brush's blue shows as the simulated device shows that color's numbers.
    #[test]
    fn a_proof_that_preserves_numbers_proofs_brush_art() {
        use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Colorization};
        use vectorcraft_color::cms;

        let mut d = doc_with_line(Some("Blue art"), 1.0);
        let blue = Color::rgb(0.0, 0.0, 1.0);
        let art =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, -10.0, 10.0, 10.0)), Appearance::basic(Paint::solid(blue), Paint::None, 0.0));
        let brush = Brush {
            name: "Blue art".into(),
            kind: BrushKind::Art(ArtBrush { art, scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() }),
        };
        vectorcraft_brush::store(&mut d, &[brush]);
        let proof = cms::ProofSetup { target: cms::ProofTarget::Cmyk(cms::DEVICE_CMYK.into()), preserve_numbers: true, ..Default::default() };
        let want = cms::active().proof_color(&blue, &proof).map(|v| (v * 255.0).round() as i32);
        let opts = RenderOptions { proof: Some(proof), background: Some([255, 255, 255, 255]), ..Default::default() };
        let mut r = Renderer::new();
        for _ in 0..2 {
            let px = r.render(&d, 200, 100, Affine::IDENTITY, &opts).pixel(100, 50);
            assert!(want != [0, 0, 255], "{want:?}");
            // test-lint: allow all-unguarded a pixel is always four channels and a color three
            assert!(px.iter().zip(want).all(|(p, w)| (i32::from(*p) - w).abs() <= 2), "{px:?} vs {want:?}");
        }
    }

    /// A proof that preserves the colors' numbers keeps the channels a CMYK document's filters run
    /// on: an art brush's Color Halftone screens ink channels with the proof on, as with it off.
    #[test]
    fn a_proof_that_preserves_numbers_keeps_cmyk_filter_channels() {
        use vectorcraft_brush::{ArtBrush, ArtScale, Brush, BrushKind, Colorization};
        use vectorcraft_color::cms;

        let mut d = doc_with_line(Some("Halftone art"), 40.0);
        d.color_mode = vectorcraft_doc::ColorMode::Cmyk;
        let grey = Color::cmyk(0.3, 0.3, 0.3, 0.2);
        let mut art =
            Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, -10.0, 10.0, 10.0)), Appearance::basic(Paint::solid(grey), Paint::None, 0.0));
        art.appearance.effects =
            vec![vectorcraft_doc::Effect { id: "pixelate.colorHalftone".into(), params: serde_json::json!({"maxRadius": 4}), visible: true }];
        let brush = Brush {
            name: "Halftone art".into(),
            kind: BrushKind::Art(ArtBrush { art, scale: ArtScale::Stretch, colorization: Colorization::None, ..Default::default() }),
        };
        vectorcraft_brush::store(&mut d, &[brush]);
        let shown = |proof: Option<cms::ProofSetup>| {
            let opts = RenderOptions { proof, background: Some([255, 255, 255, 255]), ..Default::default() };
            Renderer::new().render(&d, 200, 100, Affine::IDENTITY, &opts).pixels
        };
        let plain = shown(None);
        assert!(plain.chunks(4).any(|p| p[..3] != [255, 255, 255]), "the brush draws");
        // The working CMYK space proofed from its own numbers shows the colors as they are shown.
        let proofed = shown(Some(cms::ProofSetup { target: cms::ProofTarget::WorkingCmyk, preserve_numbers: true, ..Default::default() }));
        let differ = plain.chunks(4).zip(proofed.chunks(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 8)).count();
        assert!(differ * 100 < plain.len() / 4, "{differ} of {} pixels differ", plain.len() / 4);
    }

    /// Object opacity fades a brushed stroke's art as a whole, with or without a dash and a fill:
    /// the same as the object at full opacity inside a group at that opacity.
    #[test]
    fn object_opacity_fades_a_brushed_stroke_once() {
        for (dashed, fill) in [(false, false), (true, false), (false, true), (true, true)] {
            let node = |d: &mut Document, opacity: f32| {
                let id = d.alloc_id();
                let fill = if fill { Paint::solid(Color::rgb(0.9, 0.1, 0.1)) } else { Paint::None };
                let mut ap = Appearance::basic(fill, Paint::solid(Color::BLACK), 1.0);
                let st = ap.stroke_mut().unwrap();
                st.brush = Some("10 pt. Oval".into());
                if dashed {
                    st.dash = Some(vectorcraft_doc::Dash { pattern: vec![12.0, 4.0], ..Default::default() });
                }
                let mut n = Node::path(id, shapes::rectangle(Rect::new(30.0, 30.0, 170.0, 70.0)), ap);
                n.opacity = opacity;
                n
            };
            let mut faded = Document::new(200.0, 100.0);
            let n = node(&mut faded, 0.5);
            let l = faded.layers[0].id;
            faded.insert(Some(l), 0, n).unwrap();
            let mut grouped = Document::new(200.0, 100.0);
            let n = node(&mut grouped, 1.0);
            let mut g = Node::group(grouped.alloc_id(), vec![std::sync::Arc::new(n)]);
            g.opacity = 0.5;
            let l = grouped.layers[0].id;
            grouped.insert(Some(l), 0, g).unwrap();
            let (a, b) = (render(&mut Renderer::new(), &faded), render(&mut Renderer::new(), &grouped));
            assert!(
                dark(
                    render(&mut Renderer::new(), &{
                        let mut d = Document::new(200.0, 100.0);
                        let n = node(&mut d, 1.0);
                        let l = d.layers[0].id;
                        d.insert(Some(l), 0, n).unwrap();
                        d
                    })
                    .pixel(30, 50)
                ),
                "the brush paints the edge"
            );
            let off =
                a.pixels.chunks(4).zip(b.pixels.chunks(4)).filter(|(x, y)| x.iter().zip(*y).any(|(p, q)| (*p as i32 - *q as i32).abs() > 2)).count();
            assert_eq!(off, 0, "dashed {dashed}, fill {fill}: {off} pixels differ from the object faded as a whole");
        }
    }

    #[test]
    fn unknown_brush_falls_back_to_plain_stroke_and_scatter_renders() {
        let mut r = Renderer::new();
        let img = render(&mut r, &doc_with_line(Some("No Such Brush"), 2.0));
        assert!(dark(img.pixel(100, 50)));
        let img = render(&mut r, &doc_with_line(Some("Dots"), 1.0));
        let dark_px = (20..180).filter(|x| dark(img.pixel(*x, 50))).count();
        assert!(dark_px > 20 && dark_px < 150, "dots leave gaps: {dark_px}");
    }

    #[test]
    fn brush_definition_edits_rerender() {
        let mut r = Renderer::new();
        let mut d = doc_with_line(Some("3 pt. Round"), 1.0);
        let a = render(&mut r, &d);
        let mut lib = vectorcraft_brush::library(&d);
        let round = lib.iter_mut().find(|b| b.name == "3 pt. Round").unwrap();
        let vectorcraft_brush::BrushKind::Calligraphic(c) = &mut round.kind else { panic!("a calligraphic brush") };
        c.size = 20.0;
        vectorcraft_brush::store(&mut d, &lib);
        let b = render(&mut r, &d);
        assert!(!dark(a.pixel(100, 58)) && dark(b.pixel(100, 58)));
    }

    /// Of two brushes with one name, a stroke that names it draws with the first.
    #[test]
    fn a_stroke_draws_with_the_first_of_two_brushes_with_its_name() {
        use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
        let nib = |size: f64| Brush { name: "Twin".into(), kind: BrushKind::Calligraphic(Calligraphic { size, ..Default::default() }) };
        let doc = |lib: &[Brush]| {
            let mut d = doc_with_line(Some("Twin"), 1.0);
            vectorcraft_brush::store(&mut d, lib);
            d
        };
        let (thin, wide) = (nib(1.0), nib(20.0));
        let first = render(&mut Renderer::new(), &doc(std::slice::from_ref(&thin))).pixels;
        let second = render(&mut Renderer::new(), &doc(std::slice::from_ref(&wide))).pixels;
        assert_ne!(first, second, "the two nibs paint differently");
        let both = render(&mut Renderer::new(), &doc(&[thin, wide])).pixels;
        assert!(both == first, "the stroke draws with the first brush named Twin");
    }

    #[test]
    fn stained_symbol_instance() {
        let mut d = Document::new(100.0, 100.0);
        let art = Node::path(
            vectorcraft_doc::NodeId(0),
            shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
            Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: std::sync::Arc::new(art) });
        let id = d.alloc_id();
        let mut inst = Node::new(id, vectorcraft_doc::NodeKind::SymbolInstance { symbol: "S".into(), xf: Affine::translate((50.0, 50.0)) });
        inst.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
        let l = d.layers[0].id;
        d.insert(Some(l), 0, inst).unwrap();
        let img = Renderer::new().render(&d, 100, 100, Affine::IDENTITY, &RenderOptions::default());
        assert_eq!(img.pixel(50, 50), [255, 0, 0, 255]);
    }

    #[test]
    fn an_instance_is_culled_by_the_brushed_strokes_in_its_art() {
        // The art: a line from (0, 40) to (0, 60) with a 1 pt stroke painted by a 20 pt round nib,
        // drawn from x -6. The line lies left of the view, and the nib paints 10 pt either side of it.
        let mut d = Document::new(100.0, 100.0);
        let mut lib = vectorcraft_brush::library(&d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = 20.0;
        vectorcraft_brush::store(&mut d, &lib);
        let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        let art = Node::path(vectorcraft_doc::NodeId(0), shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), ap);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: std::sync::Arc::new(art) });
        let id = d.alloc_id();
        let inst = Node::new(id, vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::translate((-6.0, 0.0)) });
        let l = d.layers[0].id;
        d.insert(Some(l), 0, inst).unwrap();
        let img = render(&mut Renderer::new(), &d);
        assert!(dark(img.pixel(1, 50)), "{:?}", img.pixel(1, 50));
    }

    #[test]
    fn a_repeat_is_culled_by_the_brush_art_of_what_it_holds() {
        // A one-by-one grid repeat of the line of the test above drawn from x -8, then of an
        // instance of a symbol of that line: the nib paints 10 pt either side of the line, into
        // the view.
        let line = |d: &mut Document| {
            let mut ap = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            ap.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            Node::path(d.alloc_id(), shapes::line((0.0, 40.0).into(), (0.0, 60.0).into()), ap)
        };
        for instance in [false, true] {
            let mut d = Document::new(100.0, 100.0);
            let mut lib = vectorcraft_brush::library(&d);
            let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
                panic!("the 3 pt. Round brush")
            };
            c.size = 20.0;
            vectorcraft_brush::store(&mut d, &lib);
            let moved = Affine::translate((-8.0, 0.0));
            let source = if instance {
                let art = line(&mut d);
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: std::sync::Arc::new(art) });
                Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::SymbolInstance { symbol: "Nib".into(), xf: moved })
            } else {
                let mut n = line(&mut d);
                n.transform(moved, false);
                n
            };
            let grid = vectorcraft_doc::TileType::Grid;
            let kind = vectorcraft_doc::RepeatKind::Grid {
                h_spacing: 0.0,
                v_spacing: 0.0,
                rows: 1,
                cols: 1,
                grid_type: grid,
                flip_rows: false,
                flip_cols: false,
            };
            let spec = vectorcraft_doc::RepeatSpec { kind, source: vec![std::sync::Arc::new(source)] };
            let repeat = Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::Repeat(spec));
            let l = d.layers[0].id;
            d.insert(Some(l), 0, repeat).unwrap();
            let img = render(&mut Renderer::new(), &d);
            assert!(dark(img.pixel(1, 50)), "an instance: {instance}; {:?}", img.pixel(1, 50));
        }
    }
}
