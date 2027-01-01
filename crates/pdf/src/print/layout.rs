//! Where each printed page's art goes: the artboards (or all the art) that print, the paper's
//! orientation, the scale, the placement on the imageable area (of one copy, or of a grid of
//! copies per sheet) or the tiles, and the turns and mirroring of the page (flipped orientation,
//! emulsion down, transverse).
//!
//! The art is placed in a drawing space: the paper (y down from its top-left corner), or, when
//! tiling, the whole printed area (the artboard grown by its bleed and marks) from its top-left
//! corner, of which each page shows one tile.

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use kurbo::{Affine, Rect, Vec2};
use serde::Serialize;
use vectorcraft_doc::marks::{PrinterMarks, outset};
use vectorcraft_doc::range::parse_range;
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeKind, StrokeLayer, SymbolBoxes};

use super::{Emulsion, Orientation, PrintArtboards, PrintScaling, PrintSettings};
use crate::PdfError;

/// Most tiles of one artboard.
pub const MAX_TILES: usize = 1000;

/// Most copies of one artboard on a sheet ([`PrintSettings::copies_per_sheet`]).
pub const MAX_COPIES_PER_SHEET: usize = 1000;

/// One page of the job, before copies and inks.
#[derive(Clone, Debug)]
pub(crate) struct Layout {
    /// The artboard (`None`: all the art, artboards ignored).
    pub artboard: Option<usize>,
    /// The tile (0-based) of how many.
    pub tile: Option<(usize, usize)>,
    /// The page size in points (turned when transverse).
    pub size: (f64, f64),
    /// The imageable area in page space.
    pub imageable: Rect,
    /// How the paper is turned.
    pub orientation: Orientation,
    /// Horizontal and vertical scale (1 = 100%).
    pub scale: (f64, f64),
    /// Drawing space → page space.
    pub view: Affine,
    /// The tile, in drawing space.
    pub window: Option<Rect>,
    /// Document space → drawing space.
    pub place: Affine,
    /// The art that prints on this page, in document space (within the bleed box).
    pub area: Rect,
    /// The artboard in drawing space, and its bleed there (`[top, bottom, left, right]`): where
    /// the marks go.
    pub trim: Rect,
    pub bleed: [f64; 4],
    /// The TrimBox and BleedBox in page space (around every copy with copies per sheet).
    pub page_trim: Rect,
    pub page_bleed: Rect,
    /// With copies per sheet, where each copy goes: its move in drawing space from where
    /// [`Self::place`] puts the art, across then down (the first is zero). Empty: one copy.
    pub copies: Vec<Vec2>,
}

/// The tiles of one artboard (`print.preview`).
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TileGrid {
    /// 0-based artboard (`None`: artboards ignored).
    pub artboard: Option<usize>,
    pub columns: usize,
    pub rows: usize,
    /// The 1-based tiles that print.
    pub printed: Vec<usize>,
    /// Every tile as `[x0, y0, x1, y1]` in document space, across then down.
    pub tiles: Vec<[f64; 4]>,
    /// The paper's unprintable edges before its turns, `[left, top, right, bottom]` (pt).
    #[serde(skip)]
    pub edges: [f64; 4],
}

/// Most objects and anchors made to measure the brush art of one job, most made to measure the letters in its
/// symbols and live objects, and most made for the art that placed files paint past their boxes
/// ([`measured_document`]). The objects past it are measured with the room for that art. As many more are made to
/// measure the brush art of the files among them.
const MAX_BRUSH_ART: usize = 20 * vectorcraft_effects::MAX_LOOKED_AT;

/// The warning for a page sized to its art, with Ignore Artboards, that holds brush art whose live effects can't
/// be measured.
const BRUSH_EFFECTS_CUT: &str = "the page may cut off live effects in brush art that can't be measured";

/// What measures the art that prints.
struct Measure<'a> {
    doc: &'a Document,
    symbols: SymbolBoxes<'a>,
    /// Symbol boxes with room for brush art ([`SymbolBoxes::with_brush_art`]).
    roomy: SymbolBoxes<'a>,
    brushes: vectorcraft_brush::BrushLookup,
    /// Measures brush art with the live effects in it.
    brush_effects: vectorcraft_effects::BrushArtBaker,
    /// What is left of [`MAX_BRUSH_ART`].
    left: Cell<usize>,
    /// The brush art measured, by the object's address: each object is measured once for all the
    /// artboards.
    measured: RefCell<HashMap<*const Node, Option<Option<Rect>>>>,
    /// The box of the brush art in a placed file, in the coordinates of the file, by its key
    /// ([`Self::file_brush_art`]).
    in_files: RefCell<HashMap<String, Option<Rect>>>,
    /// How far live effects in brush art paint, by the object's address and the place of the fill or stroke that
    /// it is measured with alone (`None`: with all of them).
    reaches: RefCell<HashMap<(*const Node, Option<usize>), f64>>,
    /// The boxes of the letters measured, by the object's address ([`Self::glyphs`]).
    letters: RefCell<HashMap<*const Node, Option<Rect>>>,
    /// What is left of [`MAX_BRUSH_ART`] for the letters.
    letters_left: Cell<usize>,
    /// The document holds a placed file.
    has_placed: bool,
}

impl<'a> Measure<'a> {
    fn new(doc: &'a Document) -> Self {
        Self {
            doc,
            symbols: doc.symbol_boxes(),
            roomy: doc.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach),
            brushes: Default::default(),
            brush_effects: Default::default(),
            left: Cell::new(MAX_BRUSH_ART),
            measured: Default::default(),
            in_files: Default::default(),
            reaches: Default::default(),
            letters: Default::default(),
            letters_left: Cell::new(MAX_BRUSH_ART),
            has_placed: doc.has_placed(),
        }
    }

    /// The box of the brush art that the brushed strokes of `n` and of the objects in it draw. `Some(None)`
    /// when they draw none, and `None` when it can't be measured. `n` is held in the document.
    fn brush_art(&self, n: &Node) -> Option<Option<Rect>> {
        if let Some(art) = self.measured.borrow().get(&std::ptr::from_ref(n)) {
            return *art;
        }
        let art = self.measured_brush_art(n);
        self.measured.borrow_mut().insert(n, art);
        art
    }

    /// [`Self::brush_art`], measured each time, so `n` can be an object that the document does not hold.
    fn measured_brush_art(&self, n: &Node) -> Option<Option<Rect>> {
        let mut brush =
            |path: &kurbo::BezPath, st: &StrokeLayer, left: &mut usize| self.brush_effects.box_along(&self.symbols, &self.brushes, path, st, left);
        taking_from(&self.left, |left| vectorcraft_effects::brush_art_box(self.doc, n, left, &mut brush))
    }

    /// The box of the brush art in `n`, a placed file that the document has mounted, without the effects on `n`.
    /// The art of a file is measured once for all its places. Brush art that can't be measured counts in the box of
    /// the file's art with the room that it can take on each side ([`brush_room`]). Live effects in it count up to
    /// `unmeasured` pt past that room when they can't be measured either. `None` without brush art.
    fn file_brush_art(&self, n: &Node, unmeasured: f64) -> Option<Rect> {
        let NodeKind::PlacedDocument(p) = &n.kind else { return None };
        let xf = p.art_xf(self.doc.mounted_placement(p)?.frame)?;
        let in_file = || {
            let art = self.doc.placed_art_of(&p.key)?;
            if let Some(drawn) = self.measured_brush_art(&art) {
                return drawn;
            }
            let b = art.visual_bounds_with(&self.symbols)?;
            let effects = Some(self.measured_reach(&art)).filter(|reach| *reach < vectorcraft_doc::MAX_COORD);
            Some(brush_room(&art, b, effects.unwrap_or(unmeasured), self)).filter(|room| *room != b)
        };
        let art = *self.in_files.borrow_mut().entry(p.key.clone()).or_insert_with(in_file);
        art.map(|b| xf.transform_rect_bbox(b))
    }

    /// The box of the brush art of `n` when `n` shows a placed file, itself, in an object in it or through a
    /// symbol. That art counts where it is, also past the room that [`printed`] gives. `None` without brush art,
    /// and where it can't be measured: it then counts in that room.
    fn placed_brush_art(&self, n: &Node) -> Option<Rect> {
        if !self.has_placed {
            return None;
        }
        let mut shows = false;
        n.walk(&mut |n| shows |= matches!(n.kind, NodeKind::PlacedDocument(_) | NodeKind::SymbolInstance { .. }));
        shows.then(|| self.brush_art(n)).flatten().flatten()
    }

    /// How far the live effects in the brush art of `n` and of the objects in it paint past its box:
    /// [`vectorcraft_doc::MAX_COORD`] when that can't be measured, and 0 when no stroke in it has a brush. `n` is
    /// held in the document.
    fn effects_reach(&self, n: &Node) -> f64 {
        self.kept_reach((n, None), n)
    }

    /// [`Self::effects_reach`] of `styled`, measured once for all the artboards and kept for `key`.
    fn kept_reach(&self, key: (*const Node, Option<usize>), styled: &Node) -> f64 {
        if let Some(reach) = self.reaches.borrow().get(&key) {
            return *reach;
        }
        let reach = self.measured_reach(styled);
        self.reaches.borrow_mut().insert(key, reach);
        reach
    }

    /// [`Self::effects_reach`], measured each time, so `n` can be an object that the document does not hold.
    fn measured_reach(&self, n: &Node) -> f64 {
        let reach = self.brush_effects.reach(&self.roomy, &self.brushes, n);
        // `reach` takes a placed file to draw with the brushes that it holds, also when no stroke in it has one.
        let unused = reach >= vectorcraft_doc::MAX_COORD && !vectorcraft_effects::draws_brush_art(&self.roomy, n);
        if unused { 0.0 } else { reach }
    }

    /// The box of the letters of `n`, which can draw past the box of their frame or path, and past that of the
    /// symbol, live object or placed file they are in ([`vectorcraft_effects::letters_box`]). It is measured once
    /// for all the artboards. `n` is held in the document.
    fn glyphs(&self, n: &Node) -> Option<Rect> {
        if let Some(letters) = self.letters.borrow().get(&std::ptr::from_ref(n)) {
            return *letters;
        }
        let letters = self.measured_glyphs(n);
        self.letters.borrow_mut().insert(n, letters);
        letters
    }

    /// [`Self::glyphs`], measured each time, so `n` can be an object that the document does not hold.
    fn measured_glyphs(&self, n: &Node) -> Option<Rect> {
        taking_from(&self.letters_left, |left| vectorcraft_effects::letters_box(&self.symbols, n, left))
    }
}

