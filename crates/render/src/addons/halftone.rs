//! Color Effects' Vector Halftone: the art read for its dots ([`read`], which Object › Vector
//! Halftone uses too), and the art of an object with the live effect ([`art`]), which the
//! renderer draws, and the exporters and Expand Appearance write, in its place.
//!
//! The art is kept by the object's content and what it reads from the document (its symbols,
//! patterns, fonts and colour settings, as the live cache finds them, and its brushes): drawing, measuring or
//! exporting an object that hasn't changed takes the dots made before instead of sampling it again.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::ops::ControlFlow;
use std::sync::Arc;

use craft_geom::{BezPath, FillRule, PathData, Rect, Shape};
use vectorcraft_brush::serde_json::Value;
use vectorcraft_brush::{BrushKind, BrushLookup, Colorization};
use vectorcraft_color::{BlendMode, Color, Paint};
use vectorcraft_doc::placed_document::PlacedBrushIdentity;
use vectorcraft_doc::{Appearance, AppearanceItem, Document, LayerColor, MAX_COORD, Node, NodeId, NodeKind, StrokeLayer, SymbolBoxes};
use vectorcraft_effects::addons::halftone::{
    Halftone, Rules, Samples, Unstroked, art_outline, dot_nodes, holds_area, paint_bounds, split, without_white_strokes,
};

use crate::effects::stroke::{note_lobe_fallback, trim_key, with_lobe_fallback, without_lobe_fallback};
use crate::live::Found;
use crate::pattern::{Nesting, tile_depth, with_nesting};
use crate::{RenderOptions, Renderer, region_pixels};

/// How many halftone arts are kept, the most recently used first.
const KEPT: usize = 8;

/// A halftone art kept: the object it was made for, what that read from the document, whether its
/// 3D effects were sampled at Low quality ([`RenderOptions::three_d_draft`]), and the art (`None`:
/// the object draws as it is), with the trimming key, warnings from sampling, the local and mounted
/// brush libraries, and whether open paths draw without their fills in the library and in the
/// object. The pattern tiles sampled tell where the art can be used again ([`Nesting::serves`]).
type Kept =
    (Node, Found, bool, Option<Node>, u64, bool, crate::paint::DrawWarnings, (Option<Value>, bool, bool), Option<PlacedBrushIdentity>, Nesting);

#[cfg(not(test))]
static CACHE: std::sync::Mutex<Vec<Kept>> = std::sync::Mutex::new(Vec::new());