/// What `measure` gives for one object, with at most [`vectorcraft_effects::MAX_LOOKED_AT`] of the objects and
/// anchors in `left` to make. Those that it makes come off `left`.
fn taking_from<T>(left: &Cell<usize>, measure: impl FnOnce(&mut usize) -> T) -> T {
    let most = left.get().min(vectorcraft_effects::MAX_LOOKED_AT);
    let mut rest = most;
    let measured = measure(&mut rest);
    left.set(left.get().saturating_sub(most - rest));
    measured
}

/// Calls `f` with each object of `n` that prints, its box and that box with the room for brush art
/// ([`brush_room`]), the live effects in that art included: visible, not on a template layer and not a guide
/// (layers are already picked by the Print Layers option). Symbol instances are measured by their art.
fn printed(n: &Node, measure: &Measure, f: &mut impl FnMut(&Node, Rect, Rect)) {
    if !n.visible {
        return;
    }
    match &n.kind {
        NodeKind::Layer { template: true, .. } | NodeKind::Path { guide: true, .. } => {}
        NodeKind::Layer { children, .. } | NodeKind::Group { children, clip: false } => {
            for c in children {
                printed(c, measure, f);
            }
        }
        _ => {
            if let Some(b) = n.visual_bounds_with(&measure.symbols) {
                f(n, b, brush_room(n, b, measure.effects_reach(n), measure));
            }
        }
    }
}

/// `b`, the box of `n`, with the room that brush art can paint past it, and `effects` more. That is the art of the
/// brushed strokes of `n`, of the objects in it ([`vectorcraft_brush::reach_within`]) and of the placed files that
/// it shows ([`vectorcraft_effects::file_brush_reach`]).
fn brush_room(n: &Node, b: Rect, effects: f64, measure: &Measure) -> Rect {
    let in_files = if measure.has_placed { vectorcraft_effects::file_brush_reach(&measure.roomy, n) } else { 0.0 };
    // test-lint: allow brush-reach `effects` holds the live effects in the brush art
    let reach = vectorcraft_brush::reach_within(&measure.roomy, n) + in_files + effects;
    let room = n.visual_bounds_with(&measure.roomy).unwrap_or(b);
    if reach > 0.0 { room.inflate(reach, reach) } else { room }
}

/// Does the box `b` of an object, which can have no area, reach into the region `r`?
fn overlaps(b: Rect, r: Rect) -> bool {
    b.intersect(r).area() > 0.0 || r.contains_rect(b)
}

/// Is a visible effect on `n` or on an object in it, or on one of their fills and strokes?
fn has_effects(n: &Node) -> bool {
    let mut any = false;
    n.walk(&mut |n| any |= has_own_effects(n));
    any
}

/// Is a visible effect on `n` itself, on its type path, or on one of their fills and strokes?
fn has_own_effects(n: &Node) -> bool {
    has_own_effects_but(n, &|_| false)
}

/// [`has_own_effects`], without those that `skipped` is true of.
fn has_own_effects_but(n: &Node, skipped: &dyn Fn(&Effect) -> bool) -> bool {
    let counts = |ap: &Appearance| ap.effects.iter().chain(ap.items.iter().flat_map(|item| item.effects())).any(|e| e.visible && !skipped(e));
    let frame = match &n.kind {
        NodeKind::Text(t) => t.type_path_appearance(),
        _ => None,
    };
    counts(&n.appearance) || frame.is_some_and(counts)
}

/// `doc` for finding the art in a region. A placed file whose art can paint past the box that it is placed by
/// counts where that art is, and not in the box. A file whose art is too large to make counts in the box of its
/// art, and in the boxes of its letters and its brush art, which can reach past that one. Live effects in that
/// brush art count up to `unmeasured` pt past it when they can't be measured.
fn measured_document(doc: &Document, unmeasured: f64) -> Cow<'_, Document> {
    let measure = Measure::new(doc);
    let beside = |n: &Node| -> Vec<Rect> { [measure.measured_glyphs(n), measure.file_brush_art(n, unmeasured)].into_iter().flatten().collect() };
    vectorcraft_effects::with_outlying_files_as_art(doc, MAX_BRUSH_ART, &beside)
}

/// Is there art that prints in `r`, the art brushes draw included?
pub(crate) fn has_art(doc: &Document, r: Rect) -> bool {
    let doc = measured_document(doc, vectorcraft_doc::MAX_COORD);
    let measure = Measure::new(&doc);
    doc.layers.iter().any(|l| covers(&measure, l, r))
}

/// Does one of `nodes`, objects of `doc`, reach into an area that prints with `set`: an artboard picked with its bleed, or
/// all the art? They do too where no area can be told, as the job then says why.
pub(super) fn any_prints(doc: &Document, set: &PrintSettings, nodes: &[&Node]) -> bool {
    let Ok(areas) = regions(doc, set) else { return true };
    let [top, bottom, left, right] = crate::page_bleed(&set.bleed, doc);
    let mut picked = doc.clone();
    picked.layers = nodes.iter().map(|&n| Arc::new(n.clone())).collect();
    let picked = measured_document(&picked, vectorcraft_doc::MAX_COORD);
    let measure = Measure::new(doc);
    areas.iter().any(|(_, r)| {
        let r = Rect::new(r.x0 - left, r.y0 - top, r.x1 + right, r.y1 + bottom);
        picked.layers.iter().any(|n| covers(&measure, n, r))
    })
}

/// Does the box of `n`, or of an object in it, reach into `r`, the art brushes draw included? The room
/// for brush art tells which objects to measure it for, and stands in for it where it can't be
/// measured.
fn covers(measure: &Measure, n: &Node, r: Rect) -> bool {
    let hit = |b: Rect| overlaps(b, r);
    let mut any = false;
    printed(n, measure, &mut |n, b, room| {
        any = any
            || hit(b)
            || (hit(room) && measure.brush_art(n).is_none_or(|art| art.is_some_and(hit)))
            || measure.placed_brush_art(n).is_some_and(hit)
            || measure.glyphs(n).is_some_and(hit);
    });
    any
}

/// Most objects inside one another, as symbols in the art of symbols, that [`Blanks`] looks at by the art
/// they draw for the Crop Marks in them.
const MAX_MARKED_ART: usize = 8;

/// Finds the regions that no art prints in, for Skip Blank Artboards.
struct Blanks<'a> {
    doc: &'a Document,
    measure: Measure<'a>,
    /// The objects left to look at. Those past them count as drawing.
    left: usize,
    /// How many objects inside one another are looked at by the art they draw
    /// ([`Self::marked_art_draws`]).
    depth: usize,
    /// That art and its map to the document, by the object's address. `None` for an object that is
    /// looked at as a whole.
    marked: HashMap<*const Node, Option<Rc<(Node, Affine)>>>,
    /// The extents of the objects with Crop Marks inside them, by address ([`Self::marked_extent`]).
    extents: HashMap<*const Node, Option<Rect>>,
    /// Whether the art of the symbols looked at holds Crop Marks, by their names.
    marked_symbols: HashMap<String, bool>,
}

impl<'a> Blanks<'a> {
    fn new(doc: &'a Document) -> Self {
        let left = vectorcraft_effects::MAX_LOOKED_AT;
        Self { doc, measure: Measure::new(doc), left, depth: 0, marked: HashMap::new(), extents: HashMap::new(), marked_symbols: HashMap::new() }
    }

    /// Does no art draw in `r`? [`has_art`] can count art there that draws nothing, such as fully
    /// transparent art. No ink prints for it, so `r` is blank.
    fn is_blank(&mut self, r: Rect) -> bool {
        let doc = self.doc;
        !doc.layers.iter().any(|l| self.draws(l, r))
    }

    /// Does `n` draw in `r`, where its opacity mask can show it?
    fn draws(&mut self, n: &Node, r: Rect) -> bool {
        if !n.visible || n.opacity <= 0.0 || n.is_template() {
            return false;
        }
        let Some(mask) = self.mask_box(n) else { return self.draws_unmasked(n, r) };
        let shown = mask.intersect(r);
        shown.area() > 0.0 && self.draws_unmasked(n, shown)
    }

    /// The box that the opacity mask of `n` hides everything outside of: that of a filled path or
    /// compound path in an enabled mask with Clip on and Invert Mask off. `None` without such a mask,
    /// and where strokes, effects or a projection can put the mask's art or `n` in another place. The mask
    /// also hides the Crop Marks around `n`.
    fn mask_box(&self, n: &Node) -> Option<Rect> {
        let mask = n.extras().mask.as_deref().filter(|m| m.clip && !m.invert && !m.disabled)?;
        let art = &mask.art;
        let plain = matches!(art.kind, NodeKind::Path { guide: false, .. } | NodeKind::Compound { .. })
            && art.appearance.painted_strokes().next().is_none()
            && !has_own_effects(art);
        if !plain || has_own_effects_but(n, &|e| e.id == vectorcraft_effects::CROP_MARKS) || n.projection().is_some() {
            return None;
        }
        art.visual_bounds_with(&self.measure.symbols)
    }

    /// [`Self::draws`] without the opacity mask of `n` itself. The members of layers and groups are
    /// looked at one by one, inside their clipping path. A symbol instance or live object draws
    /// wherever its box is, unless there are Crop Marks inside it ([`Self::marked_art_draws`]).
    fn draws_unmasked(&mut self, n: &Node, r: Rect) -> bool {
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else {
            return self.draws_in_its_box(n, r);
        };
        // Effects can move the members or spread clipped art past them, so art with those draws
        // anywhere in the box of the layer or group.
        let lists = || n.appearance.items.iter().map(|item| item.effects()).chain([&n.appearance.effects]);
        if lists().any(|fx| vectorcraft_effects::has_geometry(fx)) || (n.clips() && has_effects(n)) {
            return self.draws_in_its_box(n, r);
        }
        if self.marks_reach(n, r) {
            return true;
        }
        // Its raster effects paint past the members, so members that far from `r` count.
        let spreads = lists().flatten().any(|e| e.visible);
        let bounds = if spreads { n.visual_bounds_with(&self.measure.roomy) } else { None };
        let spread = lists().map(|fx| vectorcraft_effects::outset(fx, bounds.unwrap_or_default(), n.id.0)).fold(0.0, f64::max);
        let r = r.inflate(spread, spread);
        // The fills and strokes of the layer or group paint the shapes of its members, or of its
        // clipping path, where those draw nothing themselves, and strokes reach past the shapes.
        if n.appearance.paints_members() {
            let shapes = n.clipping_path().map_or(children.as_slice(), std::slice::from_ref);
            // A visible, unpainted member lets art_draws check each container fill or stroke.
            let member = Node::path(n.id, Default::default(), Appearance::default());
            let mut container = Node::group(n.id, vec![Arc::new(member)]);
            if n.appearance.items.iter().enumerate().any(|(at, item)| {
                let mut item = item.clone();
                item.effects_mut().clear();
                container.appearance = Appearance { items: vec![item], ..Appearance::default() }.into();
                if !container.appearance.paints_members() {
                    return false;
                }
                // The brush art of the paint follows the shapes, whose lengths and corners set its room.
                let mut styled = n.clone();
                styled.appearance = container.appearance.clone();
                // test-lint: allow brush-reach `kept_reach` adds the live effects in the brush art
                let own = vectorcraft_brush::reach(&self.measure.roomy, &styled);
                let reach = if own > 0.0 { own + self.measure.kept_reach((n, Some(at)), &styled) } else { own };
                shapes.iter().any(|c| self.member_paint_reaches(c, &container.appearance, reach, r)) && self.art_draws(&container)
            }) {
                return true;
            }
        }
        let clip_at = n.clipping_path_index();
        let r = match n.clipping_path() {
            Some(clip) => {
                // The clipping path draws only the parts it paints as a clip.
                let paint = clip.clip_paint();
                let parts = [&paint.background, &paint.fill, &paint.stroke];
                if self.apart(|blanks| parts.into_iter().flatten().any(|p| blanks.draws(p, r))) {
                    return true;
                }
                let Some(shown) = clip.clip_box(Some(&self.measure.roomy)).map(|b| b.intersect(r)).filter(|b| b.area() > 0.0) else {
                    return false;
                };
                shown
            }
            None => r,
        };
        let members = || children.iter().enumerate().filter(|(i, _)| Some(*i) != clip_at).map(|(_, c)| c);
        // Some effects of the layer or group draw where its members draw nothing, between them too.
        members().any(|c| self.draws(c, r))
            || (self.effects_draw(n) && (bounds.is_some_and(|b| overlaps(b, r)) || members().any(|c| covers(&self.measure, c, r))))
    }

    /// Does `n` draw, its box reaching into `r`? The Crop Marks around it, and those around the type path
    /// of type that no geometry effect changes, count only where their lines are.
    fn draws_in_its_box(&mut self, n: &Node, r: Rect) -> bool {
        use vectorcraft_effects::{has_geometry, has_outer_crop_marks, without_outer_crop_marks};
        let mut unmarked = Cow::Borrowed(n);
        if has_outer_crop_marks(n) {
            if self.marks_reach(n, r) {
                return true;
            }
            unmarked = Cow::Owned(without_outer_crop_marks(n));
        }
        let frame = n.type_path_shape().filter(|frame| !has_geometry(&n.appearance.effects) && has_outer_crop_marks(frame));
        if let Some(frame) = frame {
            if self.marks_reach(&frame, r) {
                return true;
            }
            if let NodeKind::Text(t) = &mut unmarked.to_mut().kind
                && let Some(paint) = t.type_path_paint.as_deref_mut()
            {
                paint.effects.clone_from(&without_outer_crop_marks(&frame).appearance.effects);
            }
        }
        if let Some(draws) = self.marked_art_draws(n, &unmarked, r) {
            return draws;
        }
        self.reaches(n, r) && self.art_draws(&unmarked)
    }

    /// Whether the art of `n` draws in `r` when there are Crop Marks inside it: around the objects in a
    /// live object, layer, group or symbol, and around each copy that a Transform effect makes.
    /// `unmarked` is `n` without the Crop Marks around all of it. Each object of the art is looked at where
    /// it is drawn. The art is made once for all the artboards. `None` without such marks, and where the
    /// art can't be looked at one object at a time.
    fn marked_art_draws(&mut self, n: &Node, unmarked: &Node, r: Rect) -> Option<bool> {
        if self.depth >= MAX_MARKED_ART || self.left == 0 {
            return None;
        }
        let (marked, from_cache) = match self.marked.get(&std::ptr::from_ref(n)) {
            Some(kept) => (kept.clone()?, true),
            None => {
                let made = if self.extents.contains_key(&std::ptr::from_ref(n)) || self.holds_marks(unmarked) {
                    if self.marked_extent_misses(n, unmarked, r) {
                        return Some(false);
                    }
                    self.marked_art(unmarked).map(Rc::new)
                } else {
                    None
                };
                self.marked.insert(n, made.clone());
                (made?, false)
            }
        };
        let (art, placed) = &*marked;
        let to_art = placed.inverse();
        if !to_art.is_finite() {
            return None;
        }
        // The box of `r` in the coordinates of turned or skewed art is larger than `r`.
        let [a, b, c, d, ..] = placed.as_coeffs();
        let upright = (b == 0.0 && c == 0.0) || (a == 0.0 && d == 0.0);
        if !upright && from_cache && self.marked_extent_misses(n, unmarked, r) {
            return Some(false);
        }
        self.depth += 1;
        let draws = self.apart(|blanks| blanks.draws(art, to_art.transform_rect_bbox(r)));
        self.depth -= 1;
        // Raster effects on the whole object can paint between the evaluated members.
        Some(draws || ((self.effects_draw(n) || self.effects_draw(art)) && self.reaches(n, r) && self.art_draws(unmarked)))
    }