#[cfg(test)]
thread_local! {
    /// Each test thread keeps its own halftone arts, so a test's count of [`SAMPLED`] doesn't depend
    /// on what other tests drew.
    static CACHE: std::cell::RefCell<Vec<Kept>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Runs `f` on the halftone arts kept. `f` must not make halftone art, which reads them too.
fn with_cache<T>(f: impl FnOnce(&mut Vec<Kept>) -> T) -> T {
    #[cfg(not(test))]
    {
        f(&mut CACHE.lock().unwrap_or_else(std::sync::PoisonError::into_inner))
    }
    #[cfg(test)]
    {
        CACHE.with_borrow_mut(f)
    }
}

/// Warning when white strokes stay in the sampled art.
pub const UNCUT_STROKES_WARNING: &str = "The white strokes were halftoned with the art: they could not be cut apart from the objects over them";

thread_local! {
    static UNCUT_STROKES: Cell<u64> = const { Cell::new(0) };
}

/// Counts live halftone evaluations and cache hits with white strokes left in the dots.
pub fn uncut_strokes() -> u64 {
    UNCUT_STROKES.with(Cell::get)
}

/// Puts [`uncut_strokes`] back to an earlier `count`, for evaluations whose art is not written.
pub fn restore_uncut_strokes(count: u64) {
    UNCUT_STROKES.with(|c| c.set(count));
}

pub(crate) fn add_uncut_strokes(n: u64) {
    UNCUT_STROKES.with(|count| count.set(count.get().wrapping_add(n)));
}

#[cfg(test)]
thread_local! {
    /// How many times this thread sampled art for the live effect.
    pub(crate) static SAMPLED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times this thread measured the area that art is sampled over ([`source_bounds`]).
    pub(crate) static MEASURED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// `nodes` from `doc` drawn over `region` at `scale` pixels per point, as the dots read them: on
/// white as RGBA for a mono screen, as CMYK ink amounts for CMYK screens (`mono` false). `None`
/// when the pixels couldn't be made.
pub fn sample(doc: &Document, nodes: Vec<Node>, region: Rect, scale: f64, mono: bool, invert: bool) -> Option<Samples> {
    sample_drafted(doc, nodes, region, scale, mono, invert, false)
}

/// `doc` with only `nodes` as its art, bottom to top.
fn holding(doc: &Document, nodes: Vec<Node>) -> Document {
    let mut tmp = doc.clone();
    let mut layer = Node::layer(NodeId(u64::MAX), "halftone", LayerColor::Preset(0));
    if let Some(ch) = layer.children_mut() {
        *ch = nodes.into_iter().map(Arc::new).collect();
    }
    tmp.layers = vec![Arc::new(layer)];
    tmp
}

/// Art read for its halftone ([`read`]).
pub struct Read {
    /// What the dots are made from.
    pub samples: Samples,
    /// The outline Clip to Art clips the dots to.
    pub outline: Option<(BezPath, FillRule)>,
    /// White strokes to draw below the dots, bottom to top.
    pub below: Vec<Node>,
    /// White strokes to draw above the dots, bottom to top.
    pub above: Vec<Node>,
    /// Whether the art is nothing but white strokes.
    pub only_strokes: bool,
    /// Whether the strokes could not be cut apart from the art over them, and so stay in the art.
    pub uncut: bool,
}

impl Read {
    /// The screens of dots `ht` makes of the art over `bounds`, and how many dots there are
    /// ([`Halftone::layers`]). Art with only white strokes gives no dots.
    pub fn layers(&self, ht: &Halftone, bounds: Rect) -> (Vec<(PathData, Color)>, usize) {
        if self.only_strokes {
            return (vec![], 0);
        }
        ht.layers(&self.samples, bounds, self.outline.as_ref())
    }
}

/// `nodes` from `doc` read over `region` at `scale` pixels per point ([`Halftone::plan`]) for the
/// halftone `ht`: the white strokes taken out ([`without_white_strokes`]), what is left sampled
/// ([`sample`]), and with Clip to Art, the paper taken out of the pixels on its outline
/// ([`Samples::within`]). `draft` samples 3D effects at Low quality.
pub fn read(doc: &Document, nodes: Vec<Node>, ht: &Halftone, region: Rect, scale: f64, draft: bool) -> Option<Read> {
    let placed = shown_resources(doc, &nodes);
    let doc = placed.as_deref().unwrap_or(doc);
    let (Unstroked { art, below, above, uncut, .. }, outline) = separated(doc, nodes, ht, true);
    if vectorcraft_effects::render_allowance::is_active() {
        let (width, height) = region_pixels(region, scale);
        let display_passes = 1 + u64::from(Renderer::blends_in_cmyk(doc, &RenderOptions::default()));
        let passes = if ht.mono { display_passes } else { 2 } + u64::from(outline.is_some()) * display_passes;
        let pixels = (u64::from(width) * u64::from(height)).saturating_mul(passes);
        if !vectorcraft_effects::render_allowance::take_image(pixels) {
            return None;
        }
    }
    let only_strokes = art.is_empty();
    let paints = if outline.is_some() { paint_bounds(doc, &art) } else { vec![] };
    let mut samples = sample_drafted(doc, art, region, scale, ht.mono, ht.invert, draft)?;
    if vectorcraft_effects::render_allowance::refused() {
        return None;
    }
    if let Some(outline) = &outline {
        samples = samples.within(&coverage(doc, outline, region, scale), &paints)?;
    }
    Some(Read { samples, outline, below, above, only_strokes, uncut })
}

/// The outline that [`read`] clips the dots of `nodes` from `doc` to for the halftone `ht`. `None`
/// when it does not clip them.
pub fn read_outline(doc: &Document, nodes: Vec<Node>, ht: &Halftone) -> Option<(BezPath, FillRule)> {
    let placed = shown_resources(doc, &nodes);
    separated(placed.as_deref().unwrap_or(doc), nodes, ht, false).1
}

/// The document whose resources `nodes` are read with, when they show a placed document. Taking the
/// white strokes out of a live object replaces the placed documents in it with the art of their
/// files, which draws with the files' images, patterns and symbols. Those files are read again first
/// where the active color settings need it ([`crate::live::refresh_placed_files`]).
fn shown_resources(doc: &Document, nodes: &[Node]) -> Option<Arc<Document>> {
    if doc.images.is_empty() {
        return None;
    }
    let symbols = doc.symbol_boxes();
    let shown: Vec<&Node> = nodes.iter().filter(|n| crate::effects::shows_placed_document(&symbols, n)).collect();
    if shown.is_empty() {
        return None;
    }
    crate::live::refresh_placed_files(&symbols, shown);
    symbols.placed_resources()
}

/// Where the inverted dots of a halftone lie ([`inverted_paper`]).
pub(crate) enum InvertedPaper {
    /// Over the area the art is sampled over and as far as the dots reach past it.
    Unclipped,
    /// In the outline of the art, whose box this is.
    Clipped(Rect),
}

/// Where the inverted halftone `ht` of `object`, an object without its Vector Halftone effect, puts
/// its dots. `None` when it makes none: the art is only white strokes, or its outline has no area.
pub(crate) fn inverted_paper(doc: &Document, object: Node, ht: &Halftone) -> Option<InvertedPaper> {
    let nodes = vec![object];
    let placed = shown_resources(doc, &nodes);
    let (Unstroked { art, .. }, outline) = separated(placed.as_deref().unwrap_or(doc), nodes, ht, true);
    if art.is_empty() {
        return None;
    }
    let Some((outline, _)) = outline else { return Some(InvertedPaper::Unclipped) };
    // The box of an outline without a segment is one point at the origin.
    let area = outline.bounding_box();
    (area.width() > 0.0 && area.height() > 0.0).then_some(InvertedPaper::Clipped(area))
}

/// Does `ht`, the halftone of `n`, make dots that nothing clips: those without Clip to Art, and those of
/// art that has no outline, such as a symbol instance? False when the art is only white strokes.
pub(crate) fn leaves_dots_free(doc: &Document, n: &Node, ht: &Halftone) -> bool {
    if holds_area(n) {
        return !ht.clip;
    }
    let nodes = vec![split(n).0];
    let measure = || {
        let placed = shown_resources(doc, &nodes);
        let (Unstroked { art, .. }, outline) = separated(placed.as_deref().unwrap_or(doc), nodes.clone(), ht, true);
        !art.is_empty() && outline.is_none()
    };
    crate::effects::measuring_effects(|| without_lobe_fallback(measure))
}

/// How many objects, anchors and bytes of type [`separated`] may make to measure brush art with live effects.
/// Brush art past them counts as reaching everything, so white strokes under it stay in the dots.
const MOST_BRUSH_PIECES: usize = 10 * crate::effects::MAX_LOOKED_AT;

/// `nodes` with their white strokes apart for the halftone `ht` ([`without_white_strokes`]), and the
/// outline Clip to Art clips the dots to. With `retry_unclipped`, a missing outline lets the
/// separation run again using the rules for unclipped dots.
fn separated(doc: &Document, nodes: Vec<Node>, ht: &Halftone, retry_unclipped: bool) -> (Unstroked, Option<(BezPath, FillRule)>) {
    // Inverted dots that are not clipped fill the paper too, so no stroke can go below them.
    let (brushes, brush_effects) = (BrushLookup::default(), crate::effects::BrushArtBaker::default());
    // The brush pieces that every measurement of the separation may make together.
    let pieces_left = Cell::new(MOST_BRUSH_PIECES);
    let live_brush_reach = |symbols: &SymbolBoxes, n: &Node| {
        let mut left = pieces_left.get();
        let reach = brush_effects.reach_past_paths_within(symbols, &brushes, n, &mut left);
        pieces_left.set(left);
        reach.min(MAX_COORD)
    };
    let rules = Rules {
        below: ht.clip || !ht.invert,
        fills_clips: ht.invert,
        dot_reach: ht.dot_reach(),
        shadows: !ht.clip,
        whole: &|s| draws_whole(doc, &brushes, s),
        brush_reach: &vectorcraft_brush::reach,
        symbol_brush_reach: vectorcraft_brush::instance_reach,
        live_brush_reach: &live_brush_reach,
    };
    let original = (ht.clip && retry_unclipped).then(|| nodes.clone());
    let mut separated = without_white_strokes(doc, nodes, &rules);
    let brush_pieces = |path: &PathData, s: &StrokeLayer, left: &mut usize| {
        s.brush.as_ref()?;
        vectorcraft_brush::node_pieces_within(&brushes, doc, &stroked(path.clone(), s), left)
    };
    let outline = if ht.clip { art_outline(doc, separated.shape.as_ref().unwrap_or(&separated.art), &brush_pieces) } else { None };
    if let Some(nodes) = original
        && outline.is_none()
        && !separated.art.is_empty()
    {
        let unclipped = Rules { below: !ht.invert, dot_reach: ht.unclipped_dot_reach(), shadows: true, ..rules };
        separated = without_white_strokes(doc, nodes, &unclipped);
    }
    (separated, outline)
}

/// Whether stroke `s` paints all it draws in its own color: a brush, with the settings the stroke
/// has for it, may paint in the colors of its art instead.
fn draws_whole(doc: &Document, brushes: &BrushLookup, s: &StrokeLayer) -> bool {
    let Some(brush) = brushes.stroke(doc, s) else { return true };
    let own = brush.with_stroke_options(&s.brush_options);
    let brush = own.as_ref().unwrap_or(&brush);
    if matches!(&brush.kind, BrushKind::Scatter(scatter) if scatter.brightness_jitter != 0.0) {
        return false;
    }
    matches!(&brush.kind, BrushKind::Calligraphic(_) | BrushKind::Bristle(_))
        || (brush.kind.colorization() == Colorization::Tints && brush.art().into_iter().all(tints_art))
}

fn tints_art(art: &Node) -> bool {
    let tints_paint = |paint: &Paint| matches!(paint, Paint::None | Paint::Solid { .. });
    let keeps_color = |effect: &vectorcraft_doc::Effect| !effect.visible || vectorcraft_effects::is_geometry_only(&effect.id);
    let tints_item = |item: &AppearanceItem| item.blend() == BlendMode::Normal && tints_paint(item.paint()) && item.effects().iter().all(keeps_color);
    art.try_walk(&mut |n| {
        let tints_kind = match &n.kind {
            NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Path { .. } | NodeKind::Compound { .. } => true,
            NodeKind::Text(t) => {
                t.runs.iter().all(|r| r.inline.is_none() && tints_paint(&r.style.fill) && tints_paint(&r.style.stroke))
                    && t.type_path_appearance().is_none()
            }
            _ => false,
        };
        if tints_kind && n.blend == BlendMode::Normal && n.appearance.items.iter().all(tints_item) && n.appearance.effects.iter().all(keeps_color) {
            ControlFlow::Continue(())
        } else {
            ControlFlow::Break(())
        }
    })
    .is_continue()
}

/// `path` with nothing but `stroke`.
fn stroked(path: PathData, stroke: &StrokeLayer) -> Node {
    let appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke.clone())], ..Default::default() };
    Node::path(NodeId(0), path, appearance)
}