    /// Whether the known extent of the art of `n` and its Crop Marks misses `r`. `unmarked` is as in
    /// [`Self::marked_art_draws`]. The extent is measured once for all the artboards.
    fn marked_extent_misses(&mut self, n: &Node, unmarked: &Node, r: Rect) -> bool {
        let extent = match self.extents.get(&std::ptr::from_ref(n)) {
            Some(&extent) => extent,
            None => {
                let mut left = vectorcraft_effects::MAX_LOOKED_AT;
                let extent = self.marked_extent(unmarked, 0, &mut left);
                self.extents.insert(n, extent);
                extent
            }
        };
        extent.is_some_and(|b| !overlaps(b, r))
    }

    /// A conservative box for art and Crop Marks that can be bounded without expanding the artwork.
    /// Preview bounds leave out standalone marks and can strip marks carried by copies.
    fn marked_extent(&self, n: &Node, depth: usize, left: &mut usize) -> Option<Rect> {
        use vectorcraft_doc::marks::{MarkStyle, TrimMarks};
        use vectorcraft_effects::{CROP_MARKS, transform_translation};
        *left = left.checked_sub(1)?;
        if depth >= MAX_MARKED_ART || n.projection().is_some() || n.appearance.items.iter().any(|i| i.effects().iter().any(|e| e.visible)) {
            return None;
        }
        let mut b = match &n.kind {
            NodeKind::Path { .. } if vectorcraft_brush::reach(&self.measure.roomy, n) == 0.0 => n.visual_bounds()?,
            NodeKind::Group { children, .. } | NodeKind::Layer { children, .. } if !n.clips() && !n.appearance.paints_members() => {
                let mut boxes = children.iter().map(|c| self.marked_extent(c, depth + 1, left));
                let first = boxes.next()??;
                boxes.try_fold(first, |b, c| Some(b.union(c?)))?
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let extras = n.extras();
                if has_own_effects_but(n, &|e| e.id == CROP_MARKS)
                    || !extras.symbol_overrides.is_empty()
                    || extras.plate_override_fills.is_some()
                    || extras.plate_override_strokes.is_some()
                    || n.art_stroke_scale() != 1.0
                    || self.doc.symbol_nine_slice(symbol).is_some()
                {
                    return None;
                }
                let art = &self.measure.symbols.symbol(symbol)?.art;
                xf.transform_rect_bbox(self.marked_extent(art, depth + 1, left)?)
            }
            _ => return None,
        };
        for e in n.appearance.effects.iter().filter(|e| e.visible) {
            if e.id == CROP_MARKS {
                // Marks on an instance use its document-space visual box.
                if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
                    b = b.union(n.visual_bounds_with(&self.measure.symbols)?);
                }
                let style = e.params.get("style").and_then(|s| MarkStyle::parse(s.as_str()?)).unwrap_or_default();
                let reach = TrimMarks::of(style).reach();
                b = b.inflate(reach, reach);
            } else {
                let (step, copies) = transform_translation(e)?;
                b = b.union(b + step * copies.max(1) as f64);
            }
        }
        [b.x0, b.y0, b.x1, b.y1].into_iter().all(f64::is_finite).then_some(b)
    }

    /// What `look` gives for objects that the document doesn't hold: what is found by their addresses
    /// isn't kept.
    fn apart<T>(&mut self, look: impl FnOnce(&mut Self) -> T) -> T {
        let measured = self.measure.measured.take();
        let reaches = self.measure.reaches.take();
        let letters = self.measure.letters.take();
        let marked = std::mem::take(&mut self.marked);
        let extents = std::mem::take(&mut self.extents);
        let found = look(self);
        self.measure.measured.replace(measured);
        self.measure.reaches.replace(reaches);
        self.measure.letters.replace(letters);
        self.marked = marked;
        self.extents = extents;
        found
    }

    /// The art that `n` draws, for [`Self::marked_art_draws`], and the map from its coordinates to those
    /// of `n`. The objects made come off [`Self::left`].
    fn marked_art(&mut self, n: &Node) -> Option<(Node, Affine)> {
        use vectorcraft_doc::symbol_overrides::{dynamic_art, instance_art};
        use vectorcraft_effects as effects;
        let doc = Some(self.doc);
        let other_art = effects::exports_three_d(n) || effects::has_vector_bevel(n) || effects::addons::halftone::has_halftone(n);
        if other_art || n.projection().is_some() {
            return None;
        }
        let reshaped = effects::has_geometry(&n.appearance.effects);
        let plain = !has_own_effects_but(n, &|e| e.id == effects::CROP_MARKS);
        let symbol = match &n.kind {
            NodeKind::SymbolInstance { symbol, xf } => Some((self.measure.symbols.symbol(symbol)?, *xf)),
            _ => None,
        };
        if let Some((symbol, xf)) = symbol.filter(|_| plain) {
            // The 9-slice guides of a symbol scale parts of its art differently.
            if self.doc.symbol_nine_slice(&symbol.name).is_some() || !self.spend(symbol.art.count_with_masks()) {
                return None;
            }
            return Some((instance_art(&symbol.art, n), xf));
        }
        let live = matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Envelope { .. } | NodeKind::Repeat(_) | NodeKind::Intertwine { .. });
        if live && plain {
            let art = effects::measuring_effects(|| effects::expanded_live_group_charged(doc, n, &mut self.left));
            return art.map(|(art, _)| (art, Affine::IDENTITY));
        }
        if !reshaped {
            return None;
        }
        let container = matches!(n.kind, NodeKind::Layer { .. } | NodeKind::Group { .. });
        let made = || {
            let art = effects::measuring_effects(|| match symbol {
                Some((symbol, _)) => effects::instance_as_drawn(doc, n, Some(&dynamic_art(&symbol.art, n))),
                None if container => effects::evaluate_container(doc, n),
                None => effects::reshape(doc, n, None),
            });
            let count = art.as_ref().map_or(0, Node::count_with_masks);
            (art, count)
        };
        let mut art = vectorcraft_doc::live::with_inner_placement_work(&mut self.left, made)?.0?;
        // The copies in the art have their marks as lines.
        art.appearance.effects.retain(|e| e.id != effects::CROP_MARKS);
        Some((art, Affine::IDENTITY))
    }

    /// Takes `count` objects off [`Self::left`], when that many are left.
    fn spend(&mut self, count: usize) -> bool {
        let left = self.left.checked_sub(count);
        self.left = left.unwrap_or(self.left);
        left.is_some()
    }

    /// Whether `n`, an object in it or the art of a symbol that they show has visible Crop Marks.
    fn holds_marks(&mut self, n: &Node) -> bool {
        let mut shown = vec![];
        Self::marks_and_symbols(n, |name| shown.push(name.to_owned())) || shown.iter().any(|name| self.symbol_holds_marks(name))
    }

    /// Whether the objects in `n` have visible Crop Marks. Calls `show` for each symbol they show.
    fn marks_and_symbols(n: &Node, mut show: impl FnMut(&str)) -> bool {
        let mut found = false;
        n.walk(&mut |c| {
            found |= vectorcraft_effects::has_crop_marks(c);
            if let NodeKind::SymbolInstance { symbol, .. } = &c.kind {
                show(symbol);
            }
        });
        found
    }

    /// [`Self::holds_marks`] of the art of symbol `name`.
    fn symbol_holds_marks(&mut self, name: &str) -> bool {
        if let Some(&holds) = self.marked_symbols.get(name) {
            return holds;
        }
        // The art of each symbol is walked once, and every symbol reached gets its answer.
        let mut pending = vec![name.to_owned()];
        let mut reached = HashSet::new();
        let mut shown_by: HashMap<String, Vec<String>> = HashMap::new();
        let mut marked = vec![];
        while let Some(name) = pending.pop() {
            if !reached.insert(name.clone()) {
                continue;
            }
            let mut shown = HashSet::new();
            let mut holds = self.measure.symbols.symbol(&name).is_some_and(|symbol| {
                Self::marks_and_symbols(&symbol.art, |child| {
                    shown.insert(child.to_owned());
                })
            });
            if holds {
                marked.push(name);
                continue;
            }
            for child in shown {
                if let Some(&known) = self.marked_symbols.get(&child) {
                    holds |= known;
                } else {
                    shown_by.entry(child.clone()).or_default().push(name.clone());
                    pending.push(child);
                }
            }
            if holds {
                marked.push(name);
            }
        }
        self.marked_symbols.extend(reached.into_iter().map(|name| (name, false)));
        // Crop Marks in a symbol are in each symbol that shows it too.
        while let Some(name) = marked.pop() {
            let holders = shown_by.remove(&name);
            self.marked_symbols.insert(name, true);
            marked.extend(holders.into_iter().flatten());
        }
        self.marked_symbols.get(name) == Some(&true)
    }

    /// Does a line of the Crop Marks around `n` reach into `r`? The marks print also where nothing else
    /// of `n` draws.
    fn marks_reach(&self, n: &Node, r: Rect) -> bool {
        let art = vectorcraft_effects::crop_marks_art(Some(self.doc), n);
        let marks = art.as_ref().and_then(|art| art.children()?.last());
        marks.and_then(|marks| marks.children()).into_iter().flatten().any(|line| line.visual_bounds().is_some_and(|b| overlaps(b, r)))
    }

    /// Does the box of `n`, or what its effects paint past it, reach into `r`?
    fn reaches(&self, n: &Node, r: Rect) -> bool {
        use vectorcraft_effects::preview;
        let shown = preview::Measure { preview: true, glyphs: false };
        let painted = || preview::bounds_in_with(&self.measure.roomy, n, Affine::IDENTITY, shown);
        covers(&self.measure, n, r) || (has_effects(n) && painted().is_some_and(|b| overlaps(b, r)))
    }

    /// Does the container's paint `ap` on `c` reach into `r`, including its brush art?
    fn member_paint_reaches(&self, c: &Node, ap: &Appearance, reach: f64, r: Rect) -> bool {
        if !c.visible || c.is_template() || c.is_guide() || matches!(c.kind, NodeKind::Image(_) | NodeKind::SymbolInstance { .. }) {
            return false;
        }
        match &c.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } if !c.clips() => {
                children.iter().any(|c| self.member_paint_reaches(c, ap, reach, r))
            }
            _ => c
                .painted_by_container(ap, Some(&self.measure.roomy))
                .or_else(|| c.visual_bounds_with(&self.measure.roomy))
                .is_some_and(|b| overlaps(b.inflate(reach, reach), r)),
        }
    }

    fn art_draws(&mut self, n: &Node) -> bool {
        let Self { doc, measure, left, .. } = self;
        vectorcraft_effects::art_draws(doc, n, false, left, &mut |path, st, left| measure.brushes.art_along(doc, path, st, left))
    }

    /// Do raster effects of `n` draw where its art doesn't?
    fn effects_draw(&mut self, n: &Node) -> bool {
        vectorcraft_effects::raster_effects_draw(self.doc, n, false, &mut self.left, &mut |_, _, _| None)
    }
}

/// The bounds of all the art of the measured document that prints, with the brush art it paints, and whether
/// live effects in brush art that can't be measured can paint past them.
fn art_bounds(measure: &Measure) -> Option<(Rect, bool)> {
    let (mut all, mut cut) = (None::<Rect>, false);
    for l in &measure.doc.layers {
        printed(l, measure, &mut |n, b, room| {
            let brush = (room != b).then(|| measure.brush_art(n));
            let b = measure.glyphs(n).map_or(b, |ink| b.union(ink));
            let b = measure.placed_brush_art(n).map_or(b, |art| b.union(art));
            let b = match brush {
                Some(Some(Some(art))) => b.union(art),
                Some(None) => {
                    // The reach of live effects that can't be measured is no size for a page.
                    let effects = Some(measure.effects_reach(n)).filter(|reach| *reach < vectorcraft_doc::MAX_COORD);
                    cut |= effects.is_none();
                    b.union(brush_room(n, b, effects.unwrap_or(0.0), measure))
                }
                _ => b,
            };
            all = Some(all.map_or(b, |a| a.union(b)));
        });
    }
    all.map(|all| (all, cut))
}

/// [`art_bounds`] of `doc`, with the boxes that files are placed by and the art that they paint past those boxes.
fn all_art_bounds(doc: &Document) -> Option<(Rect, bool)> {
    let boxes = art_bounds(&Measure::new(doc));
    // The first bounds tell of live effects that can't be measured, so they add no room to the second.
    let Cow::Owned(shown) = measured_document(doc, 0.0) else { return boxes };
    match (boxes, art_bounds(&Measure::new(&shown))) {
        (Some((a, cut)), Some((b, also))) => Some((a.union(b), cut || also)),
        (boxes, art) => boxes.or(art),
    }
}

/// The regions that print: `(artboard, rect)`.
pub(crate) fn regions(doc: &Document, set: &PrintSettings) -> Result<Vec<(Option<usize>, Rect)>, PdfError> {
    regions_warning(doc, set, &mut vec![])
}

/// [`regions`], which adds [`BRUSH_EFFECTS_CUT`] to `warnings` when it applies.
fn regions_warning(doc: &Document, set: &PrintSettings, warnings: &mut Vec<String>) -> Result<Vec<(Option<usize>, Rect)>, PdfError> {
    let count = doc.artboards.len();
    let picked: Vec<usize> = match set.artboards {
        PrintArtboards::Ignore => {
            let (r, cut) = all_art_bounds(doc).ok_or_else(|| PdfError::BadSetting("nothing to print: the document has no art that prints".into()))?;
            if cut {
                warnings.push(BRUSH_EFFECTS_CUT.into());
            }
            return Ok(vec![(None, r)]);
        }
        _ if count == 0 => return Err(PdfError::NoArtboards),
        PrintArtboards::All => (0..count).collect(),
        PrintArtboards::Range => parse_range(&set.range, count).map_err(PdfError::BadSetting)?,
    };
    let mut out: Vec<(Option<usize>, Rect)> = picked.into_iter().filter_map(|i| Some((Some(i), doc.artboards.get(i)?.rect))).collect();
    if set.skip_blank {
        let shown = measured_document(doc, vectorcraft_doc::MAX_COORD);
        let mut blanks = Blanks::new(&shown);
        out.retain(|(_, r)| !blanks.is_blank(*r));
        if out.is_empty() {
            return Err(PdfError::BadSetting("nothing to print: every artboard picked is blank".into()));
        }
    }
    Ok(out)
}

/// `[top, bottom, left, right]` sides scaled by `(sx, sy)`.
fn scaled(sides: [f64; 4], (sx, sy): (f64, f64)) -> [f64; 4] {
    [sides[0] * sy, sides[1] * sy, sides[2] * sx, sides[3] * sx]
}

/// The tiles along one axis of a printed area `extent` long, `tile` long each and `step` apart:
/// the first (tile `k` starts at `start + k × step`) and how many. Tiles showing no more of the area
/// than the `overlap` are left out. Without a `start`, the first tile starts at the area's edge.
fn span(start: Option<f64>, extent: f64, tile: f64, step: f64, overlap: f64) -> (f64, f64) {
    // Tiles that end (or start) exactly on an edge show none of the area beyond it.
    const EPS: f64 = 1e-6;
    match start {
        None => (0.0, ((extent - overlap) / step).ceil().max(1.0)),
        Some(g) => {
            let first = ((overlap - tile - g) / step + EPS).floor() + 1.0;
            let last = ((extent - overlap - g) / step - EPS).ceil() - 1.0;
            (first, (last - first + 1.0).max(1.0))
        }
    }
}

/// How many printed areas `extent` long fit in `room`, `gutter` apart (whole copies only).
fn fitting(room: f64, extent: f64, gutter: f64) -> f64 {
    // Copies that fill the room exactly fit.
    const EPS: f64 = 1e-6;
    ((room + gutter) / (extent + gutter) + EPS).floor().max(0.0)
}

/// The page turns of a `w` × `h` paper (flipped, emulsion down, transverse) as one transform from
/// the paper onto the page, and the page's size.
fn turns(set: &PrintSettings, (w, h): (f64, f64), flipped: bool) -> (Affine, (f64, f64)) {
    let mut v = Affine::IDENTITY;
    if flipped {
        v = Affine::new([-1.0, 0.0, 0.0, -1.0, w, h]) * v;
    }
    if set.output.emulsion == Emulsion::Down {
        v = Affine::new([-1.0, 0.0, 0.0, 1.0, w, 0.0]) * v;
    }
    if set.transverse {
        // A quarter turn clockwise: the page is the paper on its side.
        return (Affine::new([0.0, 1.0, -1.0, 0.0, h, 0.0]) * v, (h, w));
    }
    (v, (w, h))
}

/// The bleed at scale `s` and how far it and the marks reach around the artboard,
/// `[top, bottom, left, right]` each.
fn reach_around(marks: &PrinterMarks, bleed: [f64; 4], s: (f64, f64)) -> ([f64; 4], [f64; 4]) {
    let b = scaled(bleed, s);
    let reach = marks.reach(b);
    (b, std::array::from_fn::<f64, 4, _>(|i| b[i].max(reach[i])))
}