/// How much of each pixel over `region` the area in `outline` covers, as a byte.
fn coverage(doc: &Document, outline: &(BezPath, FillRule), region: Rect, scale: f64) -> Vec<u8> {
    let mut area =
        Node::path(NodeId(u64::MAX - 1), PathData::from_bezpath(&outline.0), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
    if let NodeKind::Path { rule, .. } = &mut area.kind {
        *rule = outline.1;
    }
    let px = Renderer::for_pictures().render_region_with(&holding(doc, vec![area]), region, scale, &RenderOptions::default()).pixels;
    px.as_chunks::<4>().0.iter().map(|p| p[3]).collect()
}

/// [`sample`], with the 3D effects' rendered images made at Low quality when `draft` is set.
fn sample_drafted(doc: &Document, nodes: Vec<Node>, region: Rect, scale: f64, mono: bool, invert: bool, draft: bool) -> Option<Samples> {
    let tmp = holding(doc, nodes);
    let mut r = Renderer::for_pictures();
    let (w, h) = region_pixels(region, scale);
    // The sample's pixel coordinates are not the root picture's coordinates.
    // Attribute refusals conservatively to that root raster or definition.
    let px = crate::placed_document::refusal::with_uncertain_reach(|| {
        if mono {
            let white = RenderOptions { background: Some([255, 255, 255, 255]), skip_templates: true, three_d_draft: draft, ..Default::default() };
            r.render_region_with(&tmp, region, scale, &white).pixels
        } else {
            r.render_region_inks(&tmp, region, scale, &RenderOptions { skip_templates: true, three_d_draft: draft, ..Default::default() })
        }
    });
    Samples::new(px, (w as usize, h as usize), region, scale, mono, invert)
}

/// The art of `n`, an object with a visible Vector Halftone effect, in `doc`
/// ([`vectorcraft_effects::addons::halftone::halftone_art`]): `n`'s dots as the effect's last
/// visible settings make them from `n` drawn without the effect, over its painted bounds, in a
/// group that takes `n`'s place. `None` without the effect, or when the art has no area or would
/// take too many cells: `n` then draws as it is.
pub fn art(doc: &Document, n: &Node) -> Option<Node> {
    drafted_art(doc, n, false)
}

/// Mixes the reads of placed files and their ended pauses into `found`'s key, on the canvas and for
/// art that shows a placed file: a pattern the dots are sampled from can show a file's preview.
pub(crate) fn hash_placed_reads(found: &mut Found) {
    if !found.2.is_empty() && crate::placed_document::reads_later() {
        let mut hash = DefaultHasher::new();
        (found.0, vectorcraft_doc::placed_document::reads_revision(), crate::placed_document::pauses_ended()).hash(&mut hash);
        found.0 = hash.finish();
    }
}

/// [`art`], with the 3D effects of `n` sampled at Low quality when `draft` is set, as the canvas
/// draws them while a 3D and Materials panel control is dragged.
pub(crate) fn drafted_art(doc: &Document, n: &Node, draft: bool) -> Option<Node> {
    let ht = Halftone::of(n)?;
    // Strict evaluation must see any outline failure in the source, and one that requires whole
    // geometry effects any effect left incomplete there. The dots of the first may omit partial
    // outlines the canvas draws, so they cannot replace the shared result.
    // Limited sampling must also count nested work without sharing incomplete dots.
    if vectorcraft_effects::requires_complete_outlines()
        || vectorcraft_effects::requires_whole_effects()
        || vectorcraft_effects::render_allowance::is_active()
    {
        return make(doc, n, &ht, draft);
    }
    let mut found = Renderer::new().live_found(&doc.symbol_boxes(), &Arc::new(n.clone()));
    hash_placed_reads(&mut found);
    let trim = trim_key();
    // The library, whether its open paths draw without their fills, and whether those of the object
    // do: an object of a document made ready to draw has the marks for them already.
    let brushes = (doc.unknown.get(vectorcraft_brush::DOC_KEY), doc.hides_open_fills(), doc.setup.dont_fill_open_paths);
    let mounted = doc.mounted_brush_identity();
    let depth = tile_depth();
    let same = |(node, was, drafted, _, key, _, _, (stored, hidden, unfilled), mounts, nesting): &Kept| {
        was.0 == found.0
            && *drafted == draft
            && *key == trim
            && nesting.serves(depth)
            && node == n
            && (stored.as_ref(), *hidden, *unfilled) == brushes
            && *mounts == mounted
    };
    let found_art = with_cache(|cache| {
        let at = cache.iter().position(same)?;
        let kept = cache.remove(at);
        let (_, _, _, art, _, fallback, warnings, _, _, nesting) = &kept;
        let found = (art.clone(), *fallback, warnings.clone(), *nesting);
        cache.insert(0, kept);
        Some(found)
    });
    if let Some((art, fallback, warnings, nesting)) = found_art {
        if fallback {
            note_lobe_fallback();
        }
        warnings.replay();
        nesting.note();
        return art;
    }
    // Sampling draws other objects that may have the effect: not inside `with_cache`.
    let warnings = crate::paint::DrawMark::now();
    let previews = crate::placed_document::stand_ins();
    let placement_visits = crate::placed_document::placement_expansion_visits();
    let measured_replays = crate::placed_document::measured_placement_replays();
    let ((art, fallback), nesting) = with_nesting(|| with_lobe_fallback(|| make(doc, n, &ht, draft)));
    if crate::placed_document::stand_ins() != previews
        || crate::placed_document::placement_expansion_visits() != placement_visits
        || crate::placed_document::measured_placement_replays() != measured_replays
    {
        // A pending preview or a sample that visited nested placements depends on
        // the frame. Keeping its dots would let the next sample skip that work.
        return art;
    }
    let warnings = warnings.warnings();
    let brushes = (brushes.0.cloned(), brushes.1, brushes.2);
    with_cache(|cache| {
        cache.insert(0, (n.clone(), found, draft, art.clone(), trim, fallback, warnings, brushes, mounted, nesting));
        cache.truncate(KEPT);
    });
    art
}

/// The painted bounds that `object`, an object without its Vector Halftone effect, is sampled over:
/// [`read`] samples it as an export draws it, so it is measured that way on screen too. The guides
/// and template layers in it count in every view: the cells of the dots are laid out over the same
/// area whether or not the view hides them. Brush art counts too in a measurement that leaves it out
/// ([`crate::brush_fx::without_brush_art`]), as the dots are made from it.
pub(crate) fn source_bounds(doc: &Document, object: &Node) -> Option<Rect> {
    let at = std::ptr::from_ref(doc) as usize;
    let kept = SOURCES.with_borrow(|s| s.kept.iter().find(|(d, n, _)| *d == at && n.id == object.id && n == object).map(|(.., b)| *b));
    if let Some(b) = kept {
        return b;
    }
    let _within = WithinSource::enter();
    #[cfg(test)]
    MEASURED.with(|c| c.set(c.get() + 1));
    let _export = crate::placed_document::LayerMode::EXPORT.enter();
    let _all = crate::view_items::ViewItems::measure_all();
    let b = crate::brush_fx::with_brush_art(|| crate::drawn_bounds(doc, object));
    if vectorcraft_effects::render_allowance::refused() {
        return b;
    }
    SOURCES.with_borrow_mut(|s| {
        if s.kept.len() == MOST_SOURCES {
            s.kept.pop_front();
        }
        s.kept.push_back((at, object.clone(), b));
    });
    b
}

/// The most sources [`Sources`] keeps, the ones measured last.
const MOST_SOURCES: usize = 1024;

/// The sources measured inside a [`source_bounds`] that has not returned: the halftones nested in its
/// object ask for each other's sources again. Nothing is kept once the outermost one returns.
#[derive(Default)]
struct Sources {
    /// How many calls of [`source_bounds`] are running.
    running: usize,
    /// The address of the document, the object without its Vector Halftone effect, and its bounds. The
    /// documents made inside one measurement all have the symbols of its document, so an address that
    /// is used again stands for the same art.
    kept: VecDeque<(usize, Node, Option<Rect>)>,
}

thread_local! {
    static SOURCES: RefCell<Sources> = RefCell::default();
}

/// While alive: a [`source_bounds`] is running on this thread.
struct WithinSource;

impl WithinSource {
    fn enter() -> Self {
        SOURCES.with_borrow_mut(|s| s.running += 1);
        Self
    }
}

impl Drop for WithinSource {
    fn drop(&mut self) {
        SOURCES.with_borrow_mut(|s| {
            s.running -= 1;
            if s.running == 0 {
                s.kept.clear();
            }
        });
    }
}

/// [`drafted_art`] made: `n` sampled, its dots built and its white strokes put around them. The dots
/// are of all `n` draws, for a measurement without brush art too: the art is kept.
fn make(doc: &Document, n: &Node, ht: &Halftone, draft: bool) -> Option<Node> {
    crate::brush_fx::with_brush_art(|| make_dots(doc, n, ht, draft))
}

fn make_dots(doc: &Document, n: &Node, ht: &Halftone, draft: bool) -> Option<Node> {
    #[cfg(test)]
    SAMPLED.with(|c| c.set(c.get() + 1));
    let (object, mut group) = split(n);
    let bounds = source_bounds(doc, &object)?;
    let (region, scale) = ht.plan(bounds)?;
    ht.count_work(region, scale);
    let read = read(doc, vec![object], ht, region, scale, draft)?;
    if read.uncut {
        add_uncut_strokes(1);
    }
    let (layers, _) = read.layers(ht, bounds);
    if let Some(ch) = group.children_mut() {
        let kept = |mut stroke| {
            use_source_id(&mut stroke, n.id);
            Arc::new(stroke)
        };
        ch.extend(read.below.into_iter().map(kept));
        ch.extend(dot_nodes(layers, ht.mono, &mut || n.id));
        ch.extend(read.above.into_iter().map(kept));
    }
    Some(group)
}

/// Give each stroke piece the source ID while preserving live effect seeds.
fn use_source_id(n: &mut Node, id: NodeId) {
    let mut effects = n.appearance.effects.iter().chain(n.appearance.items.iter().flat_map(AppearanceItem::effects));
    if !effects.any(vectorcraft_effects::is_id_seeded) {
        n.id = id;
    }
    for child in n.children_mut().into_iter().flatten() {
        use_source_id(Arc::make_mut(child), id);
    }
}

#[cfg(test)]
mod tests;