/// The horizontal and vertical scale `set` prints the artboard `r` at on `imageable` (1 = 100%);
/// `None` when Fit to Page finds no scale at which it fits with its bleed and marks.
fn print_scale(set: &PrintSettings, marks: &PrinterMarks, bleed: [f64; 4], imageable: Rect, r: Rect) -> Option<(f64, f64)> {
    match set.scaling {
        PrintScaling::None => Some((1.0, 1.0)),
        PrintScaling::Fit => {
            // Bleed scales with the art. Fitting their combined size gives an upper bound;
            // the marks can only make the printed area larger.
            let width = imageable.width();
            let height = imageable.height();
            let mut high = (width / (r.width() + bleed[2] + bleed[3])).min(height / (r.height() + bleed[0] + bleed[1]));
            if !(high.is_finite() && high > 0.0) {
                return None;
            }
            if !marks.any() {
                return Some((high, high));
            }
            let fits = |s: f64| {
                let (_, reach) = reach_around(marks, bleed, (s, s));
                r.width() * s + reach[2] + reach[3] <= width && r.height() * s + reach[0] + reach[1] <= height
            };
            if fits(high) {
                return Some((high, high));
            }
            // At positive scales the marks' reach cannot shrink as the bleed grows. Keep the
            // best feasible scale so a fit never crops the art or leaves room it could use.
            let mut low = 0.0_f64;
            for _ in 0..64 {
                let candidate = low.midpoint(high);
                if candidate <= low || candidate >= high {
                    break;
                }
                if fits(candidate) {
                    low = candidate;
                } else {
                    high = candidate;
                }
            }
            (low > 0.0).then_some((low, low))
        }
        _ => Some((set.scale.width / 100.0, set.scale.height / 100.0)),
    }
}

/// The scale `set` prints the region `r` of `doc` at (1 = 100%), as [`layout`] works it out,
/// without laying out its pages: the horizontal and vertical scales. `None` for a
/// region with no area, a margin that leaves no imageable area, or art that doesn't fit.
pub(crate) fn region_scale(doc: &Document, set: &PrintSettings, r: Rect) -> Option<(f64, f64)> {
    if !(r.width() > 0.0 && r.height() > 0.0) {
        return None;
    }
    let (pw, ph) = set.paper();
    let landscape = match set.auto_rotate {
        true => (r.width() > r.height()) != (pw > ph),
        false => set.orientation.landscape(),
    };
    let paper = if landscape { (ph, pw) } else { (pw, ph) };
    // The imageable area as `layout` finds it: the device's edges on the page as it prints, turned
    // back onto the paper.
    let (turn, page_size) = turns(set, paper, !set.auto_rotate && set.orientation.flipped());
    let e = set.insets(landscape != set.transverse);
    let page_imageable = Rect::new(e[0], e[1], page_size.0 - e[2], page_size.1 - e[3]);
    if page_imageable.width() < 1.0 || page_imageable.height() < 1.0 {
        return None;
    }
    let imageable = turn.inverse().transform_rect_bbox(page_imageable);
    let marks = crate::printer_marks(&set.marks);
    print_scale(set, &marks, crate::page_bleed(&set.bleed, doc), imageable, r)
}

fn too_many_pages() -> PdfError {
    PdfError::BadSetting(format!("the job would print more than {} pages", super::MAX_PAGES))
}

/// The pages of `doc` (whose layers are those that print) as `set` lays them out, the tiles of
/// each artboard when tiling. `warnings` gets what doesn't print (art outside the imageable area,
/// an artboard with no area) or may not ([`BRUSH_EFFECTS_CUT`]), and `setting_notes` the copies per sheet that don't fit.
pub(crate) fn layout(
    doc: &Document,
    set: &PrintSettings,
    warnings: &mut Vec<String>,
    setting_notes: &mut Vec<String>,
) -> Result<(Vec<Layout>, Vec<TileGrid>), PdfError> {
    let marks = crate::printer_marks(&set.marks);
    let bleed = crate::page_bleed(&set.bleed, doc);
    let (pw, ph) = set.paper();
    let origin = set.tile_origin.placed.then_some((set.tile_origin.x, set.tile_origin.y));
    let (mut pages, mut grids) = (vec![], vec![]);
    for (artboard, r) in regions_warning(doc, set, warnings)? {
        // The job is refused past MAX_PAGES (copies and inks only add to it): stop making pages here.
        if pages.len() > super::MAX_PAGES {
            return Err(too_many_pages());
        }
        let what = artboard.map_or_else(|| "The art".to_string(), |i| format!("Artboard {}", i + 1));
        if !(r.width() > 0.0 && r.height() > 0.0) {
            warnings.push(format!("{what} has no area and was left out"));
            continue;
        }
        let orientation = match set.auto_rotate {
            true if (r.width() > r.height()) != (pw > ph) => Orientation::Landscape,
            true => Orientation::Portrait,
            false => set.orientation,
        };
        let paper = if orientation.landscape() { (ph, pw) } else { (pw, ph) };
        let flipped = !set.auto_rotate && orientation.flipped();
        let (turn, page_size) = turns(set, paper, flipped);
        let page = Rect::new(0.0, 0.0, page_size.0, page_size.1);
        // The device's unprintable edges are on the page as it prints; the art is laid out on the
        // paper before its turns, so the imageable area is turned back onto it.
        let page_edges = set.insets(orientation.landscape() != set.transverse);
        let page_imageable = Rect::new(page_edges[0], page_edges[1], page_size.0 - page_edges[2], page_size.1 - page_edges[3]);
        let imageable = turn.inverse().transform_rect_bbox(page_imageable);
        // The edges on the paper before its turns, `[left, top, right, bottom]`.
        let edges = [imageable.x0, imageable.y0, paper.0 - imageable.x1, paper.1 - imageable.y1];
        if page_imageable.width() < 1.0 || page_imageable.height() < 1.0 {
            let m = set.margin;
            return Err(PdfError::BadSetting(match set.imageable {
                None => format!("margin: a {m} pt margin leaves no imageable area on the paper"),
                Some(_) => "the PPD's imageable area leaves no room on the paper".to_string(),
            }));
        }
        let Some(scale) = print_scale(set, &marks, bleed, imageable, r) else {
            return Err(PdfError::BadSetting(format!("{what} doesn't fit the paper with its bleed and marks")));
        };
        let (bleed_s, most) = reach_around(&marks, bleed, scale);
        let size = (r.width() * scale.0, r.height() * scale.1);
        let extent = (most[2] + size.0 + most[3], most[0] + size.1 + most[1]);
        let bleed_box = outset(r, bleed);
        let place_at = |trim: Rect| {
            Affine::translate(trim.origin().to_vec2()) * Affine::scale_non_uniform(scale.0, scale.1) * Affine::translate(-r.origin().to_vec2())
        };
        // The page's boxes: the trim box within the bleed box within the page; `None` when none of
        // the trim box is on the page.
        let visible = |view: Affine, trim: Rect| {
            let b = view.transform_rect_bbox(outset(trim, bleed_s)).intersect(page);
            let t = view.transform_rect_bbox(trim).intersect(b);
            (t.area() > 0.0).then_some((t, b))
        };
        let boxes = |view: Affine, trim: Rect| visible(view, trim).unwrap_or((page, page));
        let base = |view, window, place, area, trim, (page_trim, page_bleed), tile, copies| Layout {
            artboard,
            tile,
            size: page_size,
            imageable: page_imageable,
            orientation,
            scale,
            view,
            window,
            place,
            area,
            trim,
            bleed: bleed_s,
            page_trim,
            page_bleed,
            copies,
        };
        if !set.scaling.tiles() {
            // With copies per sheet, the grid holds as many printed areas as fit the imageable
            // area, `gutter` apart, and is placed as one; when not even one fits, the artboard
            // prints alone.
            let gutter = set.gutter;
            let fit = set.copies_per_sheet.then(|| (fitting(imageable.width(), extent.0, gutter), fitting(imageable.height(), extent.1, gutter)));
            let grid = match fit {
                Some((cols, rows)) if cols < 1.0 || rows < 1.0 => {
                    setting_notes.push(format!("{what} with its bleed and marks doesn't fit the imageable area: it prints one copy per sheet"));
                    None
                }
                Some((cols, rows)) if cols * rows > MAX_COPIES_PER_SHEET as f64 => {
                    return Err(PdfError::BadSetting(format!("{what} would print more than {MAX_COPIES_PER_SHEET} copies on a sheet: scale it up")));
                }
                fit => fit.map(|(cols, rows)| (cols as usize, rows as usize)),
            };
            let step = (extent.0 + gutter, extent.1 + gutter);
            let all = grid.map_or(extent, |(cols, rows)| (cols as f64 * step.0 - gutter, rows as f64 * step.1 - gutter));
            // The printed area's (or the grid's) top-left corner: where the tile origin puts it,
            // else the placement.
            let (x, y) = match origin {
                Some((ox, oy)) => (imageable.x0 - ox * scale.0 - most[2], imageable.y0 - oy * scale.1 - most[0]),
                None => {
                    let (fx, fy) = set.placement.origin.factors();
                    (
                        imageable.x0 + (imageable.width() - all.0) * fx + set.placement.x,
                        imageable.y0 + (imageable.height() - all.1) * fy + set.placement.y,
                    )
                }
            };
            let trim = Rect::new(x + most[2], y + most[0], x + most[2] + size.0, y + most[0] + size.1);
            if !imageable.inflate(0.01, 0.01).contains_rect(Rect::new(x, y, x + all.0, y + all.1)) {
                warnings.push(format!("{what} with its bleed and marks is larger than the imageable area: part of it doesn't print"));
            }
            let copies: Vec<Vec2> = grid.map_or_else(Vec::new, |(cols, rows)| {
                (0..rows).flat_map(|j| (0..cols).map(move |i| Vec2::new(i as f64 * step.0, j as f64 * step.1))).collect()
            });
            // The boxes hold the copies on the page; copies off it are left out.
            let page_boxes = copies
                .iter()
                .filter_map(|m| visible(turn, trim + *m))
                .reduce(|a, b| (a.0.union(b.0), a.1.union(b.1)))
                .unwrap_or_else(|| boxes(turn, trim));
            pages.push(base(turn, None, place_at(trim), bleed_box, trim, page_boxes, None, copies));
            continue;
        }
        // Tiles across then down over the printed area, overlapping by `overlap`.
        let tile = if set.scaling == PrintScaling::TileFull { paper } else { (imageable.width(), imageable.height()) };
        let o = set.overlap;
        if o * 2.0 >= tile.0.min(tile.1) {
            return Err(PdfError::BadSetting(format!("overlap: {o} pt is half a tile or more")));
        }
        let step = (tile.0 - o, tile.1 - o);
        // The tile origin's page starts the grid: its imageable area's corner is the origin's point
        // (a full page's imageable area is inside the margin).
        let inside = if set.scaling == PrintScaling::TileFull { (edges[0], edges[1]) } else { (0.0, 0.0) };
        let start = origin.map(|(ox, oy)| (most[2] + ox * scale.0 - inside.0, most[0] + oy * scale.1 - inside.1));
        let (first_x, cols) = span(start.map(|s| s.0), extent.0, tile.0, step.0, o);
        let (first_y, rows) = span(start.map(|s| s.1), extent.1, tile.1, step.1, o);
        let grid = (start.map_or(0.0, |s| s.0) + first_x * step.0, start.map_or(0.0, |s| s.1) + first_y * step.1);
        if cols * rows > MAX_TILES as f64 {
            return Err(PdfError::BadSetting(format!("{what} would print on more than {MAX_TILES} tiles: scale it down")));
        }
        let (cols, rows) = (cols as usize, rows as usize);
        let count = cols * rows;
        let pick = if set.tile_range.trim().is_empty() {
            (0..count).collect()
        } else {
            parse_range(&set.tile_range, count).map_err(|e| PdfError::BadSetting(format!("tileRange of {what}: {e}")))?
        };
        let trim = Rect::new(most[2], most[0], most[2] + size.0, most[0] + size.1);
        let place = place_at(trim);
        let from_doc = place.inverse();
        let at = if set.scaling == PrintScaling::TileFull { (0.0, 0.0) } else { (imageable.x0, imageable.y0) };
        let window = |t: usize| {
            let (c, rw) = ((t % cols) as f64, (t / cols) as f64);
            let (x, y) = (grid.0 + c * step.0, grid.1 + rw * step.1);
            Rect::new(x, y, x + tile.0, y + tile.1)
        };
        if pages.len() + pick.len() > super::MAX_PAGES {
            return Err(too_many_pages());
        }
        for &t in &pick {
            let w = window(t);
            let view = turn * Affine::translate((at.0 - w.x0, at.1 - w.y0));
            let area = from_doc.transform_rect_bbox(w).intersect(bleed_box);
            pages.push(base(view, Some(w), place, area, trim, boxes(view, trim), Some((t, count)), vec![]));
        }
        let tiles = (0..count).map(|t| from_doc.transform_rect_bbox(window(t))).map(|b| [b.x0, b.y0, b.x1, b.y1]).collect();
        grids.push(TileGrid { artboard, columns: cols, rows, printed: pick.iter().map(|t| t + 1).collect(), tiles, edges });
    }
    if pages.is_empty() {
        return Err(PdfError::BadSetting("nothing to print".into()));
    }
    Ok((pages, grids))
}

#[cfg(test)]
mod tests {
    use vectorcraft_doc::{NodeId, Symbol};

    use super::*;

    /// A symbol holds Crop Marks when its art or a symbol it shows has them, also where symbols show one
    /// another in a circle. One look answers for every symbol that it reaches.
    #[test]
    fn symbols_that_show_one_another_are_looked_through_once_for_crop_marks() {
        let mut doc = Document::new(100.0, 100.0);
        // "First" and "Second" show each other, and so do "Third" and "Fourth".
        let shown: [(&str, &[&str]); _] = [
            ("First", &["Third", "Second"]),
            ("Second", &["First", "Marked"]),
            ("Third", &["Fourth"]),
            ("Fourth", &["Third", "Missing"]),
            ("Marked", &[]),
        ];
        for (name, shows) in shown {
            let instance =
                |symbol: &&str| Arc::new(Node::new(NodeId(1), NodeKind::SymbolInstance { symbol: (*symbol).into(), xf: Affine::IDENTITY }));
            let mut art = Node::group(NodeId(2), shows.iter().map(instance).collect());
            if name == "Marked" {
                let marks = Effect { id: vectorcraft_effects::CROP_MARKS.into(), params: serde_json::json!({}), visible: true };
                art.appearance = Appearance { effects: vec![marks], ..Appearance::default() }.into();
            }
            doc.symbols.push(Symbol { name: name.into(), art: Arc::new(art), dynamic: false });
        }
        let mut blanks = Blanks::new(&doc);
        assert!(blanks.symbol_holds_marks("First"));
        let mut found: Vec<(&str, bool)> = blanks.marked_symbols.iter().map(|(name, &holds)| (name.as_str(), holds)).collect();
        found.sort_unstable();
        let want = [("First", true), ("Fourth", false), ("Marked", true), ("Missing", false), ("Second", true), ("Third", false)];
        assert_eq!(found, want);
    }

    /// A document with a 1 pt line from (100, 100) to (100, 200), in a group, drawn with 10 pt stamps that a live
    /// Transform moves 500 pt to the right.
    fn moved_stamps() -> Document {
        use vectorcraft_brush::{Brush, BrushKind, Scatter};
        use vectorcraft_color::{Color, Paint};

        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let mut art = Node::path(NodeId(0), craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), look);
        art.appearance.effects = vec![Effect { id: "distort.transform".into(), params: serde_json::json!({"moveH": 500}), visible: true }];
        let mut doc = Document::new(400.0, 400.0);
        vectorcraft_brush::store(&mut doc, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let along = craft_geom::shapes::line((100.0, 100.0).into(), (100.0, 200.0).into());
        let mut line = Node::path(doc.alloc_id(), along, Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0));
        line.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
        let group = Node::group(doc.alloc_id(), vec![Arc::new(line)]);
        doc.insert(doc.default_layer(), 0, group).unwrap();
        doc
    }

    /// The reach of live effects in brush art is measured once for each object and for each of its fills and strokes
    /// alone. What is measured for objects that the document doesn't hold isn't kept.
    #[test]
    fn the_reach_of_effects_in_brush_art_is_measured_once() {
        let doc = moved_stamps();
        let group = &*doc.layers[0].children().unwrap()[0];
        let line = &*group.children().unwrap()[0];
        let mut blanks = Blanks::new(&doc);
        assert!(!blanks.is_blank(Rect::new(590.0, 100.0, 610.0, 200.0)), "the stamps are there");
        let reach = blanks.measure.effects_reach(line);
        assert!((400.0..600.0).contains(&reach), "{reach}");
        let kept = blanks.measure.reaches.borrow().len();
        assert!(blanks.is_blank(Rect::new(2000.0, 100.0, 2010.0, 200.0)));
        assert_eq!(blanks.measure.reaches.borrow().len(), kept, "the second artboard measures nothing");
        // A kept value is given again, for its own key.
        blanks.measure.reaches.borrow_mut().insert((line, None), 7.0);
        assert_eq!(blanks.measure.effects_reach(line), 7.0);
        assert_eq!(blanks.measure.kept_reach((line, Some(0)), line), reach);
        assert_eq!(blanks.apart(|blanks| blanks.measure.effects_reach(line)), reach);
        assert_eq!(blanks.measure.effects_reach(line), 7.0);
    }

    /// With Ignore Artboards the page holds brush art moved by its live effects, also when the measuring limit of the
    /// job is used up. A warning tells of art that can't be measured, such as that of a 3D object.
    #[test]
    fn ignoring_artboards_keeps_or_reports_the_effects_in_brush_art() {
        let doc = moved_stamps();
        let measure = Measure::new(&doc);
        for limit in [MAX_BRUSH_ART, 0] {
            measure.measured.borrow_mut().clear();
            measure.left.set(limit);
            let (bounds, cut) = art_bounds(&measure).unwrap();
            assert!(bounds.x1 >= 600.0 && bounds.x1 < 2000.0, "with a limit of {limit}: {bounds:?}");
            assert!(!cut, "with a limit of {limit}");
        }
        let set = PrintSettings { artboards: PrintArtboards::Ignore, ..Default::default() };
        let warned = |doc: &Document| {
            let mut warnings = vec![];
            regions_warning(doc, &set, &mut warnings).unwrap();
            warnings
        };
        assert_eq!(warned(&doc), Vec::<String>::new());
        let mut solid = doc.clone();
        let line = solid.layers[0].children().unwrap()[0].children().unwrap()[0].id;
        let extrude = Effect { id: vectorcraft_effects::EXTRUDE.into(), params: serde_json::json!({}), visible: true };
        solid.node_mut(line).unwrap().appearance.effects = vec![extrude];
        assert_eq!(warned(&solid), [BRUSH_EFFECTS_CUT]);
    }

    /// The brush art of a placed file that holds too much art to make counts with its live effects. Where those can't be
    /// measured, Skip Blank Artboards prints every artboard, and the page of Ignore Artboards warns of them and does
    /// not grow by them. A brush that no stroke of the file uses does neither.
    #[test]
    fn live_effects_in_the_brush_art_of_a_large_file_count() {
        use vectorcraft_color::{Color, Paint};

        let file = moved_stamps();
        let line = file.layers[0].children().unwrap()[0].children().unwrap()[0].clone();
        let black = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let star = craft_geom::shapes::star(craft_geom::Point::new(25.0, 25.0), 20.0, 10.0, 1000, 0.0);
        let star = Arc::new(Node::path(NodeId(901), star, black));
        let stars = Arc::new(Node::group(NodeId(900), vec![star; 60]));
        assert!(vectorcraft_doc::pattern::art_size(&stars) > vectorcraft_effects::MAX_LOOKED_AT);
        let extrude = Effect { id: vectorcraft_effects::EXTRUDE.into(), params: serde_json::json!({}), visible: true };
        // The line in the file is right of the first box that the file is placed by, and in the second one.
        let (beside, around) = (Rect::new(0.0, 0.0, 50.0, 50.0), Rect::new(0.0, 0.0, 200.0, 250.0));
        for (what, brushed, solid, frame) in [
            ("stamps", true, false, beside),
            ("stamps in 3D", true, true, beside),
            ("stamps in 3D of a line in the box", true, true, around),
            ("a plain line in 3D", false, true, beside),
            ("a plain line in 3D in the box", false, true, around),
        ] {
            let mut line = (*line).clone();
            line.appearance.effects.extend(solid.then(|| extrude.clone()));
            if !brushed {
                line.appearance.stroke_mut().unwrap().brush = None;
            }
            let art = Node::group(NodeId(902), vec![stars.clone(), Arc::new(line)]);
            let mut doc = Document::new(100.0, 100.0);
            let key = format!("print-live-brush-{what}");
            let placed = crate::tests::placed_file_of(&mut doc, &key, (file.clone(), art), frame, Affine::IDENTITY);
            doc.insert(doc.default_layer(), 0, placed).unwrap();
            vectorcraft_brush::scope_placed_brushes(&mut doc);
            let doc = doc.with_placed_art();

            let shown = measured_document(&doc, vectorcraft_doc::MAX_COORD);
            let mut blanks = Blanks::new(&shown);
            let anywhere = brushed && solid;
            assert_eq!(!blanks.is_blank(Rect::new(590.0, 100.0, 610.0, 200.0)), brushed, "{what}, where the brush moves them");
            assert_eq!(!blanks.is_blank(Rect::new(3000.0, 100.0, 3100.0, 200.0)), anywhere, "{what}, far from there");
            let (page, cut) = all_art_bounds(&doc).unwrap();
            assert_eq!((page.x1 >= 600.0, cut), (!solid, anywhere), "{what}, {page:?}");
            assert!(page.x1 < 2000.0, "{what}, {page:?}");
        }
    }

    /// The steps of a blend draw the brushes of its hidden keys. Where the live effects in that brush art can't be
    /// measured, as those of 3D objects or of more steps than are measured, Skip Blank Artboards prints every artboard.
    #[test]
    fn live_effects_in_the_brush_art_of_hidden_blend_keys_count() {
        use vectorcraft_doc::{BlendSpacing, BlendSpec};

        let extrude = Effect { id: vectorcraft_effects::EXTRUDE.into(), params: serde_json::json!({}), visible: true };
        let many = vectorcraft_effects::MAX_LOOKED_AT / 1000 + 1;
        for (what, members, steps, solid) in [("3D lines", 1, 2, true), ("more lines than are measured", many, 1000, false)] {
            for brushed in [true, false] {
                let mut doc = moved_stamps();
                let group = doc.layers[0].children().unwrap()[0].id;
                let mut line = (*doc.layers[0].children().unwrap()[0].children().unwrap()[0]).clone();
                line.appearance.effects.extend(solid.then(|| extrude.clone()));
                if !brushed {
                    line.appearance.stroke_mut().unwrap().brush = None;
                }
                let line = Arc::new(line);
                let mut key = Node::group(NodeId(910), vec![line; members]);
                key.visible = false;
                let key = Arc::new(key);
                let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(steps), ..Default::default() });
                doc.node_mut(group).unwrap().kind = NodeKind::Blend { children: vec![key.clone(), key], spec };

                let mut blanks = Blanks::new(&doc);
                assert_eq!(blanks.is_blank(Rect::new(3000.0, 100.0, 3100.0, 200.0)), !brushed, "{what}, brushed: {brushed}");
            }
        }
    }

    /// The letters in an object are measured once for all the artboards, and those in an object that the document doesn't
    /// hold each time. Past the measuring limit of the job they count in the room round the object.
    #[test]
    fn letters_are_measured_once_within_the_limit_of_the_job() {
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};

        let frame = Rect::new(20.0, 20.0, 60.0, 60.0);
        let mut text = TextObject::point(craft_geom::Point::ZERO, "j", CharStyle::default());
        text.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(frame) };
        text.cached_bounds = Some(Rect::new(10.0, 30.0, 50.0, 50.0));
        let mut doc = Document::new(100.0, 100.0);
        let art = Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(text))));
        doc.symbols.push(Symbol { name: "Letters".into(), art, dynamic: false });
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Letters".into(), xf: Affine::IDENTITY });
        doc.insert(doc.default_layer(), 0, instance).unwrap();
        let instance = &*doc.layers[0].children().unwrap()[0];

        let mut blanks = Blanks::new(&doc);
        let exact = Some(Rect::new(10.0, 30.0, 50.0, 50.0));
        assert_eq!(blanks.measure.glyphs(instance), exact);
        let left = blanks.measure.letters_left.replace(0);
        assert!(left < MAX_BRUSH_ART, "the art made for the letters comes off the limit");
        assert_eq!(blanks.measure.glyphs(instance), exact, "kept");
        let room = blanks.apart(|blanks| blanks.measure.glyphs(instance));
        assert_eq!(room, Some(frame.inflate(10.0, 10.0)), "measured again, with no room left to make the art");
        assert_eq!(blanks.measure.glyphs(instance), exact, "kept");
    }

    /// The stroke of a clip group draws along its clipping path, below or above the art, and not along the art.
    #[test]
    fn the_stroke_of_a_clip_group_draws_along_its_clipping_path() {
        use vectorcraft_color::{Color, Paint};

        let doc = Document::new(400.0, 400.0);
        let square =
            |id, at: f64| Node::path(NodeId(id), craft_geom::shapes::rectangle(Rect::new(at, at, at + 50.0, at + 50.0)), Appearance::default());
        let (mut clip, art) = (square(1, 0.0), square(2, 200.0));
        clip.set_clipping_path(true);
        for members in [[&clip, &art], [&art, &clip]] {
            let children = members.map(|n| Arc::new(n.clone())).to_vec();
            let mut group = Node::new(NodeId(3), NodeKind::Group { children, clip: true });
            group.appearance = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 2.0).into();
            let mut blanks = Blanks::new(&doc);
            let drawn = [0.0, 200.0].map(|at| blanks.draws(&group, Rect::new(at, at, at + 10.0, at + 10.0)));
            assert_eq!(drawn, [true, false], "the clipping path at {:?}", group.clipping_path_index());
        }
    }
}
