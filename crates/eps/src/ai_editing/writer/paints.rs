//! Gradients and patterns: their definitions in the setup, gradient instances on paths and the
//! pattern operators (see [`crate::ai_editing`] for the form).

use std::cell::{OnceCell, RefCell};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::Write;
use std::sync::Arc;

use craft_geom::{Affine, BezPath, Rect, Shape, Vec2};
use vectorcraft_brush::PieceRoom;
use vectorcraft_color::gradient::GradientGeom;
use vectorcraft_color::swatch::REGISTRATION;
use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
use vectorcraft_doc::pattern::MAX_TILE_DEPTH;
use vectorcraft_doc::{AppearanceItem, Document, FillLayer, Node, NodeKind, PatternDef, StrokeLayer, SymbolBoxes, TileType};

use super::folds::{Fold, NestedForm, TileForm};
use super::texts::TextMark;
use super::{Charges, MAX_NEST, SAVE_LIMITS, Writer, Xy};
use crate::ai_ops::{self, average, tile_flip, unit, written_inverts, written_placement};
use crate::gradient_key::gradient_key;
use crate::gradient_midpoints::{rounds_midpoints, written_midpoints, written_run_colors, written_runs};
use crate::ps;

pub(in crate::ai_editing) const GRADIENTS: &str = "freeform gradients on a large canvas, in art cut to a clipping object and on brushed strokes, those that overprint, those with a see-through point in version 14 files and those past 262,144 mesh patches, gradients along or across brushed strokes or strokes whose pieces are too many or show too many stops, and both kinds on clipping paths with an opacity mask and in pattern tiles, live envelopes and blends are written as their average color in the editing data for other apps";
pub(in crate::ai_editing) const GRADIENT_SHAPES: &str = "gradients without stops or with more than 256, gradients whose ramp has no length and radial gradients flattened to a line are written as their average color in the editing data for other apps";
pub(in crate::ai_editing) const SWATCH_PLACEMENT: &str = "the placement of pattern swatches that flatten their pattern to a line or a point, or whose numbers are too large or too small, is left out of the editing data for other apps";
pub(in crate::ai_editing) const GRADIENT_DITHER: &str = "gradients that dither are written without dither's noise in the editing data for other apps";
pub(in crate::ai_editing) const GRADIENT_PERCEPTUAL: &str = "Perceptual gradients are written in process colors, with the colors between their stops as stops of their own (at most 256), in the editing data for other apps";
pub(in crate::ai_editing) const GRADIENT_HUE: &str = "gradients mixed around the hue wheel are written in process colors, with the colors between their stops as stops of their own (at most 256), in the editing data for other apps";
pub(in crate::ai_editing) const GRADIENT_MIDPOINTS: &str = "Straight midpoints between a spot color and another ink, and those that would take a gradient past 256 stops, are written as midpoints, which the editing data for other apps mixes along a smooth curve";
pub(in crate::ai_editing) const CONIC: &str =
    "conic gradients are written as linear gradients along their vector, with the same stops, in the editing data for other apps";
pub(in crate::ai_editing) const MASK_SWATCH: &str = "gradients between a gray and a CMYK color with a moved midpoint are written without their link to a swatch in opacity masks, where they mix in screen colors, in the editing data for other apps";
pub(in crate::ai_editing) const STOP_LINKS: &str =
    "gradient stops linked to global process colors are written as their colors in the editing data for other apps";
pub(in crate::ai_editing) const STOP_MIXES: &str = "gradient stops that mix a spot ink with process inks are written in process colors as they look, without their spot ink, in the editing data for other apps";
pub(in crate::ai_editing) const MIXES_PAST_LIMIT: &str = "gradients omit the stops that show spot inks printed over each other when adding all of them would exceed the 256-stop limit, in the editing data for other apps";
/// The length of a linear gradient's caps (`Bc`): the canvas's side.
const CAP: f64 = super::super::CANVAS_SIZE as f64;

/// A gradient definition: its name, its gradient, whether it is a gradient swatch's (named after
/// the swatch) and whether the art uses it (else only the palette does).
pub(super) struct GradientDef {
    name: String,
    gradient: Gradient,
    swatch: bool,
    used: bool,
}

/// The longest name, in bytes, that a pattern definition is written under; a longer one is cut
/// ([`written_name`]).
pub(in crate::ai_editing) const MAX_NAME: usize = 31;

/// A pattern definition written: the document's name for it, the name it is written under
/// ([`written_name`]), its text (`%AI3_BeginPattern` to `%AI3_EndPattern`), its box as its header
/// holds it ([`written_tile`]), whether the art uses it, and whether it has the art of all its
/// symbols ([`super::SYMBOL_LIMIT`]).
pub(super) struct PatternOut {
    name: String,
    written: String,
    text: String,
    tile: Rect,
    used: bool,
    whole: bool,
}

/// `name` cut to at most `max` bytes, at a character boundary.
fn cut_name(name: &str, max: usize) -> &str {
    let mut end = max.min(name.len());
    while !name.is_char_boundary(end) {
        end -= 1;
    }
    &name[..end]
}

/// The name a pattern definition named `name` is written under: `name` itself when it
/// is no longer than [`MAX_NAME`] bytes, else its first bytes cut at a character boundary,
/// numbered ` 2`, ` 3`, … within the limit while `taken` returns true for it.
pub(in crate::ai_editing) fn written_name(name: &str, mut taken: impl FnMut(&str) -> bool) -> String {
    if name.len() <= MAX_NAME {
        return name.to_string();
    }
    let first = cut_name(name, MAX_NAME);
    if !taken(first) {
        return first.to_string();
    }
    let mut n: u64 = 2;
    loop {
        let suffix = format!(" {n}");
        let candidate = format!("{}{suffix}", cut_name(name, MAX_NAME.saturating_sub(suffix.len())));
        if !taken(&candidate) {
            return candidate;
        }
        n = n.saturating_add(1);
    }
}

#[cfg(test)]
thread_local! {
    /// Whether [`GradientDefs`] and [`PatternDefs`] find definitions on this thread by comparing
    /// the gradient or name with each definition in turn.
    pub(in crate::ai_editing) static SCANNED_DEFINITIONS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    /// How many times [`GradientDefs::find`] has compared two gradients on this thread.
    pub(in crate::ai_editing) static GRADIENT_COMPARISONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// [`MAX_TILE_CHECKS`] for the checks made on this thread.
    pub(in crate::ai_editing) static TILE_CHECK_LIMIT: std::cell::Cell<u64> = const { std::cell::Cell::new(MAX_TILE_CHECKS) };
    /// [`MAX_TILE_COPIED`] and [`MAX_TILE_POINTS`] for the checks made on this thread.
    static TILE_COPY_LIMITS: std::cell::Cell<(usize, usize)> = const { std::cell::Cell::new((MAX_TILE_COPIED, MAX_TILE_POINTS)) };
    /// How many pieces of brushes have been made on this thread to check whether tiles hold them.
    static PIECES_CHECKED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many definitions [`GradientDefs::unuse`] has marked unused on this thread.
    pub(in crate::ai_editing) static GRADIENTS_UNDONE: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many times [`Writer::define_pattern`] has written a tile's art on this thread.
    pub(in crate::ai_editing) static TILES_WRITTEN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Are gradients `a` and `b` the same?
fn same_gradient(a: &Gradient, b: &Gradient) -> bool {
    #[cfg(test)]
    GRADIENT_COMPARISONS.with(|c| c.set(c.get() + 1));
    a == b
}

/// The gradient definitions, in the order they are first used, found by name and by gradient
/// without comparing each one.
#[derive(Default)]
pub(super) struct GradientDefs {
    list: Vec<GradientDef>,
    /// Each definition's place in `list`, by its name (no two definitions share one).
    names: HashMap<String, usize>,
    /// The places in `list` of the definitions no swatch names, in order, by their gradient's key
    /// ([`gradient_key`]).
    ramps: HashMap<u64, Vec<usize>>,
    /// The places in `list` of the definitions the art uses, each once, in the order they were
    /// first used.
    used: Vec<usize>,
    /// The places in `list` of the definitions made for styles whose objects may be left out
    /// ([`Self::hold`]): not written unless the art or the palette uses them.
    held: HashSet<usize>,
}

/// The state of the gradient definitions that [`Writer::gradient_rollback`] goes back to: how many
/// there are, how many of them the art uses, and the next name's number.
pub(super) struct GradientMark {
    defs: usize,
    used: usize,
    next: u64,
}

impl GradientDefs {
    /// Is `name` a definition's name?
    fn has_name(&self, name: &str) -> bool {
        #[cfg(test)]
        if SCANNED_DEFINITIONS.with(std::cell::Cell::get) {
            return self.list.iter().any(|d| d.name == name);
        }
        self.names.contains_key(name)
    }

    /// The gradient of the definition named `name`.
    pub(super) fn named(&self, name: &str) -> Option<&Gradient> {
        self.names.get(name).and_then(|i| self.list.get(*i)).map(|d| &d.gradient)
    }

    /// The place of the definition of `g`: the swatch `swatch` names when it is a gradient swatch
    /// of the same gradient, else the first definition of the same gradient that no swatch names.
    fn find(&self, g: &Gradient, swatch: Option<&str>) -> Option<usize> {
        #[cfg(test)]
        if SCANNED_DEFINITIONS.with(std::cell::Cell::get) {
            return swatch
                .and_then(|s| self.list.iter().position(|d| d.swatch && d.name == s && same_gradient(&d.gradient, g)))
                .or_else(|| self.list.iter().position(|d| !d.swatch && same_gradient(&d.gradient, g)));
        }
        let held = |i: &usize, swatch: bool| self.list.get(*i).is_some_and(|d| d.swatch == swatch && same_gradient(&d.gradient, g));
        swatch
            .and_then(|s| self.names.get(s).copied().filter(|i| held(i, true)))
            .or_else(|| self.ramps.get(&gradient_key(g))?.iter().copied().find(|i| held(i, false)))
    }

    /// Are placed gradients `a` and `b` written with one definition ([`Writer::define_gradient`]): the
    /// same stops, by the name of the same swatch or of none?
    pub(super) fn one_definition(&self, a: &GradientPaint, b: &GradientPaint, doc: &Document) -> bool {
        let (x, y) = (curve_as_stops(&a.gradient, doc, false), curve_as_stops(&b.gradient, doc, false));
        x == y && (a.swatch == b.swatch || self.find(&x, a.swatch.as_deref()) == self.find(&y, b.swatch.as_deref()))
    }

    /// Add `d`, whose name no definition has.
    fn push(&mut self, d: GradientDef) {
        let i = self.list.len();
        if !d.swatch {
            self.ramps.entry(gradient_key(&d.gradient)).or_default().push(i);
        }
        self.names.insert(d.name.clone(), i);
        if d.used {
            self.used.push(i);
        }
        self.list.push(d);
    }

    /// The name of the definition at place `i`, which the art uses when `used`, else the palette.
    fn name_at(&mut self, i: usize, used: bool) -> Option<String> {
        let d = self.list.get_mut(i)?;
        if !used {
            self.held.remove(&i);
        } else if !d.used {
            d.used = true;
            self.used.push(i);
        }
        Some(d.name.clone())
    }

    /// Mark the definitions first used after the first `used` as unused again: their places.
    fn unuse(&mut self, used: usize) -> Vec<usize> {
        let places = self.used.split_off(used.min(self.used.len()));
        #[cfg(test)]
        GRADIENTS_UNDONE.with(|c| c.set(c.get() + places.len()));
        for i in &places {
            if let Some(d) = self.list.get_mut(*i) {
                d.used = false;
            }
        }
        places
    }

    /// Mark the definitions first used after the first `used` as unused until they are used again,
    /// and hold those added after the first `len`: their places, for [`Writer::use_gradients`].
    fn hold(&mut self, len: usize, used: usize) -> Vec<usize> {
        self.held.extend(len..self.list.len());
        self.unuse(used)
    }

    /// The definitions written: those the art uses, and the others that aren't held.
    fn written(&self) -> (Vec<&GradientDef>, Vec<&GradientDef>) {
        self.list.iter().enumerate().filter(|(i, d)| d.used || !self.held.contains(i)).map(|(_, d)| d).partition(|d| d.used)
    }

    /// Keep the first `len` definitions, the first `used` of those the art uses as used; the names of
    /// those removed are free again. Only the definitions used or added since are visited.
    fn truncate(&mut self, len: usize, used: usize) {
        self.unuse(used);
        while self.list.len() > len {
            let Some(d) = self.list.pop() else { break };
            self.names.remove(&d.name);
            self.held.remove(&self.list.len());
            if !d.swatch {
                // Places are added in order, so the removed definition's is the last of its key's.
                let key = gradient_key(&d.gradient);
                if let Some(places) = self.ramps.get_mut(&key) {
                    places.pop();
                    if places.is_empty() {
                        self.ramps.remove(&key);
                    }
                }
            }
        }
    }
}

/// The pattern definitions written, each after those its art uses, found by name.
#[derive(Default)]
pub(super) struct PatternDefs {
    list: Vec<PatternOut>,
    /// Each definition's place in `list`, by its name (no two definitions share one).
    names: HashMap<String, usize>,
    /// The names the definitions are written under (no two share one).
    written: HashSet<String>,
    /// The patterns without a definition because their tiles didn't fit within the object limit, each
    /// with the number of objects written when its tile was tried last.
    past_limit: HashMap<String, usize>,
    /// How many objects each definition written took, those taken back included.
    sizes: HashMap<String, usize>,
    /// The places in `list` of the definitions that the art uses and that were written before it did
    /// (for the palette), each once.
    used: Vec<usize>,
}

impl PatternDefs {
    /// Is `name` the name a definition is written under?
    fn has_written(&self, name: &str) -> bool {
        self.written.contains(name)
    }

    /// The name pattern `name`'s definition is written under.
    pub(super) fn written_name(&self, name: &str) -> Option<&str> {
        self.find(name).and_then(|i| self.list.get(i)).map(|p| p.written.as_str())
    }

    /// Is pattern `name`'s definition one of those the reader reads, the first
    /// [`crate::import::MAX_PATTERNS`]? For a pattern defined after the art's: the definitions are
    /// then written in the order of `list`, those of `designs` graph designs before it.
    pub(super) fn is_read(&self, name: &str, designs: usize) -> bool {
        self.find(name).is_some_and(|i| i.saturating_add(designs) < crate::import::MAX_PATTERNS)
    }

    /// Does pattern `name`'s definition have the art of all its symbols?
    pub(super) fn is_whole(&self, name: &str) -> bool {
        self.find(name).and_then(|i| self.list.get(i)).is_some_and(|p| p.whole)
    }

    /// The box of pattern `name`'s definition as its header holds it ([`written_tile`]).
    pub(super) fn tile(&self, name: &str) -> Option<Rect> {
        self.find(name).and_then(|i| self.list.get(i)).map(|p| p.tile)
    }

    /// The place of pattern `name`'s definition.
    fn find(&self, name: &str) -> Option<usize> {
        #[cfg(test)]
        if SCANNED_DEFINITIONS.with(std::cell::Cell::get) {
            return self.list.iter().position(|p| p.name == name);
        }
        self.names.get(name).copied()
    }

    /// Add `p`, whose name no definition has.
    fn push(&mut self, p: PatternOut) {
        self.names.insert(p.name.clone(), self.list.len());
        self.written.insert(p.written.clone());
        self.list.push(p);
    }

    /// Are the definitions of the patterns `names`, those without one defined next, among those the
    /// reader reads, the first [`crate::import::MAX_PATTERNS`]? And do the tiles to define fit, as far
    /// as their sizes are known from tries before, when `objects` of at most `max` objects are written?
    fn fit(&self, names: &BTreeSet<&str>, objects: usize, max: usize) -> bool {
        let (mut last, mut total) = (self.list.len(), objects);
        for name in names {
            if let Some(i) = self.find(name) {
                if i >= crate::import::MAX_PATTERNS {
                    return false;
                }
                continue;
            }
            last += 1;
            // A tile that didn't fit takes more than the room there was.
            let past = self.past_limit.get(*name).map(|&at| max.saturating_sub(at) + 1);
            total = total.saturating_add(past.or_else(|| self.sizes.get(*name).copied()).unwrap_or(0));
        }
        total <= max && (last == self.list.len() || last <= crate::import::MAX_PATTERNS)
    }

    /// Is there a definition of pattern `name`? The art uses it when `used`.
    fn use_defined(&mut self, name: &str, used: bool) -> bool {
        let Some((i, p)) = self.find(name).and_then(|i| self.list.get_mut(i).map(|p| (i, p))) else { return false };
        if used && !p.used {
            p.used = true;
            self.used.push(i);
        }
        true
    }

    /// Keep the first `len` definitions, and the first `used` of those the art used later as used;
    /// the names of those removed are free again. Returns the text of those removed.
    fn truncate(&mut self, len: usize, used: usize) -> String {
        for i in self.used.drain(used.min(self.used.len())..) {
            if let Some(p) = self.list.get_mut(i) {
                p.used = false;
            }
        }
        let mut text = String::new();
        for p in self.list.drain(len.min(self.list.len())..) {
            self.names.remove(&p.name);
            self.written.remove(&p.written);
            text.push_str(&p.text);
        }
        text
    }
}

/// The patterns an art style paints with ([`Writer::style_patterns`]): the names their definitions
/// are written under, by the document's, the tiles of those definitions, by the names they are written
/// under, and what takes art space to the document.
pub(super) struct StylePatterns {
    pub(super) names: HashMap<String, String>,
    pub(super) tiles: HashMap<String, Rect>,
    pub(super) space: Affine,
}

/// The definitions written, and what was counted for them, when an art style or a graphic style started
/// ([`Writer::definitions_mark`]).
pub(super) struct DefinitionsMark {
    gradients: GradientMark,
    /// How many pattern definitions there are, and how many of the palette's the art uses.
    patterns: (usize, usize),
    charges: Charges,
    bound: usize,
    assets: usize,
    styles: (usize, u64),
    /// The stories of type written, and how many definitions hold some.
    texts: (TextMark, usize),
    warnings: usize,
    /// Whether an image was left out for lack of room ([`Writer::image`]).
    image_left_out: bool,
}

pub(in crate::ai_editing) const DIAMOND: &str =
    "diamond gradients are written as radial gradients through their corners, with the same stops, in the editing data for other apps";
pub(in crate::ai_editing) const SPREAD: &str = "gradients that repeat or reflect are written with their stops repeated across the shape (at most 256 stops, padding past them) in the editing data for other apps";

/// Can `g` be written as a gradient (a linear, radial, conic or diamond one with stops, no more
/// than the `.ai` reader reads; a conic is written linear, [`CONIC`], and a diamond radial,
/// [`DIAMOND`])?
pub(super) fn writable_gradient(g: &Gradient) -> bool {
    !matches!(g.kind, GradientKind::Freeform | GradientKind::Contour) && !g.stops.is_empty() && g.stops.len() <= crate::import::MAX_GRADIENT_STOPS
}

/// `g` as the data holds its colors: one mixed by the Perceptual method or around the hue wheel
/// (the data's gradients mix their stops' colors directly) as a classic gradient of the stops on
/// its curve in process colors ([`Gradient::as_classic_curve`]), no more than the `.ai` reader
/// reads when it pads ([`GRADIENT_PERCEPTUAL`], [`GRADIENT_HUE`]); a classic one with the
/// midpoints the data draws alike ([`written_midpoints`]; one that repeats or reflects gets them
/// once its runs are written out, [`written_runs`]), and one the data can't hold as a
/// gradient ([`writable_gradient`]) as it is. `doc` has the swatches its stops link to, and `on_screen`
/// is as in [`written_midpoints`].
pub(super) fn curve_as_stops<'a>(g: &'a Gradient, doc: &Document, on_screen: bool) -> std::borrow::Cow<'a, Gradient> {
    use std::borrow::Cow;
    if !writable_gradient(g) {
        return Cow::Borrowed(g);
    }
    if g.method.is_classic() {
        return written_midpoints(g, doc, on_screen);
    }
    let curve = g.as_classic_curve();
    Cow::Owned(if curve.is_spread() { curve } else { curve.fitted(crate::import::MAX_GRADIENT_STOPS).into_owned() })
}

/// `g` as the definition of a paint without a placement of its own (a swatch's, a graphic style's
/// fill) holds it: one mixed by the Perceptual method or around the hue wheel as the stops on its
/// curve, and a classic one with the midpoints the data draws alike ([`curve_as_stops`]), and one
/// that repeats or reflects with its stops repeated along its vector ([`written_runs`]). `None` when
/// the data can't hold it as a gradient ([`writable_gradient`]). `doc` has the swatches its stops
/// link to.
pub(super) fn unplaced_gradient(g: &Gradient, doc: &Document) -> Option<Gradient> {
    let held = written_runs(&curve_as_stops(g, doc, false), doc, false).into_owned();
    writable_gradient(&held).then_some(held)
}

/// `g` with its stops that mix a spot ink with process inks in process colors
/// ([`ai_ops::without_mixed_inks`]) and then the midpoints the data draws alike
/// ([`written_midpoints`]): beside a stop without its spot ink, a midpoint can be a stop of its own.
/// The flag is that of the stops left out. `None` when it has no such stop.
fn process_ramp(ramps: &mut ai_ops::MixedInkRamps, doc: &Document, g: &Gradient, on_screen: bool) -> Option<(Gradient, bool)> {
    let (process, left_out) = ramps.get(doc, g)?;
    Some((written_midpoints(&process, doc, on_screen).into_owned(), left_out))
}

/// Is each midpoint of `g` between two of its stops one the reader keeps
/// ([`crate::import::STOP_MIDPOINTS`])? The last stop's has no place on the ramp, nor has that of a
/// stop at the same place as the next, as where a gradient repeats.
pub(super) fn midpoints_read(g: &Gradient) -> bool {
    let (least, most) = crate::import::STOP_MIDPOINTS;
    // Within the precision a stop holds its midpoint in.
    let kept = |s: &GradientStop| (least - 1e-6..=most + 1e-6).contains(&f64::from(s.midpoint));
    sorted_stops(g).windows(2).all(|w| matches!(w, [a, b] if a.offset == b.offset || kept(a)))
}

/// `tile` as its definition's header holds it: y up, its sides as written.
pub(super) fn written_tile(tile: Rect) -> Rect {
    let t = Affine::FLIP_Y.transform_rect_bbox(tile);
    Rect::new(ps::written(t.x0), ps::written(t.y0), ps::written(t.x1), ps::written(t.y1))
}

/// Does the reader read a definition of the tile `tile`? It needs positive area and coordinates within
/// its limit.
fn tile_reads(tile: Rect) -> bool {
    let t = written_tile(tile);
    [t.x0, t.y0, t.x1, t.y1].iter().all(|v| v.abs() <= crate::import::MAX_AI_ART_COORD) && has_area(t)
}

fn has_area(t: Rect) -> bool {
    t.x1 > t.x0 && t.y1 > t.y0
}

/// Is a gradient of `kind` written as a radial one: a radial gradient, or a diamond (the ellipse
/// through its square's corners, [`DIAMOND`])?
pub(super) fn written_radial(kind: GradientKind) -> bool {
    matches!(kind, GradientKind::Radial | GradientKind::Diamond)
}

/// The size in points under which the 4 decimals a gradient's place is written with (`Xm`, or a
/// radial one's `Bm`, which the reader takes over `Bg`'s numbers; [`Writer::instance`]) can lose it.
const SMALLEST_PLACE: f64 = 1e-3;

/// The size in points under which those decimals can round the length or the width of a gradient written
/// as a radial one to 0, at any angle: half of the last decimal both down and across the page.
const FLAT_RADIAL: f64 = 0.5e-4 * std::f64::consts::SQRT_2;

/// Is gradient `g`, placed on `bounds`, long enough, and one written as a radial gradient also wide
/// enough across its vector, for the reader to place it as it is written?
pub(super) fn keeps_its_place(g: &GradientPaint, bounds: Rect) -> bool {
    let geom = g.placed_on(bounds);
    let length = geom.length();
    length >= SMALLEST_PLACE && (!written_radial(g.gradient.kind) || length * geom.aspect >= SMALLEST_PLACE)
}

/// The first name of `Gradient`, `Gradient 2`, `Gradient 3`, … numbered `next` or higher for
/// which `taken` returns false (`Gradient` is number 1); `next` is set past it.
pub(in crate::ai_editing) fn free_gradient_name(next: &mut u64, mut taken: impl FnMut(&str) -> bool) -> String {
    loop {
        let name = if *next <= 1 { String::from("Gradient") } else { format!("Gradient {next}") };
        *next = next.saturating_add(1);
        if !taken(&name) {
            return name;
        }
    }
}

/// Is `stop` linked to a global process color of `doc` (one [`Writer::stop_color`] writes as its
/// color, [`STOP_LINKS`])?
fn links_global_process(doc: &vectorcraft_doc::Document, stop: &GradientStop) -> bool {
    stop.swatch
        .as_deref()
        .filter(|n| *n != REGISTRATION)
        .and_then(|name| doc.swatch(name))
        .is_some_and(|sw| matches!(sw.paint, Paint::Solid { swatch: None, .. }) && !sw.spot && sw.global)
}

/// The stops of `g` in order of their place on the ramp.
fn sorted_stops(g: &Gradient) -> Vec<&GradientStop> {
    let mut stops: Vec<&GradientStop> = g.stops.iter().collect();
    stops.sort_by(|a, b| a.offset.total_cmp(&b.offset));
    stops
}

impl Writer<'_> {
    /// Each gradient swatch's definition, named after the swatch, before the art is written.
    pub(in crate::ai_editing) fn reserve_swatch_gradients(&mut self) {
        let doc = self.doc;
        for sw in doc.swatches_iter() {
            // As `swatch_paint` writes it: without a placement ([`unplaced_gradient`]), and with the
            // stops that mix a spot ink with process inks in process colors.
            if let Paint::Gradient(g) = &sw.paint
                && !self.gradients.has_name(&sw.name)
                && let Some(gradient) = unplaced_gradient(&g.gradient, doc)
            {
                let gradient = process_ramp(&mut self.mixed_ink_ramps, doc, &gradient, false).map_or(gradient, |(process, _)| process);
                self.gradients.push(GradientDef { name: sw.name.clone(), gradient, swatch: true, used: false });
            }
        }
    }

    /// The name of the definition of `g`: the swatch `swatch` names when it is a gradient swatch
    /// of the same gradient, else a definition of the same gradient that no swatch names, else a
    /// new one ([`free_gradient_name`]: `Gradient`, numbered when taken by another definition, a
    /// swatch, a pattern or the name a pattern definition is written under).
    /// Warns of one the data draws with other colors ([`rounds_midpoints`]).
    pub(super) fn define_gradient(&mut self, g: &Gradient, swatch: Option<&str>) -> String {
        if rounds_midpoints(g) {
            self.warn(GRADIENT_MIDPOINTS);
        }
        let used = !self.in_palette;
        let found = self.gradients.find(g, swatch);
        if let Some(name) = found.and_then(|i| self.gradients.name_at(i, used)) {
            return name;
        }
        let (doc, gradients, patterns) = (self.doc, &self.gradients, &self.patterns);
        let name = free_gradient_name(&mut self.next_gradient, |name| {
            gradients.has_name(name) || patterns.has_written(name) || doc.swatch(name).is_some() || doc.pattern(name).is_some()
        });
        self.gradients.push(GradientDef { name: name.clone(), gradient: g.clone(), swatch: false, used });
        name
    }

    /// The gradient definitions' state, for [`Self::gradient_rollback`].
    pub(super) fn gradient_mark(&self) -> GradientMark {
        GradientMark { defs: self.gradients.list.len(), used: self.gradients.used.len(), next: self.next_gradient }
    }

    /// The gradient definitions as they were at `mark` ([`Self::gradient_mark`]).
    pub(super) fn gradient_rollback(&mut self, mark: GradientMark) {
        self.gradients.truncate(mark.defs, mark.used);
        self.next_gradient = mark.next;
    }

    /// The gradient and pattern definitions' state, for [`Self::definitions_rollback`].
    pub(super) fn definitions_mark(&self) -> DefinitionsMark {
        DefinitionsMark {
            gradients: self.gradient_mark(),
            patterns: (self.patterns.list.len(), self.patterns.used.len()),
            charges: self.charges(),
            bound: self.bound.len(),
            assets: self.asset_order.len(),
            styles: self.styles.written(),
            texts: (self.texts.written(), self.typed_definitions),
            warnings: self.warnings.len(),
            image_left_out: self.image_left_out,
        }
    }

    /// The gradient and pattern definitions as they were at `mark` ([`Self::definitions_mark`]), for a
    /// graphic style of the panel that isn't written: those written since are taken back
    /// ([`Self::definitions_back`]) with the warnings given since, apart from those of the limits art was
    /// left out for ([`SAVE_LIMITS`]). A tile's art defines no symbol here. Styles with pattern fills are
    /// written after [`Self::symbols`], which tried every symbol, and one that found no room then finds
    /// none now.
    pub(super) fn panel_definitions_rollback(&mut self, mark: DefinitionsMark) {
        let warnings = mark.warnings;
        let limits = SAVE_LIMITS.map(|limit| self.warnings.iter().skip(warnings).any(|w| w == limit).then_some(limit));
        self.definitions_back(mark);
        self.warnings.truncate(warnings);
        for limit in limits.into_iter().flatten() {
            self.warn(limit);
        }
    }

    /// The gradient and pattern definitions as they were at `mark` ([`Self::definitions_mark`]): those
    /// written since are taken back with the objects counted for them, the stories of the type in
    /// their tiles, the art styles written since and the warnings given since. A definition that didn't
    /// fit is no art left out: what is written in its place counts what it leaves out.
    pub(super) fn definitions_rollback(&mut self, mark: DefinitionsMark) {
        self.forget_left_out(mark.charges);
        self.image_left_out = mark.image_left_out;
        let warnings = mark.warnings;
        self.definitions_back(mark);
        self.warnings.truncate(warnings);
    }

    /// [`Self::definitions_rollback`] for art that was cut short after its definitions were written:
    /// what it left out still counts as [`Self::replaced_since`] has it, and the warnings stay.
    pub(super) fn definitions_back(&mut self, mark: DefinitionsMark) {
        let removed = self.patterns.truncate(mark.patterns.0, mark.patterns.1);
        // No definition written since `mark` stays: nothing it was charged is kept.
        self.forget_definitions(&mark.charges);
        self.give_back(mark.charges, &removed);
        self.image_effects_short = mark.charges.image_effects_short;
        self.effects_left_out = mark.charges.effects_left_out;
        self.bound.truncate(mark.bound);
        self.assets_back(mark.assets);
        self.styles.forget(mark.styles);
        self.texts.take_back(mark.texts.0);
        self.typed_definitions = mark.texts.1;
        self.gradient_rollback(mark.gradients);
    }

    /// The gradient definitions first used since `mark`, for a style whose object may still be left
    /// out: they are unused, and those made since are left out of the file, until something uses
    /// them ([`Self::use_gradients`] when the object is written). With them the warnings given since,
    /// taken out until then. None of either when a pattern was defined since: its tile may use the
    /// gradients and be what the warnings are about, and is written whether or not the object is, unless
    /// the caller takes it back ([`Self::patterns_since`]).
    pub(super) fn hold_gradients(&mut self, mark: &DefinitionsMark) -> (Vec<usize>, Vec<String>) {
        if self.patterns.list.len() > mark.patterns.0 {
            return (Vec::new(), Vec::new());
        }
        (self.gradients.hold(mark.gradients.defs, mark.gradients.used), self.warnings.split_off(mark.warnings.min(self.warnings.len())))
    }

    /// Was a pattern defined, or one of the palette's first used by the art, since `mark`?
    pub(super) fn patterns_since(&self, mark: &DefinitionsMark) -> bool {
        self.patterns.list.len() > mark.patterns.0 || self.patterns.used.len() > mark.patterns.1
    }

    /// The art uses the gradient definitions at `places` ([`Self::hold_gradients`]).
    pub(super) fn use_gradients(&mut self, places: &[usize]) {
        for i in places {
            self.gradients.name_at(*i, true);
        }
    }

    /// `p` as the paint of a fill or stroke whose gradient is placed on `bounds`: a gradient is
    /// placed there (it then no longer depends on the shape it paints, which may be cut); one the
    /// data can't hold is its average color, with a warning. A radial gradient keeps its own aspect
    /// ratio, also one past the ratios it is drawn with ([`GradientPaint::placed_on`]), unless it repeats
    /// or reflects: its stops are then repeated as it is drawn.
    pub(super) fn placed(&mut self, p: &Paint, bounds: Rect) -> Paint {
        self.placed_over(p, bounds, bounds)
    }

    /// [`Self::placed`] for paint that reaches `area`: a gradient that repeats or reflects is
    /// written with its stops repeated over `area`.
    pub(super) fn placed_over(&mut self, p: &Paint, bounds: Rect, area: Rect) -> Paint {
        let Paint::Gradient(g) = p else { return p.clone() };
        let in_mask = self.mask_level.is_some();
        let mut geom = if g.gradient.is_spread() { g.resolve(bounds) } else { g.placed_on(bounds) };
        // The data has no spread: a gradient that repeats or reflects is written with its stops
        // repeated over `area` (a conic one, written linear, around its turn).
        let mut g: GradientPaint = (**g).clone();
        // A gradient written as its average color (a freeform one, or one without stops or with
        // more than the reader reads) keeps its own stops.
        if writable_gradient(&g.gradient) {
            if !g.gradient.method.is_classic() {
                self.warn_curve(&g.gradient);
            }
            let written = curve_as_stops(&g.gradient, self.doc, in_mask).into_owned();
            // The swatch's definition mixes a gray and a CMYK color in inks, as the page does.
            if in_mask && g.swatch.is_some() && !g.gradient.is_spread() {
                let on_page = curve_as_stops(&g.gradient, self.doc, false);
                let named = |ramp: &Gradient| self.gradients.find(ramp, g.swatch.as_deref()).is_some_and(|i| self.gradients.list[i].swatch);
                if named(&on_page) && !named(&written) {
                    self.warn(MASK_SWATCH);
                }
            }
            g.gradient = written;
        }
        if g.gradient.is_spread() {
            self.warn(SPREAD);
            let colors = written_run_colors(self.doc, in_mask);
            match g.gradient.padded_in(&geom, area, crate::import::MAX_GRADIENT_STOPS, colors) {
                Some(padded) => {
                    g.gradient = padded.gradient;
                    geom = padded.geom;
                }
                None => g.gradient = g.gradient.unrolled_in(crate::import::MAX_GRADIENT_STOPS, colors).into_owned(),
            }
            g.gradient = written_midpoints(&g.gradient, self.doc, in_mask).into_owned();
        }
        let finite = [geom.start.x, geom.start.y, geom.end.x, geom.end.y, geom.aspect].iter().all(|v| v.is_finite());
        let radial = written_radial(g.gradient.kind);
        if g.gradient.kind == GradientKind::Contour {
            self.warn("editable contour gradients are replaced with a flat color");
            return Paint::solid(average(&g.gradient));
        }
        if g.gradient.kind == GradientKind::Freeform {
            self.warn(GRADIENTS);
            return Paint::solid(average(&g.gradient));
        }
        let flat = geom.length() < 1e-9 || (radial && geom.length() * geom.aspect.min(1.0) < FLAT_RADIAL);
        if !writable_gradient(&g.gradient) || !finite || flat {
            self.warn(GRADIENT_SHAPES);
            return Paint::solid(average(&g.gradient));
        }
        if let Some(process) = self.without_mixed_inks(&g.gradient) {
            g.gradient = process;
        }
        Paint::Gradient(Box::new(GradientPaint { geom: Some(geom), ..g }))
    }

    /// `g` with its stops that mix a spot ink with process inks in process colors
    /// ([`process_ramp`]), with a warning ([`STOP_MIXES`]), and another
    /// ([`MIXES_PAST_LIMIT`]) when the stops it needs don't all fit. `None` when it has no such stop.
    pub(super) fn without_mixed_inks(&mut self, g: &Gradient) -> Option<Gradient> {
        let (process, left_out) = process_ramp(&mut self.mixed_ink_ramps, self.doc, g, self.mask_level.is_some())?;
        self.warn(STOP_MIXES);
        if left_out {
            self.warn(MIXES_PAST_LIMIT);
        }
        Some(process)
    }

    /// The warnings for gradient `g`, mixed by the Perceptual method or around the hue wheel,
    /// written as the stops on its curve ([`curve_as_stops`]): [`GRADIENT_PERCEPTUAL`] or
    /// [`GRADIENT_HUE`], and [`STOP_LINKS`] when one of its stops is linked to a global process
    /// color (the stops on the curve hold no links).
    pub(super) fn warn_curve(&mut self, g: &Gradient) {
        self.warn(if g.method.is_hue() { GRADIENT_HUE } else { GRADIENT_PERCEPTUAL });
        let doc = self.doc;
        if g.stops.iter().any(|s| links_global_process(doc, s)) {
            self.warn(STOP_LINKS);
        }
    }

    /// The fills and strokes of `n` that paint (outline `bp`), their gradients placed
    /// ([`Self::placed`]): a fill's on the shape's bounds, a stroke's on what it paints, the stops
    /// of one that repeats or reflects repeated over the box the stroke paints, miter spikes
    /// included ([`StrokeLayer::bounds_on`]). A freeform gradient that can be written as a mesh keeps
    /// its points ([`Self::freeform_kept`]), and a gradient along or across a stroke stays for
    /// [`Self::stroke_gradient_art`]. On a brushed stroke, and where [`Self::flat_gradients`] is on,
    /// both are their average color. In the art of an overprinting brush stroke they overprint
    /// ([`Self::with_brush_mark`]).
    pub(super) fn items(&mut self, n: &vectorcraft_doc::Node, bp: &BezPath) -> Vec<AppearanceItem> {
        let bounds = bp.bounding_box();
        super::visible_items(n)
            .into_iter()
            .map(|i| {
                let item = match i {
                    AppearanceItem::Fill(f) => {
                        let paint = self.freeform_kept(&f.paint, f.overprint, bounds).unwrap_or_else(|| self.placed(&f.paint, bounds));
                        AppearanceItem::Fill(FillLayer { paint, ..f.clone() })
                    }
                    AppearanceItem::Stroke(s) => {
                        let paint = match s.path_gradient() {
                            Some(_) if s.brush.is_none() && !self.flat_gradients => s.paint.clone(),
                            Some(g) => {
                                self.warn(GRADIENTS);
                                Paint::solid(average(&g.gradient))
                            }
                            None => {
                                let spread = matches!(&s.paint, Paint::Gradient(g) if g.gradient.is_spread());
                                let reach = if spread { s.bounds_on(bp, bounds) } else { bounds };
                                let on = s.paint_bounds(bounds);
                                let kept = if s.brush.is_none() { self.freeform_kept(&s.paint, s.overprint, on) } else { None };
                                kept.unwrap_or_else(|| self.placed_over(&s.paint, on, reach))
                            }
                        };
                        AppearanceItem::Stroke(StrokeLayer { paint, ..s.clone() })
                    }
                };
                self.with_brush_mark(item)
            })
            .collect()
    }

    /// Can paint `p` be written as the paint of a path object: a color, a placed gradient, or a
    /// pattern [`Self::pattern_writable`]?
    pub(super) fn direct(&self, p: &Paint) -> bool {
        match p {
            Paint::Solid { .. } => true,
            Paint::Gradient(g) => g.geom.is_some() && writable_gradient(&g.gradient),
            Paint::Pattern { pattern, .. } => self.pattern_writable(pattern),
            Paint::None => false,
        }
    }

    /// Does a plain line of `s`'s paint draw it ([`Self::direct`], and the line style operators can
    /// write it)? Gradients on strokes are in files from version 16 on, and one along or across the
    /// stroke is written as pieces of it ([`Self::stroke_gradient_art`]).
    pub(super) fn direct_stroke(&self, s: &StrokeLayer) -> bool {
        if (!self.version.holds(16) && matches!(s.paint, Paint::Gradient(_))) || s.path_gradient().is_some() {
            return false;
        }
        let [a, b, c, d, ..] = self.to_art.as_coeffs();
        // Operators receive transformed path coordinates, but their width is in art units.
        // A non-isometric map needs the stroke's outline transformed too (including in masks,
        // whose dictionary temporarily clears the clipping region of a pattern fallback).
        let isometry = (a * a + b * b - 1.0).abs() < 1e-9 && (c * c + d * d - 1.0).abs() < 1e-9 && (a * c + b * d).abs() < 1e-9;
        isometry && self.direct(&s.paint) && crate::ai_ops::plain_stroke(s)
    }

    /// The paint `items` of an object of transparency `xy` as one path object paints: no paint, a
    /// fill, a plain line, or both, the line over the fill, and the path object's transparency, which
    /// is a single item's own on an object without any. `None` when the object has other paint, or a
    /// fill or stroke whose opacity or blending mode the path object can't have.
    pub(super) fn plain_paint<'i>(
        &self,
        items: &'i [AppearanceItem],
        xy: super::Xy,
    ) -> Option<(Option<&'i FillLayer>, Option<&'i StrokeLayer>, super::Xy)> {
        let xy = match items {
            [one] if super::translucent(one) && xy.draws_plain() => super::Xy::of_item(one),
            _ if items.iter().any(super::translucent) => return None,
            _ => xy,
        };
        match items {
            [] => Some((None, None, xy)),
            [AppearanceItem::Fill(f)] if self.direct(&f.paint) => Some((Some(f), None, xy)),
            [AppearanceItem::Stroke(s)] if self.direct_stroke(s) => Some((None, Some(s), xy)),
            [AppearanceItem::Fill(f), AppearanceItem::Stroke(s)] if self.direct(&f.paint) && self.direct_stroke(s) => Some((Some(f), Some(s), xy)),
            _ => None,
        }
    }

    /// The painting operator `op` of a subpath (`closed` or open), with the gradient instances of
    /// the fill (`fill`) and the stroke (`stroke`) around it when it is the last subpath of its
    /// object: `Bb` … `op` `flag BB`, the stroke's `1 Bb` … after the fill's `BB`; the flag is 0, or
    /// with a stroke 2 (closed) or 1 (open). `stroked`: the object has a stroke. A clipping path's
    /// instances (`clip`) don't issue a clip of their own. `path`: the path the operator paints (all
    /// its subpaths), in the document.
    pub(super) fn painted(
        &mut self,
        op: char,
        closed: bool,
        gradients: (Option<&GradientPaint>, Option<&GradientPaint>),
        stroked: bool,
        clip: bool,
        path: &BezPath,
    ) {
        let op = if closed { op } else { op.to_ascii_uppercase() };
        let flag = match (stroked, closed) {
            (false, _) => "0 BB",
            (true, true) => "2 BB",
            (true, false) => "1 BB",
        };
        let (fill, stroke) = gradients;
        if let Some(f) = fill {
            self.instance(f, false, clip, path);
            if stroke.is_some() {
                self.line(if closed { "2 BB" } else { "1 BB" });
            }
        }
        if let Some(s) = stroke {
            self.instance(s, true, clip, path);
        }
        self.body.push(op);
        self.body.push('\n');
        if fill.is_some() || stroke.is_some() {
            self.line(flag);
        }
    }

    /// A gradient instance's start (placed gradient `g`, on the stroke when `stroke`, on `path` in
    /// the document), before its painting operator: `Bb` (`1 Bb` on the stroke); a radial
    /// gradient's focal point `x y angle fraction Bh` (its offset from the center in the space of the
    /// gradient's matrices, then its angle and fraction as [`placement`] gives them; `0 0 0 0 Bh` at
    /// the center); `flag (name) x y angle length a b c d tx ty 1 Bg` (flag 1, or 0 for a clipping
    /// path; the rest as [`placement`] gives them); then the gradient's place: a linear one's `a b c d tx ty Xm` (the
    /// unit vector onto its whole ramp), its cap before the first stop `… Bc`, a `… Bm` for each pair
    /// of stops next to each other (the unit vector onto the part between them) and its cap past the
    /// last stop; a radial one's `… Bm` (the unit circle onto its extent ellipse).
    pub(super) fn instance(&mut self, g: &GradientPaint, stroke: bool, clip: bool, path: &BezPath) {
        let Some(geom) = g.geom else { return };
        self.line(if stroke { "1 Bb" } else { "Bb" });
        self.instance_head(g, clip, path);
        let m = self.grad_space;
        let u = geom.end - geom.start;
        let radial = written_radial(g.gradient.kind);
        // The unit vector along the gradient, and across it as long.
        let frame = |from: f64, to: f64| {
            let p = geom.start + u * from;
            m * Affine::new([u.x * (to - from), u.y * (to - from), -u.y, u.x, p.x, p.y])
        };
        let mut matrix = |a: Affine, op: &str| {
            ps::push_nums(&mut self.body, &a.as_coeffs());
            self.body.push_str(op);
            self.body.push('\n');
        };
        if radial {
            matrix(m * geom.unit_frame().unwrap_or(Affine::new([u.x, u.y, -u.y, u.x, geom.start.x, geom.start.y])), "Bm");
            return;
        }
        matrix(frame(0.0, 1.0), "Xm");
        let offsets: Vec<f64> = sorted_stops(&g.gradient).iter().map(|s| f64::from(s.offset)).collect();
        let len = u.hypot().max(1e-9);
        let (first, last) = (offsets.first().copied().unwrap_or(0.0), offsets.last().copied().unwrap_or(1.0));
        matrix(frame(first - CAP / len, first), "Bc");
        for pair in offsets.windows(2) {
            if let [a, b] = pair {
                matrix(frame(*a, *b), "Bm");
            }
        }
        matrix(frame(last, last + CAP / len), "Bc");
    }

    /// A gradient instance's focal point (`Bh`, radial gradients only) and its `Bg` line, as
    /// [`Self::instance`] writes them; also what a fill's art style holds after its `Bb`.
    pub(super) fn instance_head(&mut self, g: &GradientPaint, clip: bool, path: &BezPath) {
        let Some(mut geom) = g.geom else { return };
        if g.gradient.kind != GradientKind::Radial {
            // Only a radial gradient has a focal point (a plug-in's or a file's other kinds can
            // carry one that draws nothing): a diamond's circle stays centered.
            geom.focal = None;
        }
        let name = self.define_gradient(&g.gradient, g.swatch.as_deref());
        let m = self.grad_space;
        let radial = written_radial(g.gradient.kind);
        let place = placement(&geom, radial, &(self.canvas * path.clone()), self.canvas);
        if radial {
            let c = m * geom.start;
            let off = geom.focal.map_or(Vec2::ZERO, |f| m * f - c);
            let (angle, fraction) = if off.hypot() > 1e-9 { place.focal } else { (0.0, 0.0) };
            let off = if fraction > 0.0 { off } else { Vec2::ZERO };
            ps::push_nums(&mut self.body, &[off.x, off.y, angle, fraction]);
            self.line("Bh");
        }
        let _ = write!(self.body, "{} {} ", u8::from(!clip), ps::bytes(name.as_bytes()));
        ps::push_nums(&mut self.body, &place.bg);
        ps::push_nums(&mut self.body, &place.transform.as_coeffs());
        self.line("1 Bg");
    }

    /// A gradient definition: `%AI5_BeginGradient: (name)`, `(name) type stops Bd` (type 0 linear,
    /// 1 radial), `[`, each stop on a `%_` line (`color style opacity 6 midpoint rampPoint Bs`), a
    /// linear gradient's from the last to the first and a radial one's from the first to the last,
    /// `BD`, `%AI5_EndGradient`.
    fn gradient_def(&mut self, s: &mut String, d: &GradientDef) {
        if d.gradient.dither {
            self.warn(GRADIENT_DITHER);
        }
        if d.gradient.kind == GradientKind::Conic {
            self.warn(CONIC);
        }
        if d.gradient.kind == GradientKind::Diamond {
            self.warn(DIAMOND);
        }
        let name = ps::bytes(d.name.as_bytes());
        let radial = written_radial(d.gradient.kind);
        let _ = writeln!(s, "%AI5_BeginGradient: {name}\n{name} {} {} Bd\n[", u8::from(radial), d.gradient.stops.len());
        let mut stops = sorted_stops(&d.gradient);
        if !radial {
            stops.reverse();
        }
        for stop in stops {
            s.push_str("%_");
            self.stop_color(s, stop);
            ps::push_nums(s, &[f64::from(unit(stop.opacity)), 6.0, f64::from(stop.midpoint) * 100.0, f64::from(stop.offset) * 100.0]);
            s.push_str("Bs\n");
        }
        s.push_str("BD\n%AI5_EndGradient\n");
    }

    /// A stop's color, in the document's color model ([`ai_ops::in_mode`]), and its style: gray
    /// `lightness 0`, CMYK `c m y k 1`, RGB (and Lab, as RGB) in an RGB document
    /// `c m y k r g b 2` with its CMYK equivalent; a spot color its full color's CMYK equivalent,
    /// then its RGB values when it isn't CMYK or the stop's tints are mixed from an RGB color
    /// ([`GradientStop::tint_source`]), its name and how much lighter than the full color,
    /// then `3` (CMYK), or `1 4` (RGB, and Lab as RGB). RGB values are in the working RGB space: an
    /// RGB color's own and a Lab color's converted ([`ai_ops::rgb_values`]). An RGB color's CMYK
    /// equivalent is converted from its values as written ([`ai_ops::as_written`]), a Lab color's
    /// from its Lab values, and a spot color's CMYK equivalent and RGB values both come from its full
    /// color as the palette writes it.
    fn stop_color(&mut self, s: &mut String, stop: &GradientStop) {
        let doc = self.doc;
        let intent = self.cms.settings().intent;
        if let Some(name) = stop.swatch.as_deref().filter(|n| *n != REGISTRATION)
            && let Some(sw) = doc.swatch(name)
            && let Paint::Solid { color: full, swatch: None, .. } = sw.paint
        {
            if sw.spot {
                let full = ai_ops::as_written(full);
                let cmyk = self.cms.to_cmyk(&doc.linked_color(full, true), intent).map(unit);
                ps::push_nums(s, &cmyk.map(f64::from));
                let mixed_from = stop.tint_source().filter(|_| doc.color_mode == vectorcraft_doc::ColorMode::Cmyk).unwrap_or(full);
                let rgb = !matches!(mixed_from, Color::Cmyk { .. });
                if rgb {
                    ps::push_nums(s, &ai_ops::rgb_values(mixed_from).map(f64::from));
                }
                s.push_str(&ps::bytes(name.as_bytes()));
                s.push(' ');
                ps::push_num(s, f64::from(1.0 - unit(stop.tint)));
                s.push_str(if rgb { " 1 4 " } else { " 3 " });
                return;
            }
            if sw.global {
                self.warn(STOP_LINKS);
            }
        }
        match ai_ops::in_mode(stop.color, doc.color_mode) {
            Color::Gray { k } => {
                ps::push_num(s, f64::from(1.0 - unit(k)));
                s.push_str(" 0 ");
            }
            Color::Cmyk { c, m, y, k } => {
                ps::push_nums(s, &[c, m, y, k].map(|v| f64::from(unit(v))));
                s.push_str("1 ");
            }
            color @ (Color::Rgb { .. } | Color::Lab { .. }) => {
                let source = if matches!(color, Color::Rgb { .. }) { ai_ops::as_written(color) } else { color };
                let cmyk = self.cms.to_cmyk(&source, intent).map(unit);
                ps::push_nums(s, &cmyk.map(f64::from));
                ps::push_nums(s, &ai_ops::rgb_values(color).map(f64::from));
                s.push_str("2 ");
            }
        }
    }

    // ---------- patterns ----------

    /// Can pattern `name` be written as a definition and painted with from here: the document has
    /// it, its tile ([`tile_holds_art`]) or one period of its tiling ([`Fold`]) can be the
    /// definition's, and it isn't used in another pattern's definition or nested more than
    /// [`MAX_NEST`] deep? A definition shows all the patterns in its art, so in the tiles of others
    /// it can't hold one that is nested past [`MAX_TILE_DEPTH`] there. A tile and its art are at
    /// their own size, whatever the canvas: those of the original document, not of the reduced page.
    pub(super) fn pattern_writable(&self, name: &str) -> bool {
        if !self.defining.is_empty() || self.nest >= MAX_NEST || (self.in_symbol && !self.symbols_live) {
            return false;
        }
        if self.pattern_depth == 0 && self.patterns.find(name).is_some() {
            return true;
        }
        self.tile_form(name).is_some_and(|(_, levels)| self.pattern_depth == 0 || self.pattern_depth + levels <= MAX_TILE_DEPTH)
    }

    /// What pattern `name`'s definition holds and how deep its tiles nest ([`tile_levels`]); `None`
    /// when neither its tile nor one period of its tiling can be the definition's. Worked out once
    /// for each pattern.
    pub(super) fn tile_form(&self, name: &str) -> NestedForm {
        let mut forms = self.pattern_forms.borrow_mut();
        if let Some(&form) = forms.get(name) {
            return form;
        }
        let doc = self.symbol_doc;
        let form = doc.pattern(name).and_then(|def| {
            let tile = tile_holds_art(def, doc).then_some(TileForm::Tile);
            let form = tile.or_else(|| Fold::of(def, doc).map(|_| TileForm::Period))?;
            Some((form, tile_levels(doc, name)))
        });
        forms.insert(name.to_string(), form);
        form
    }

    /// Warn when a pattern defined in the data has a path in its tile, or in an opacity mask of a tile
    /// written as one repeat of its tiling ([`Fold`]), that loses its Warp
    /// ([`Writer::warped_patterns`]) or another geometry effect ([`Writer::distorted_tiles`]). A pattern
    /// that nothing uses and no swatch holds isn't defined. A warning while the tile is written would
    /// leave out a brush whose art first uses it.
    pub(in crate::ai_editing) fn warn_warped_patterns(&mut self) {
        if self.warped_patterns.iter().any(|name| self.patterns.find(name).is_some()) {
            self.warn(super::WARPED_PATHS);
        }
        if self.distorted_tiles.iter().any(|name| self.patterns.find(name).is_some()) {
            self.warn(super::DISTORTED_PATHS);
        }
    }

    /// Write pattern `name`'s definition, once, under its written name ([`written_name`]):
    /// `%AI3_BeginPattern: (name)`, `(name) llx lly urx ury` (the tile, y up), the tile's box (an
    /// unpainted path whose dictionary marks it, `AIPattern_Editor_Backing_Tile_Rect`) and the art
    /// on `%_` lines, `E`, `%AI3_EndPattern`. The definition's tiles make a grid and its box cuts
    /// off its art, so a pattern of other tiles or of art past its tile is written as one period of
    /// its tiling ([`Fold`]), with a warning.
    /// Returns a warning when it can't be ([`Self::pattern_writable`]), or when its box and art don't all fit
    /// within the limits ([`Self::take_art`]). Art that didn't fit is written again only when there is
    /// more room than there was for it, or another definition has been written since
    /// ([`Self::still_short`]).
    pub(super) fn define_pattern(&mut self, name: &str) -> Result<(), &'static str> {
        if !self.pattern_writable(name) {
            return Err(super::PATTERNS);
        }
        let used = !self.in_palette;
        if self.patterns.use_defined(name, used) {
            return Ok(());
        }
        // Art that didn't fit is written again only when it may fit now.
        let short = self.short_patterns.get(name).copied();
        if self.still_short(short) {
            return Err(super::PATTERNS);
        }
        #[cfg(test)]
        TILES_WRITTEN.set(TILES_WRITTEN.get() + 1);
        // The reader scales the layers of a large canvas, not the definitions.
        let doc = self.symbol_doc;
        // The tile's box is an object of the definition ([`Self::take_objects`]).
        let (before, bound, assets) = (self.charges(), self.bound.len(), self.asset_order.len());
        let Some(def) = doc.pattern(name) else { return Err(super::PATTERNS) };
        let period = self.tile_form(name).is_some_and(|(form, _)| form == TileForm::Period);
        // Checked before the art of a period is gathered, which takes long for a large pattern.
        // A tile without area as written has none to show, though its period has.
        if period && !(has_area(written_tile(def.tile)) && tile_reads(def.swatch_bounds())) {
            return Err(super::PATTERN_UNDEFINED);
        }
        let fold = if period { Fold::of(def, doc) } else { None };
        let cell = fold.as_ref().map_or(def.tile, |fold| fold.cell);
        if !tile_reads(cell) {
            return Err(super::PATTERN_UNDEFINED);
        }
        // The anchors of the copies of its art in one period, which count as copies made.
        let repeated = fold.as_ref().and_then(|fold| fold.repeated_anchors(def));
        if repeated.is_some_and(|anchors| !self.take_made(anchors)) {
            let short = self.shortfall(before, short);
            self.short_patterns.insert(name.to_string(), short);
            return Err(super::PATTERNS);
        }
        let page_doc = std::mem::replace(&mut self.doc, doc);
        let folded = fold.as_ref().map(|fold| self.folded_art(def, fold));
        self.doc = page_doc;
        // A pattern is a separate global resource, even when first discovered in symbol art.
        // Charge its objects outside the symbol-art budget and isolate parent dictionaries.
        let in_symbol = std::mem::take(&mut self.in_symbol);
        if !self.take_objects(1) {
            let short = self.shortfall(before, short);
            self.short_patterns.insert(name.to_string(), short);
            self.in_symbol = in_symbol;
            return Err(super::PATTERNS);
        }
        #[cfg(test)]
        super::DEFINITIONS_WRITTEN.with(|c| c.set(c.get() + 1));
        self.defining.push(name.to_string());
        // The art is written in the pattern's space, y up, from the state a definition starts in.
        let saved = (
            std::mem::take(&mut self.body),
            (self.to_art, self.grad_space, self.canvas),
            self.state.take(),
            self.gs.replace(Xy::OPAQUE),
            (self.clip.take(), std::mem::take(&mut self.shown)),
            // The tile takes no part in a knockout group around the object it paints.
            (self.block_end, std::mem::take(&mut self.knocks_out)),
            // The tile's masks' objects are written with their art styles, those of no other art.
            (std::mem::replace(&mut self.styled, self.pattern_styled.get(name).cloned().unwrap_or_default()), self.mask_level.take()),
            (in_symbol, self.root_entries.take(), self.instance_entries.take(), self.block_start),
            // Type in the tile isn't that of an envelope whose contents first use the pattern, nor is it
            // the object painted with it.
            (self.tile_level.replace(self.hidden + 1), self.contents_level.take(), std::mem::take(&mut self.typed), self.outlined),
        );
        let (texts, typed) = (self.texts.written(), self.typed_definitions);
        // `Bg` places a gradient in a pattern's tile as on the canvas, mirrored top to bottom: its
        // placement is worked out in the tile's space turned y up.
        (self.to_art, self.grad_space, self.canvas, self.block_end) = (Affine::FLIP_Y, self.tile_grad_space, Affine::FLIP_Y, usize::MAX);
        // The tile's box first, unpainted and marked as the box: the tile is that box.
        self.state(false, false);
        self.line("0 XR");
        if let Some(sp) = craft_geom::shapes::rectangle(cell).subpaths.first() {
            crate::ai_ops::subpath(&mut self.body, self.to_art, sp);
        }
        self.line("n\n%_/ArtDictionary :\n%_1 /Bool (AIPattern_Editor_Backing_Tile_Rect) ,\n%_;\n%_");
        // The definition serves every use, so it is written as for one on the page: not as deep as the art
        // that first uses it, nor as part of the art drawn for an object, of a tile's opacity mask, of a
        // masked layer or of a symbol's instance.
        let place = (
            std::mem::replace(&mut self.nest, 1),
            std::mem::replace(&mut self.pattern_depth, 1),
            std::mem::take(&mut self.drawn),
            std::mem::take(&mut self.pattern_mask_art),
            (self.sublayers_grouped.take(), self.instance_nest.take()),
        );
        self.hidden += 1;
        // The tile's effects are its own, not those of a drawn look that first uses it, and it isn't a
        // copy, whatever copy of art first uses it. One period that repeats the art holds copies of it.
        let used_in = (std::mem::take(&mut self.in_look), std::mem::replace(&mut self.copied, u32::from(repeated.is_some())));
        let rebound = self.on_path.rebound;
        let flat = std::mem::replace(&mut self.flat_gradients, true);
        let page_doc = std::mem::replace(&mut self.doc, doc);
        // A tile is read back on its own, not inside the object that uses it. The reader may put its
        // art in a clipping group.
        let (depth, marks) = (std::mem::replace(&mut self.depth, 1), std::mem::take(&mut self.brush_marks));
        for a in folded.as_ref().unwrap_or(&def.art) {
            self.node(a);
        }
        (self.depth, self.brush_marks) = (depth, marks);
        self.doc = page_doc;
        self.flat_gradients = flat;
        (self.in_look, self.copied) = used_in;
        self.on_path.rebound = rebound;
        self.hidden -= 1;
        (self.nest, self.pattern_depth, self.drawn, self.pattern_mask_art, (self.sublayers_grouped, self.instance_nest)) = place;
        let art;
        (
            art,
            (self.to_art, self.grad_space, self.canvas),
            self.state,
            self.gs,
            (self.clip, self.shown),
            (self.block_end, self.knocks_out),
            (self.styled, self.mask_level),
            (self.in_symbol, self.root_entries, self.instance_entries, self.block_start),
            (self.tile_level, self.contents_level, self.typed, self.outlined),
        ) = saved;
        let art = std::mem::replace(&mut self.body, art);
        self.defining.pop();
        if self.left_out_since(before) {
            self.give_back(before, &art);
            self.bound.truncate(bound);
            self.assets_back(assets);
            self.texts_back(texts, typed);
            if self.left_out_objects() > before.left_out - before.left_out_anchors {
                self.patterns.past_limit.insert(name.to_string(), before.objects);
            }
            let short = self.shortfall(before, short);
            self.short_patterns.insert(name.to_string(), short);
            return Err(super::PATTERNS);
        }
        self.keep_since(before);
        self.typed_definitions += usize::from(self.texts.added_since(texts));
        self.patterns.sizes.insert(name.to_string(), self.objects - before.objects);
        if folded.is_some() {
            self.warn(super::PATTERN_FOLDED);
            self.lost_folded_styles(name);
        }
        let whole = self.symbols_left_out == before.symbols_left_out;
        let tile = written_tile(cell);
        // A long name is cut, and numbered when another pattern, a swatch or a gradient definition
        // has the cut name; a name the document gives another pattern stays that pattern's.
        let (patterns, gradients) = (&self.patterns, &self.gradients);
        // A graph design's definition is a pattern's too.
        let design = |w: &str| doc.graph_designs.iter().any(|d| d.name == w);
        let written = written_name(name, |w| {
            patterns.has_written(w) || gradients.has_name(w) || doc.pattern(w).is_some() || doc.swatch(w).is_some() || design(w)
        });
        let quoted = ps::bytes(written.as_bytes());
        let mut text = format!("%AI3_BeginPattern: {quoted}\n{quoted} ");
        ps::push_nums(&mut text, &[tile.x0, tile.y0, tile.x1, tile.y1]);
        text.pop();
        text.push('\n');
        super::hide(&art, &mut text);
        text.push_str("E\n%AI3_EndPattern\n");
        self.patterns.push(PatternOut { name: name.to_string(), written, text, tile, used, whole });
        Ok(())
    }

    /// Whether a graph series can read its pattern at `xf`. Definitions used by art come first,
    /// with any dependencies before the patterns that use them. Graph designs and palette-only
    /// patterns follow ([`Self::definitions`]).
    pub(super) fn graph_pattern_placed(&self, name: &str, xf: Affine) -> bool {
        self.patterns
            .list
            .iter()
            .filter(|p| p.used)
            .take(crate::import::MAX_PATTERNS)
            .find(|p| p.name == name)
            .is_some_and(|p| written_placement(xf, self.to_art, p.tile.height()).is_some())
    }

    /// Set the fill (or with `stroke`, the stroke) to pattern `name` placed by `xf` (the pattern's
    /// space → the document), as [`Self::pattern_line`] writes it. A pattern that can't be painted
    /// with paints mid gray, with a warning.
    pub(super) fn pattern_paint(&mut self, name: &str, xf: Affine, stroke: bool) {
        match self.pattern_line(name, xf, stroke) {
            Ok(line) => {
                // Indirect pattern paint (for example in brush art) also prevents a live symbol
                // instance: the canvas keeps its pattern phase fixed when placing that instance.
                self.wrote_pattern = true;
                self.body.push_str(&line);
            }
            Err(warning) => {
                self.warn(warning);
                self.plain_color(Color::gray(0.5), stroke);
            }
        }
    }

    /// The line that sets the fill (or with `stroke`, the stroke) to pattern `name` placed by `xf`
    /// (the pattern's space → the document), once its definition is written:
    /// `(name) 0 0 1 1 0 0 0 0 0 [matrix] p` (`P` for the stroke; the name its definition is written
    /// under). The warning to give when the pattern can't be defined or placed.
    pub(super) fn pattern_line(&mut self, name: &str, xf: Affine, stroke: bool) -> Result<String, &'static str> {
        self.define_pattern(name)?;
        let m = self.pattern_matrix(name, xf).ok_or(super::PATTERN_PLACEMENT)?;
        Ok(ai_ops::pattern_paint(self.patterns.written_name(name).unwrap_or(name), m, stroke))
    }

    /// The matrix of pattern `name` placed by `xf` ([`Self::pattern_line`]), from the pattern's space
    /// (y up, the lower left corner of its definition's box its origin) to the art's. `None` for a
    /// pattern that no definition holds, and for a matrix that is not finite, or that writing it makes
    /// flat. One that is flat already is written: the pattern paints nothing.
    /// The reader takes the box's height from the definition's header, so the height as written places
    /// it. Before the definition is written, the height its box will have takes its place.
    pub(super) fn pattern_matrix(&self, name: &str, xf: Affine) -> Option<Affine> {
        let h = self.patterns.tile(name).or_else(|| self.pattern_cell(name))?.height();
        // Keep a definition's reference readable after serialization; a rounded-flat paint must not
        // make the reader discard the entire symbol that contains it.
        written_placement(xf, self.to_art, h)
    }

    /// The box of pattern `name`'s definition as its header holds it ([`written_tile`]): its tile or one
    /// period of its tiling ([`Self::tile_form`]).
    fn pattern_cell(&self, name: &str) -> Option<Rect> {
        let def = self.symbol_doc.pattern(name)?;
        let (form, _) = self.tile_form(name)?;
        Some(written_tile(match form {
            TileForm::Tile => def.tile,
            TileForm::Period => def.swatch_bounds(),
        }))
    }

    /// Can the patterns of `ap`'s fills and strokes paint those of an art style: each can be defined
    /// ([`Self::pattern_writable`]) and placed ([`Self::pattern_matrix`], not flat), and the definitions fit
    /// ([`PatternDefs::fit`]), none having fallen short with no more room now ([`Self::stays_short`])?
    /// Defines nothing.
    pub(super) fn style_patterns_fit(&self, ap: &vectorcraft_doc::Appearance) -> bool {
        let mut names = BTreeSet::new();
        for item in &ap.items {
            if let Paint::Pattern { pattern, xf } = item.paint() {
                if !self.pattern_writable(pattern) || !self.pattern_matrix(pattern, *xf).is_some_and(written_inverts) {
                    return false;
                }
                names.insert(pattern.as_str());
            }
        }
        let short = |name: &&str| self.patterns.find(name).is_none() && self.short_patterns.get(*name).is_some_and(|short| self.stays_short(*short));
        !names.iter().any(short) && self.patterns.fit(&names, self.objects, self.max_objects)
    }

    /// The patterns that the fills and strokes of `ap` paint with, as an art style names them, for the
    /// reader's check of the style.
    pub(super) fn style_patterns(&self, ap: &vectorcraft_doc::Appearance) -> StylePatterns {
        let mut out = StylePatterns { names: HashMap::new(), tiles: HashMap::new(), space: self.to_art.inverse() };
        for item in &ap.items {
            if let Paint::Pattern { pattern, .. } = item.paint()
                && let Some(cell) = self.pattern_cell(pattern)
                && let Some(written) = self.patterns.written_name(pattern)
            {
                out.names.insert(pattern.clone(), written.to_owned());
                out.tiles.insert(written.to_owned(), cell);
            }
        }
        out
    }

    /// The definitions, in the setup before the palette: the gradients the art uses (`n Bn`, then
    /// each), those only the palette uses between `%AI5_Begin_NonPrinting`, `Np` and
    /// `%AI5_End_NonPrinting--`, then the patterns in the same way (a pattern after those its art
    /// uses). The graph designs graphs use come after the patterns the art uses.
    pub(in crate::ai_editing) fn definitions(&mut self, s: &mut String) {
        let defs = std::mem::take(&mut self.gradients);
        let (used, unused) = defs.written();
        let _ = writeln!(s, "{} Bn", used.len());
        for d in &used {
            self.gradient_def(s, d);
        }
        if !unused.is_empty() {
            let _ = writeln!(s, "%AI5_Begin_NonPrinting\nNp\n{} Bn", unused.len());
            for d in &unused {
                self.gradient_def(s, d);
            }
            s.push_str("%AI5_End_NonPrinting--\n");
        }
        self.gradients = defs;
        for p in self.patterns.list.iter().filter(|p| p.used) {
            s.push_str(&p.text);
        }
        for text in self.design_definitions.values() {
            s.push_str(text);
        }
        if self.patterns.list.iter().any(|p| !p.used) {
            s.push_str("%AI5_Begin_NonPrinting\nNp\n");
            for p in self.patterns.list.iter().filter(|p| !p.used) {
                s.push_str(&p.text);
            }
            s.push_str("%AI5_End_NonPrinting--\n");
        }
    }

    /// The instance of a gradient `g` without a placement of its own, at `angle` degrees, naming its
    /// definition ([`unplaced_gradient`]; the swatch `swatch` names, when it holds the same
    /// gradient): `Bb` for a fill or `1 Bb` for a stroke, a radial gradient's `0 0 0 0 Bh`, `2 (name) 0 0 angle 1 1 0 0 1 0 0 1 Bg`,
    /// `0 BB`. `None` when the data can't hold it as a gradient.
    pub(super) fn unplaced_instance(&mut self, g: &Gradient, angle: f64, swatch: Option<&str>, stroke: bool) -> Option<String> {
        let held = unplaced_gradient(g, self.doc)?;
        if !g.method.is_classic() {
            self.warn_curve(g);
        }
        if g.is_spread() {
            self.warn(SPREAD);
        }
        // Stops that mix a spot ink with process inks are in process colors.
        let held = self.without_mixed_inks(&held).unwrap_or(held);
        let name = self.define_gradient(&held, swatch);
        let focal = if written_radial(g.kind) { "0 0 0 0 Bh\n" } else { "" };
        let begin = if stroke { "1 Bb" } else { "Bb" };
        Some(format!("{begin}\n{focal}2 {} 0 0 {} 1 1 0 0 1 0 0 1 Bg\n0 BB\n", ps::bytes(name.as_bytes()), ai_ops::precise(angle)))
    }

    /// A gradient swatch's or pattern swatch's paint in the palette: a gradient's instance
    /// ([`Self::unplaced_instance`]) at 0 degrees, as a gradient swatch has no placement; a pattern's
    /// `(name) 0 0 1 1 0 0 0 0 0 [matrix] p`, the matrix being the swatch's own placement of the
    /// pattern in the pattern's space (y up, the tile's lower left corner its origin), the identity
    /// for a swatch that doesn't move, turn or scale it. False for other paint, and for paint that
    /// can't be written.
    pub(super) fn swatch_paint(&mut self, s: &mut String, sw: &vectorcraft_color::swatch::Swatch) -> bool {
        match &sw.paint {
            Paint::Gradient(g) => {
                let instance = self.unplaced_instance(&g.gradient, 0.0, Some(&sw.name), false);
                s.push_str(instance.as_deref().unwrap_or_default());
                instance.is_some()
            }
            Paint::Pattern { pattern, xf } if self.define_pattern(pattern).is_ok() => {
                let flip = tile_flip(self.patterns.tile(pattern).map_or(0.0, |t| t.height()));
                let mut placed = flip * *xf * flip;
                if !written_inverts(placed) {
                    self.warn(SWATCH_PLACEMENT);
                    placed = Affine::IDENTITY;
                }
                s.push_str(&ai_ops::pattern_paint(self.patterns.written_name(pattern).unwrap_or(pattern), placed, false));
                true
            }
            _ => false,
        }
    }
}

/// Where `Bg` places a gradient: its `x y angle length` operands, its matrix, and a radial
/// gradient's focal point as `Bh`'s angle and fraction ([`placement`]).
struct Placement {
    bg: [f64; 4],
    transform: Affine,
    focal: (f64, f64),
}

impl Placement {
    /// The gradient's place on the path before it is moved: `0 0 0 1`, the identity.
    const UNMOVED: Placement = Placement { bg: [0.0, 0.0, 0.0, 1.0], transform: Affine::IDENTITY, focal: (0.0, 0.0) };
}

/// The `Bg` operands that place gradient `geom` (`radial` or linear) on `path`, both in the canvas's
/// space (y down; `canvas` takes the document there; in a pattern's tile, the tile's space turned y
/// up). `Bg` places a gradient in the space its matrix takes to the canvas's, on the path as it lies
/// there:
///
/// - a linear one's ramp runs at `angle` degrees (counterclockwise, y up) from `x` times the path's
///   extent along that angle past where the path starts along it, `length` times that extent long
///   (`y` doesn't move it);
/// - a radial one's center lies `x` times the width and `y` times the height (y down) of the path's
///   bounds from their center, and its radius is `length` times √((dx² + dy²) / 2), `dx` and `dy` the
///   center's distances to the right side and to the bottom of the bounds, whether or not those are
///   the nearer sides; its focal point lies at `Bh`'s angle (y up), its distance from the center a
///   fraction of the radius.
///
/// A linear gradient is written with the identity, a radial one with the matrix that takes the
/// unit circle onto its extent ellipse at the origin (so that its circle there is the unit circle).
/// [`Placement::UNMOVED`] when the path has no extent along the gradient or the gradient has none, with the focal point
/// of a radial one, which doesn't depend on the path's extent.
fn placement(geom: &GradientGeom, radial: bool, path: &BezPath, canvas: Affine) -> Placement {
    let s = canvas * geom.start;
    let u = canvas * geom.end - s;
    if !radial {
        let turn = Affine::rotate(-u.atan2());
        let along = (turn * path.clone()).bounding_box();
        let extent = along.width();
        if !(extent > 1e-9 && extent.is_finite() && u.hypot() > 1e-9) {
            return Placement::UNMOVED;
        }
        let bg = [((turn * s).x - along.x0) / extent, 0.0, (-u.y).atan2(u.x).to_degrees(), u.hypot() / extent];
        return Placement { bg, ..Placement::UNMOVED };
    }
    // The unit circle's image: `u` along the vector, `v` across it (the aspect ratio), turning the same way.
    let across = geom.end - geom.start;
    let mut v = canvas * (geom.start + Vec2::new(-across.y, across.x) * geom.aspect) - s;
    if u.cross(v) < 0.0 {
        v = -v;
    }
    let m = Affine::new([u.x, u.y, v.x, v.y, 0.0, 0.0]);
    let det = m.determinant().abs();
    if det.is_nan() || det <= 1e-12 {
        return Placement::UNMOVED;
    }
    let back = m.inverse();
    let b = (back * path.clone()).bounding_box();
    let c = back * s;
    let (dx, dy) = (b.x1 - c.x, b.y1 - c.y);
    let unit = ((dx * dx + dy * dy) / 2.0).sqrt();
    let off = geom.focal.map_or(Vec2::ZERO, |f| back * (canvas * f) - c);
    let focal = if off.hypot() > 1e-9 { ((-off.y).atan2(off.x).to_degrees(), off.hypot()) } else { (0.0, 0.0) };
    if !(b.width() > 1e-9 && b.height() > 1e-9 && unit > 1e-9 && unit.is_finite()) {
        return Placement { focal, ..Placement::UNMOVED };
    }
    let bg = [(c.x - b.center().x) / b.width(), (c.y - b.center().y) / b.height(), 0.0, 1.0 / unit];
    Placement { bg, transform: m, focal }
}

/// How deep the tiles of pattern `name` of `doc` and those of the patterns in its art nest, the
/// symbols, brushes and placed documents its art uses included: at most one past
/// [`MAX_TILE_DEPTH`], also for a pattern that holds itself.
pub(super) fn tile_levels(doc: &Document, name: &str) -> u32 {
    #[derive(Clone, PartialEq, Eq, Hash)]
    enum Used {
        Pattern(String),
        Symbol(String),
        Brush(String),
    }
    fn paint(p: &Paint, used: &mut Vec<Used>) {
        if let Paint::Pattern { pattern, .. } = p {
            used.push(Used::Pattern(pattern.clone()));
        }
    }
    fn items(items: &[AppearanceItem], used: &mut Vec<Used>) {
        for i in items {
            paint(i.paint(), used);
            if let AppearanceItem::Stroke(StrokeLayer { brush: Some(brush), .. }) = i {
                used.push(Used::Brush(brush.clone()));
            }
        }
    }
    fn uses(doc: &Document, art: &Node, used: &mut Vec<Used>) {
        vectorcraft_doc::swatches::walk_with_masks(art, &mut |n| {
            items(&n.appearance.items, used);
            match &n.kind {
                NodeKind::Text(t) => {
                    items(t.type_path_paint.as_deref().map_or(&[][..], |a| a.items.as_slice()), used);
                    for r in &t.runs {
                        paint(&r.style.fill, used);
                        paint(&r.style.stroke, used);
                        used.extend(r.inline.as_ref().map(|art| Used::Symbol(art.symbol.clone())));
                    }
                }
                NodeKind::SymbolInstance { symbol, .. } => {
                    used.push(Used::Symbol(symbol.clone()));
                    // The instance can paint its symbol's art with patterns of its own.
                    for o in &n.extras().symbol_overrides {
                        o.fill.iter().chain(&o.stroke).for_each(|p| paint(p, used));
                    }
                }
                NodeKind::PlacedDocument(p) => p.art_in(n, Some(doc)).iter().for_each(|shown| uses(doc, shown, used)),
                _ => {}
            }
        });
    }
    let brushes = OnceCell::new();
    let mut levels = 0;
    let mut seen = HashSet::new();
    let mut todo = vec![(Used::Pattern(name.to_string()), 0)];
    while let Some((next, mut depth)) = todo.pop() {
        if matches!(next, Used::Pattern(_)) {
            depth += 1;
            levels = levels.max(depth);
            if depth > MAX_TILE_DEPTH {
                return depth;
            }
        }
        if !seen.insert((next.clone(), depth)) {
            continue;
        }
        let mut used = vec![];
        match &next {
            Used::Pattern(name) => doc.pattern(name).into_iter().flat_map(|d| &d.art).for_each(|a| uses(doc, a, &mut used)),
            Used::Symbol(name) => doc.symbols.iter().filter(|s| &s.name == name).for_each(|s| uses(doc, &s.art, &mut used)),
            Used::Brush(name) => {
                let brushes: &Vec<vectorcraft_brush::Brush> = brushes.get_or_init(|| vectorcraft_brush::library(doc));
                brushes.iter().filter(|b| &b.name == name).flat_map(|b| b.art()).for_each(|a| uses(doc, a, &mut used));
            }
        }
        todo.extend(used.into_iter().map(|u| (u, depth)));
    }
    levels
}

/// The most objects of symbol and brush art, including opacity mask art, placed to see whether a pattern's art is within its tile.
pub(in crate::ai_editing) const MAX_TILE_CHECKS: u64 = 20_000;

/// Copying this many objects of brush art for the pieces of a tile's strokes, those the pieces leave
/// out included, ends the check of the tile.
const MAX_TILE_COPIED: usize = 200_000;

/// Pieces with this many anchors, those of the masks of instances they leave out included, together with
/// the mesh points and bytes of type copied for them ([`PieceRoom::points`]), end the check of a tile.
/// One stroke of a scatter or pattern brush stops at 2,000,000 anchors.
const MAX_TILE_POINTS: usize = 5_000_000;

/// The room a check starts with: [`MAX_TILE_CHECKS`], [`MAX_TILE_COPIED`] and [`MAX_TILE_POINTS`].
fn tile_check_room() -> PieceRoom {
    #[cfg(test)]
    let (objects, (copied, points)) = (TILE_CHECK_LIMIT.get(), TILE_COPY_LIMITS.get());
    #[cfg(not(test))]
    let (objects, (copied, points)) = (MAX_TILE_CHECKS, (MAX_TILE_COPIED, MAX_TILE_POINTS));
    PieceRoom { objects: usize::try_from(objects).unwrap_or(usize::MAX), copied, points }
}

/// Do `def`'s tiles make a grid, with its art (something) within the tile, symbol instances and
/// brushed strokes measured by the art of `doc` they show? Art past the tile would be cut off at
/// the tile's edge. False too for a tile whose instances and brushed strokes together place more
/// than [`MAX_TILE_CHECKS`] objects, or whose brushes with art of their own reach [`MAX_TILE_COPIED`]
/// or [`MAX_TILE_POINTS`], and for one that has no width or height as written. No more pieces of such
/// a brush are made than show it.
fn tile_holds_art(def: &PatternDef, doc: &Document) -> bool {
    let (t, written) = (def.tile, written_tile(def.tile));
    let sized = |t: Rect| t.width() > 0.0 && t.height() > 0.0;
    let tile_ok = [t.x0, t.y0, t.x1, t.y1].iter().all(|v| v.is_finite()) && sized(t) && sized(written);
    if !tile_ok || def.tile_type != TileType::Grid {
        return false;
    }
    art_within(&def.art, t, doc)
}

/// Is `art`, a pattern's, something and within `tile`, measured as [`tile_holds_art`] says?
pub(super) fn art_within(art: &[Arc<Node>], tile: Rect, doc: &Document) -> bool {
    let symbols = doc.symbol_boxes();
    let symbol_brushes = doc.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach);
    let check = TileCheck {
        doc,
        symbols: &symbols,
        symbol_brushes: &symbol_brushes,
        room: tile.inflate(1e-6, 1e-6),
        brushes: OnceCell::new(),
        known: RefCell::default(),
    };
    let mut left = tile_check_room();
    art.iter().any(|n| n.visual_bounds_with(&symbols).is_some()) && art.iter().all(|n| check.holds(n, &mut left, 0))
}

/// What [`art_within`] measures a pattern's art with: the document, its symbols' boxes with
/// and without brush art, and the tile, with the brush library read on demand.
struct TileCheck<'a, 'b> {
    doc: &'a Document,
    symbols: &'b SymbolBoxes<'a>,
    symbol_brushes: &'b SymbolBoxes<'a>,
    room: Rect,
    brushes: OnceCell<Vec<vectorcraft_brush::Brush>>,
    /// Which symbols and patterns draw brushed strokes, so that a check looks at each once.
    known: RefCell<vectorcraft_brush::Known>,
}

impl TileCheck<'_, '_> {
    /// Is what `n` draws within the tile, including hidden objects when shown? `left` is how many
    /// more objects of symbol and brush art may be placed, and how much brush art may be copied for
    /// them. `nest` is how many symbols and brushes `n` is in. Live art other than symbol instances,
    /// and a group with brushed strokes of its own, count as reaching as far as their brush art can
    /// ([`vectorcraft_brush::reach_within`]). Live art also accounts for brush art in nested symbols
    /// and is rejected if a stroke override could add paint beyond the measured bounds.
    fn holds(&self, n: &Node, left: &mut PieceRoom, nest: u32) -> bool {
        let Some(b) = n.visual_bounds_with(self.symbols) else { return true };
        let fits = |o: f64| b.x0 - o >= self.room.x0 && b.y0 - o >= self.room.y0 && b.x1 + o <= self.room.x1 && b.y1 + o <= self.room.y1;
        match &n.kind {
            NodeKind::Group { children, clip } | NodeKind::Layer { children, clip, .. } => {
                // The clip keeps the other members within the clipping path.
                let drawn = match vectorcraft_doc::clipping_path_in(children) {
                    Some(k) if *clip => &children[k..=k],
                    _ => &children[..],
                };
                // test-lint: allow brush-reach the editing data holds brush art without its live effects
                fits(vectorcraft_brush::reach(self.symbols, n)) && drawn.iter().filter(|c| !c.is_guide()).all(|c| self.holds(c, left, nest))
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let Some(sym) = self.doc.symbols.iter().find(|s| &s.name == symbol) else { return fits(0.0) };
                let mut take = |count: u64| {
                    let rest = usize::try_from(count).ok().and_then(|count| left.objects.checked_sub(count));
                    rest.map(|rest| left.objects = rest).is_some()
                };
                if !fits(0.0) || nest >= MAX_NEST || !take(sym.art.count_with_masks() as u64) {
                    return false;
                }
                let shown = vectorcraft_brush::instance_art(&sym.art, n);
                let placed = self.doc.place_symbol_art_reserving(symbol, &shown, *xf, &mut take);
                placed.is_some_and(|art| self.holds(&art, left, nest + 1))
            }
            NodeKind::Path { .. } | NodeKind::Compound { .. } => {
                if !fits(0.0) {
                    return false;
                }
                let mut strokes = n.appearance.painted_strokes().filter_map(|st| Some((st, st.brush.as_deref()?))).peekable();
                if nest >= MAX_NEST || strokes.peek().is_none() {
                    return true;
                }
                let Some(bp) = vectorcraft_brush::node_bezpath(n) else { return true };
                let brushes = self.brushes.get_or_init(|| vectorcraft_brush::library(self.doc));
                strokes.all(|(st, name)| {
                    let Some(brush) = brushes.iter().find(|b| b.name == name) else { return true };
                    // One object more than fits tells pieces that just fit from those that don't.
                    let mut room = PieceRoom { objects: left.objects.saturating_add(1), ..*left };
                    let pieces = vectorcraft_brush::stroke_pieces_within_objects(self.doc, brush, &bp, st, &mut room, &mut self.known.borrow_mut());
                    #[cfg(test)]
                    PIECES_CHECKED.with(|c| c.set(c.get() + pieces.len()));
                    if room.spent() {
                        return false;
                    }
                    // The outlines a brush without art of its own makes aren't taken off `room`.
                    let Some(objects) = left.objects.checked_sub(pieces.iter().map(Node::count_with_masks).sum()) else { return false };
                    *left = PieceRoom { objects, ..room };
                    pieces.iter().all(|p| self.holds(p, left, nest + 1))
                })
            }
            _ => {
                // test-lint: allow brush-reach the editing data holds brush art without its live effects
                if !fits(vectorcraft_brush::reach_within(self.symbols, n))
                    || !n.visual_bounds_with(self.symbol_brushes).is_some_and(|b| self.room.contains_rect(b))
                {
                    return false;
                }
                // Symbol brush padding measures definition strokes; overrides can paint additional
                // strokes. Reject those conservatively, including overrides inside definitions.
                let mut pending = vec![n];
                let mut seen = HashSet::new();
                while let Some(part) = pending.pop() {
                    if let NodeKind::SymbolInstance { symbol, .. } = &part.kind {
                        if part.extras().symbol_overrides.iter().any(|o| o.stroke.as_ref().is_some_and(|p| !p.is_none())) {
                            return false;
                        }
                        if seen.insert(symbol)
                            && let Some(sym) = self.doc.symbols.iter().find(|s| &s.name == symbol)
                        {
                            pending.push(&sym.art);
                        }
                    }
                    if let Some(children) = part.children() {
                        pending.extend(children.iter().map(|c| c.as_ref()));
                    }
                }
                true
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{PathData, SubPath, shapes};
    use vectorcraft_doc::{Appearance, NodeId, OpacityMask, RepeatSpec, Symbol};

    use super::*;

    fn two(a: f32, b: Color) -> Gradient {
        Gradient::new(GradientKind::Linear, vec![GradientStop::new(a, Color::rgb(0.2, 0.4, 0.6)), GradientStop::new(1.0, b)])
    }

    fn def(name: &str, gradient: Gradient, swatch: bool) -> GradientDef {
        GradientDef { name: name.into(), gradient, swatch, used: true }
    }

    /// The same gradients have the same key, a zero of either sign included.
    #[test]
    fn a_zero_of_either_sign_gives_the_same_key() {
        assert_eq!(gradient_key(&two(0.0, Color::BLACK)), gradient_key(&two(-0.0, Color::BLACK)));
        assert_eq!(two(0.0, Color::BLACK), two(-0.0, Color::BLACK));
        assert_ne!(gradient_key(&two(0.0, Color::BLACK)), gradient_key(&two(0.0, Color::WHITE)));
    }

    /// Definitions whose gradients share a key are told apart by their gradients, the first of the
    /// same gradient found; a gradient that isn't equal to itself is found in none.
    #[test]
    fn definitions_that_share_a_key_are_told_apart() {
        let (black, white) = (two(0.0, Color::BLACK), two(0.0, Color::WHITE));
        let mut defs = GradientDefs::default();
        defs.push(def("Gradient", white.clone(), false));
        defs.push(def("Gradient 2", black.clone(), false));
        defs.push(def("Gradient 3", black.clone(), false));
        // Every definition under the black gradient's key, as if the keys of both were the same.
        defs.ramps = HashMap::from([(gradient_key(&black), vec![0, 1, 2])]);
        assert_eq!(defs.find(&black, None), Some(1));
        assert_eq!(defs.find(&white, None), None);
        defs.ramps.insert(gradient_key(&white), vec![0, 1, 2]);
        assert_eq!(defs.find(&white, None), Some(0));
        let nan = two(f32::NAN, Color::BLACK);
        defs.push(def("Gradient 4", nan.clone(), false));
        assert_eq!(defs.find(&nan, None), None);
    }

    /// A swatch's definition is found by the swatch's name and gradient; a definition that no
    /// swatch names, for the same gradient without the name or with another.
    #[test]
    fn a_swatch_definition_is_found_by_its_name_and_gradient() {
        let (black, white) = (two(0.0, Color::BLACK), two(0.0, Color::WHITE));
        let mut defs = GradientDefs::default();
        defs.push(def("Ramp", black.clone(), true));
        assert_eq!(defs.find(&black, Some("Ramp")), Some(0));
        assert_eq!(defs.find(&black, None), None);
        assert_eq!(defs.find(&white, Some("Ramp")), None);
        defs.push(def("Gradient", black.clone(), false));
        defs.push(def("Gradient 2", white.clone(), false));
        assert_eq!(defs.find(&black, Some("Ramp")), Some(0));
        assert_eq!(defs.find(&black, None), Some(1));
        assert_eq!(defs.find(&white, Some("Ramp")), Some(2));
        assert_eq!(defs.find(&black, Some("Other")), Some(1));
    }

    /// Definitions removed leave their names free and are no longer found; those kept still are.
    #[test]
    fn removed_definitions_free_their_names() {
        let (black, white) = (two(0.0, Color::BLACK), two(0.0, Color::WHITE));
        let mut defs = GradientDefs::default();
        defs.push(def("Ramp", white.clone(), true));
        defs.push(def("Gradient", black.clone(), false));
        defs.push(def("Gradient 2", white.clone(), false));
        defs.push(def("Gradient 3", black.clone(), false));
        defs.truncate(2, 0);
        assert!(defs.has_name("Ramp") && defs.has_name("Gradient"));
        assert!(!defs.has_name("Gradient 2") && !defs.has_name("Gradient 3"));
        assert_eq!(defs.find(&black, None), Some(1));
        assert_eq!(defs.find(&white, None), None);
        assert_eq!(defs.ramps.values().map(Vec::len).sum::<usize>(), 1);
        defs.push(def("Gradient 2", white.clone(), false));
        assert_eq!(defs.find(&white, None), Some(2));
        defs.truncate(0, 0);
        assert!(defs.list.is_empty() && defs.names.is_empty() && defs.ramps.is_empty());
    }

    /// Going back to a mark, the definitions first used since are unused again, and those used before
    /// it stay used when they are used again after it.
    #[test]
    fn definitions_used_since_a_mark_are_unused_again() {
        let mut defs = GradientDefs::default();
        for name in ["Ramp", "Sky", "Sea"] {
            defs.push(GradientDef { used: false, ..def(name, two(0.0, Color::BLACK), true) });
        }
        let uses = |defs: &GradientDefs| defs.list.iter().map(|d| d.used).collect::<Vec<_>>();
        assert_eq!(defs.name_at(1, true).as_deref(), Some("Sky"));
        assert_eq!(defs.name_at(0, false).as_deref(), Some("Ramp"));
        let (len, used) = (defs.list.len(), defs.used.len());
        for i in [1, 2, 2] {
            defs.name_at(i, true);
        }
        defs.push(GradientDef { used: true, ..def("Gradient", two(0.0, Color::WHITE), false) });
        assert_eq!(uses(&defs), [false, true, true, true]);
        defs.truncate(len, used);
        assert_eq!(uses(&defs), [false, true, false]);
        assert_eq!(defs.name_at(3, true), None);
    }

    /// A held definition is written only once something uses it: the art, a later object with the same
    /// gradient, or the palette. One that was there before is written either way, and a removed one's
    /// place isn't held for the next definition there.
    #[test]
    fn held_definitions_are_written_when_something_uses_them() {
        let names = |defs: &GradientDefs| {
            let (used, unused) = defs.written();
            [used, unused].map(|list| list.iter().map(|d| d.name.clone()).collect::<Vec<_>>())
        };
        let mut defs = GradientDefs::default();
        defs.push(GradientDef { used: false, ..def("Ramp", two(0.0, Color::BLACK), true) });
        defs.name_at(0, true);
        for name in ["Gradient", "Gradient 2", "Gradient 3"] {
            defs.push(def(name, two(0.0, Color::WHITE), false));
        }
        assert_eq!(defs.hold(1, 0), [0, 1, 2, 3]);
        assert_eq!(names(&defs), [vec![], vec!["Ramp"]]);
        defs.name_at(1, true);
        defs.name_at(2, false);
        assert_eq!(names(&defs), [vec!["Gradient"], vec!["Ramp", "Gradient 2"]]);
        defs.truncate(3, 1);
        defs.push(GradientDef { used: false, ..def("Gradient 3", two(0.0, Color::WHITE), false) });
        assert_eq!(names(&defs), [vec!["Gradient"], vec!["Ramp", "Gradient 2", "Gradient 3"]]);
    }

    /// A group with a brushed stroke of its own stays within the tile only when the room its brush
    /// takes does: the 100 pt it has to each side hold a 3 pt nib, and not a 300 pt one.
    #[test]
    fn a_tile_holds_a_group_only_when_the_room_for_its_brush_fits() {
        for (size, holds) in [(3.0, true), (300.0, false)] {
            let mut d = Document::new(200.0, 200.0);
            let nib = vectorcraft_brush::Calligraphic { size, ..Default::default() };
            let brush = vectorcraft_brush::Brush { name: "Nib".into(), kind: vectorcraft_brush::BrushKind::Calligraphic(nib) };
            vectorcraft_brush::store(&mut d, &[brush]);
            let square = craft_geom::shapes::rectangle(Rect::new(100.0, 100.0, 110.0, 110.0));
            let look = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
            let member = Node::path(d.alloc_id(), square, look);
            let mut group = Node::group(d.alloc_id(), vec![std::sync::Arc::new(member)]);
            group.appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0).into();
            group.appearance.stroke_mut().unwrap().brush = Some("Nib".into());
            let mut def = PatternDef::new("Tile", vec![std::sync::Arc::new(group)]);
            def.tile = Rect::new(0.0, 0.0, 210.0, 210.0);
            assert_eq!(tile_holds_art(&def, &d), holds, "a {size} pt nib");
        }
    }

    /// A pattern's definition is found by its name.
    #[test]
    fn pattern_definitions_are_found_by_name() {
        let mut defs = PatternDefs::default();
        assert_eq!(defs.find("Dots"), None);
        for name in ["Dots", "Checks"] {
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            defs.push(PatternOut { name: name.into(), written: name.into(), text: String::new(), tile, used: false, whole: true });
        }
        assert_eq!((defs.find("Dots"), defs.find("Checks"), defs.find("Stripes")), (Some(0), Some(1), None));
    }

    /// The patterns of a style fit when all their definitions are among those the reader reads, and
    /// when the tiles known from tries before have room together.
    #[test]
    fn a_styles_patterns_fit_together() {
        let limit = crate::import::MAX_PATTERNS;
        let mut defs = PatternDefs::default();
        let push = |defs: &mut PatternDefs, name: String| {
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            defs.push(PatternOut { written: name.clone(), name, text: String::new(), tile, used: false, whole: true });
        };
        for i in 0..limit - 1 {
            push(&mut defs, format!("p{i}"));
        }
        assert!(defs.fit(&BTreeSet::from(["p0", "A"]), 0, 100));
        assert!(!defs.fit(&BTreeSet::from(["A", "B"]), 0, 100), "B has no place among the definitions read");
        push(&mut defs, "A".into());
        push(&mut defs, "B".into());
        assert!(defs.fit(&BTreeSet::from(["p0", "A"]), 0, 100));
        assert!(!defs.fit(&BTreeSet::from(["B"]), 0, 100));
        // `A` took 30 objects, and `B` didn't fit with 40 of 100 written.
        let defs =
            PatternDefs { sizes: HashMap::from([("A".to_owned(), 30)]), past_limit: HashMap::from([("B".to_owned(), 40)]), ..PatternDefs::default() };
        assert!(defs.fit(&BTreeSet::from(["A"]), 70, 100) && !defs.fit(&BTreeSet::from(["A"]), 71, 100));
        assert!(defs.fit(&BTreeSet::from(["B"]), 39, 100) && !defs.fit(&BTreeSet::from(["B"]), 40, 100));
        assert!(defs.fit(&BTreeSet::from(["A", "B"]), 9, 100) && !defs.fit(&BTreeSet::from(["A", "B"]), 10, 100));
    }

    /// Pattern definitions taken back leave their names free, and those the art used since are unused
    /// again; one that the art used before stays used.
    #[test]
    fn pattern_definitions_are_taken_back() {
        let mut defs = PatternDefs::default();
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let out =
            |name: &str| PatternOut { name: name.into(), written: format!("{name} 2"), text: format!("({name})"), tile, used: false, whole: true };
        defs.push(out("Dots"));
        defs.push(out("Checks"));
        assert!(defs.use_defined("Dots", true) && !defs.use_defined("Stripes", true));
        let (len, used) = (defs.list.len(), defs.used.len());
        assert_eq!((len, used), (2, 1));
        defs.push(out("Stripes"));
        assert!(defs.use_defined("Dots", true) && defs.use_defined("Checks", true) && defs.use_defined("Stripes", true));
        assert_eq!(defs.truncate(len, used), "(Stripes)");
        assert_eq!(defs.list.iter().map(|p| (p.name.as_str(), p.used)).collect::<Vec<_>>(), [("Dots", true), ("Checks", false)]);
        assert!(!defs.has_written("Stripes 2") && defs.has_written("Checks 2"));
        assert_eq!((defs.find("Stripes"), defs.used.len()), (None, 1));
    }

    /// A tile that shows a placed document nests as deep as the patterns of that file take it.
    #[test]
    fn the_patterns_of_a_placed_document_count_toward_a_tiles_depth() {
        use vectorcraft_doc::placed_document::{PlacedDocument, prime};
        let mut file = Document::new(20.0, 20.0);
        file.patterns.push(PatternDef::new("Inner", vec![Arc::new(dot())]));
        let mut art = dot();
        art.appearance = Appearance::basic(Paint::Pattern { pattern: "Inner".into(), xf: Affine::IDENTITY }, Paint::None, 0.0).into();
        let placed = PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("tile.vectorcraft"),
            key: "a tile's placed document".into(),
            bounding: false,
            page_box: Default::default(),
            width: 20.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = vectorcraft_doc::ImageBlob::new("application/json", vec![48]);
        prime(&placed, blob.bytes.clone(), (file, art, Rect::new(0.0, 0.0, 20.0, 20.0)));
        let mut doc = Document::new(100.0, 100.0);
        doc.images.insert(placed.key.clone(), blob);
        let shown = Node::new(NodeId(1), NodeKind::PlacedDocument(Box::new(placed)));
        doc.patterns.push(PatternDef::new("Plain", vec![Arc::new(dot())]));
        doc.patterns.push(PatternDef::new("Outer", vec![Arc::new(shown)]));
        let doc = doc.with_placed_art();
        assert_eq!((tile_levels(&doc, "Plain"), tile_levels(&doc, "Outer")), (1, 2));
    }

    /// A 2 × 2 square.
    fn dot() -> Node {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 2.0, 2.0)), look)
    }

    /// A 40-point line at `y` stroked with the brush `Mark`.
    fn marked(y: f64) -> Node {
        let look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        let mut line = Node::path(NodeId(0), shapes::line((20.0, y).into(), (60.0, y).into()), look);
        line.appearance.stroke_mut().unwrap().brush = Some("Mark".into());
        line
    }

    /// An instance of the symbol `Again`, whose box is 0.4 points wide and high in a brush's art.
    fn again() -> Node {
        Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Again".into(), xf: Affine::scale(0.02) })
    }

    /// A document whose brush `Mark` scatters `art`, and a pattern of `strokes` lines stroked with it
    /// in a 100 × 100 tile.
    fn marked_tile(art: Node, strokes: usize) -> (Document, PatternDef) {
        let mut doc = Document::new(100.0, 100.0);
        let scatter = vectorcraft_brush::Scatter {
            art,
            size: (100.0, 100.0),
            spacing: (100.0, 100.0),
            scatter: (0.0, 0.0),
            rotation: (0.0, 0.0),
            colorization: vectorcraft_brush::Colorization::None,
            ..Default::default()
        };
        vectorcraft_brush::store(&mut doc, &[vectorcraft_brush::Brush { name: "Mark".into(), kind: vectorcraft_brush::BrushKind::Scatter(scatter) }]);
        let mut def = PatternDef::new("Marks", (0..strokes).map(|i| Arc::new(marked(20.0 + 10.0 * i as f64))).collect());
        def.tile = Rect::new(0.0, 0.0, 100.0, 100.0);
        (doc, def)
    }

    /// Whether the tile of `def` holds its art when at most `limit` objects are placed to see it, and
    /// how many pieces of brushes are made for that.
    fn checked((doc, def): &(Document, PatternDef), limit: u64) -> (bool, usize) {
        TILE_CHECK_LIMIT.with(|c| c.set(limit));
        PIECES_CHECKED.with(|c| c.set(0));
        let holds = tile_holds_art(def, doc);
        TILE_CHECK_LIMIT.with(|c| c.set(MAX_TILE_CHECKS));
        (holds, PIECES_CHECKED.with(std::cell::Cell::get))
    }

    /// [`checked`] with limits of its own on the objects of brush art copied and on the anchors and
    /// bytes of type.
    fn checked_copying(tile: &(Document, PatternDef), copied: usize, points: usize) -> (bool, usize) {
        TILE_COPY_LIMITS.set((copied, points));
        let checked = checked(tile, MAX_TILE_CHECKS);
        TILE_COPY_LIMITS.set((MAX_TILE_COPIED, MAX_TILE_POINTS));
        checked
    }

    /// The pieces of a brushed stroke in a tile are made up to one more than the limit. A tile whose
    /// pieces just fit is accepted, and one of one more piece isn't.
    #[test]
    fn a_tiles_brush_pieces_are_made_only_up_to_the_limit() {
        // GUARDS: every piece of the stroke was made before they were counted.
        let tile = marked_tile(dot(), 1);
        let (holds, all) = checked(&tile, MAX_TILE_CHECKS);
        assert!(holds && all > 10, "{all} pieces");
        assert_eq!(checked(&tile, all as u64), (true, all));
        assert_eq!(checked(&tile, all as u64 - 1), (false, all));
        assert_eq!(checked(&tile, 5), (false, 6));
        assert_eq!(checked(&tile, 0), (false, 1));
    }

    /// Two brushed strokes in a tile share the limit: the second has what the first leaves.
    #[test]
    fn brushed_strokes_in_a_tile_share_the_limit() {
        // GUARDS: the second stroke made all its pieces, however little the first left.
        let each = checked(&marked_tile(dot(), 1), MAX_TILE_CHECKS).1;
        assert!(each > 10, "{each} pieces");
        let tile = marked_tile(dot(), 2);
        assert_eq!(checked(&tile, 2 * each as u64), (true, 2 * each));
        assert_eq!(checked(&tile, 2 * each as u64 - 1), (false, 2 * each));
        assert_eq!(checked(&tile, each as u64 + 3), (false, each + 4));
    }

    /// The limit is on objects: pieces of 500 anchors each take no more of it than squares do.
    #[test]
    fn anchors_of_brush_pieces_do_not_count_against_a_tile() {
        let corners: Vec<_> = (0..500).map(|i| (Vec2::from_angle(f64::from(i) * std::f64::consts::TAU / 500.0)).to_point()).collect();
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let round = Node::path(NodeId(0), PathData::single(SubPath::polyline(&corners, true)), look);
        let tile = marked_tile(round, 1);
        let (holds, all) = checked(&tile, MAX_TILE_CHECKS);
        assert!(holds && all > 10, "{all} pieces");
        assert_eq!(checked(&tile, all as u64), (true, all));
        assert_eq!(checked(&tile, 5), (false, 6));
    }

    /// An instance in a brush's art that would draw a brushed stroke again is left out of the pieces,
    /// and takes none of the limit: each piece holds its group and square.
    #[test]
    fn art_left_out_of_brush_pieces_does_not_count_against_a_tile() {
        let (mut doc, def) = marked_tile(Node::group(NodeId(0), vec![Arc::new(dot()), Arc::new(again())]), 1);
        doc.symbols.push(Symbol { name: "Again".into(), art: Arc::new(marked(0.0)), dynamic: false });
        let tile = (doc, def);
        let (holds, all) = checked(&tile, MAX_TILE_CHECKS);
        assert!(holds && all > 10, "{all} pieces");
        assert_eq!(checked(&tile, 2 * all as u64), (true, all));
        assert_eq!(checked(&tile, 2 * all as u64 - 1), (false, all));
        // Six pieces are the first to hold more than ten objects.
        assert_eq!(checked(&tile, 10), (false, 6));
    }

    /// The strokes of a tile share the answer to whether a symbol draws a brushed stroke, so that its
    /// art is walked once for all of them.
    #[test]
    fn brushed_strokes_in_a_tile_share_what_is_known_of_symbols() {
        // GUARDS: every stroke of the tile walked the art of each symbol again.
        let (mut doc, def) = marked_tile(Node::group(NodeId(0), vec![Arc::new(dot()), Arc::new(again())]), 2);
        doc.symbols.push(Symbol { name: "Again".into(), art: Arc::new(marked(0.0)), dynamic: false });
        let (symbols, symbol_brushes) = (doc.symbol_boxes(), doc.symbol_boxes().with_brush_art(vectorcraft_brush::instance_reach));
        let check = TileCheck {
            doc: &doc,
            symbols: &symbols,
            symbol_brushes: &symbol_brushes,
            room: def.tile,
            brushes: OnceCell::new(),
            known: RefCell::default(),
        };
        let mut left = tile_check_room();
        assert!(check.holds(&def.art[0], &mut left, 0));
        let used = tile_check_room().objects - left.objects;
        assert!(used > 20, "{used} objects");
        let symbol = (false, "Again".to_string());
        assert_eq!(check.known.borrow().get(&symbol), Some(&true));
        // The second stroke has just the room it needs.
        let room = PieceRoom { objects: used, ..tile_check_room() };
        assert!(check.holds(&def.art[1], &mut room.clone(), 0));
        // It goes by the answer found for the first: with the other one, its pieces keep the instance
        // and need more.
        check.known.borrow_mut().insert(symbol, false);
        assert!(!check.holds(&def.art[1], &mut room.clone(), 0));
    }

    /// Making the pieces of a tile's strokes stops at a limit on the brush art copied, what the pieces
    /// leave out included, and the strokes share it.
    #[test]
    fn copies_of_brush_art_for_a_tile_stop_at_their_limit() {
        // GUARDS: a brush of one square and thousands of left out instances was copied for every piece.
        let mut members = vec![Arc::new(dot())];
        members.extend((0..8).map(|_| Arc::new(again())));
        let art = Node::group(NodeId(0), members);
        for strokes in [1, 2] {
            let (mut doc, def) = marked_tile(art.clone(), strokes);
            doc.symbols.push(Symbol { name: "Again".into(), art: Arc::new(marked(0.0)), dynamic: false });
            let tile = (doc, def);
            let (holds, all) = checked(&tile, MAX_TILE_CHECKS);
            assert!(holds && all > 10 * strokes, "{all} pieces");
            assert_eq!(checked_copying(&tile, 10 * all + 1, MAX_TILE_POINTS), (true, all));
            assert_eq!(checked_copying(&tile, 10 * all, MAX_TILE_POINTS), (false, all - 1));
            assert_eq!(checked_copying(&tile, 45, MAX_TILE_POINTS), (false, 4));
        }
    }

    /// Making the pieces of a tile's strokes stops at a limit on their anchors, which the strokes
    /// share.
    #[test]
    fn anchors_of_brush_pieces_for_a_tile_stop_at_their_limit() {
        for strokes in [1, 2] {
            let tile = marked_tile(dot(), strokes);
            let (holds, all) = checked(&tile, MAX_TILE_CHECKS);
            assert!(holds && all > 10 * strokes, "{all} pieces");
            assert_eq!(checked_copying(&tile, MAX_TILE_COPIED, 4 * all + 1), (true, all));
            assert_eq!(checked_copying(&tile, MAX_TILE_COPIED, 4 * all), (false, all));
            assert_eq!(checked_copying(&tile, MAX_TILE_COPIED, 20), (false, 5));
        }
    }

    /// A definition taken back gives back the room that the tiles in its art took, so that writing it
    /// again has as much.
    #[test]
    fn a_definition_taken_back_gives_back_the_room_for_its_tiles() {
        let mut doc = Document::new(100.0, 100.0);
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let dots = PatternDef { tile, ..PatternDef::new("Dots", vec![Arc::new(dot())]) };
        let fill = Paint::Pattern { pattern: "Dots".into(), xf: Affine::IDENTITY };
        let panel = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), Appearance::basic(fill, Paint::None, 0.0));
        let panels = PatternDef { tile: Rect::new(0.0, 0.0, 40.0, 40.0), ..PatternDef::new("Panels", vec![Arc::new(panel)]) };
        doc.patterns.extend([dots, panels]);
        let mut w = Writer::new(&doc, Affine::FLIP_Y, (0.0, 0.0));
        let room = w.tile_work.left();
        for _ in 0..2 {
            let mark = w.definitions_mark();
            assert_eq!(w.define_pattern("Panels"), Ok(()));
            assert!(w.tile_work.left() < room);
            w.definitions_rollback(mark);
            assert_eq!(w.tile_work.left(), room);
        }
    }

    /// A definition that art nested as deep as art can be uses first holds what one first used on the page
    /// does: the opacity masks and live objects of its art, and no warning that they are too deep.
    #[test]
    fn a_definition_first_used_by_deep_art_holds_its_masks_and_live_objects() {
        let mut doc = Document::new(100.0, 100.0);
        let mut masked = dot();
        masked.extras_mut().mask = Some(Box::new(OpacityMask::new(dot(), true)));
        let repeat = Node::new(NodeId(0), NodeKind::Repeat(RepeatSpec::grid(vec![Arc::new(dot())], 1.0, 1.0)));
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        doc.patterns.push(PatternDef { tile, ..PatternDef::new("Shaded", vec![Arc::new(masked), Arc::new(repeat)]) });
        let written = |nest: u32| {
            let mut w = Writer::new(&doc, Affine::FLIP_Y, (0.0, 0.0));
            // In the art drawn for an object.
            (w.nest, w.drawn) = (nest, nest);
            assert_eq!(w.define_pattern("Shaded"), Ok(()));
            assert_eq!((w.nest, w.drawn), (nest, nest));
            (w.patterns.list[0].text.clone(), w.warnings.clone())
        };
        let on_page = written(0);
        assert!(on_page.0.contains("(AI9_Mask)"), "{}", on_page.0);
        assert_eq!(written(MAX_NEST - 1), on_page);
    }

    /// A stroke whose brush's art is left out whole takes none of the limits, even after another stroke
    /// has used them up.
    #[test]
    fn a_brush_of_left_out_art_does_not_count_against_a_tile() {
        let (mut doc, mut def) = marked_tile(dot(), 1);
        doc.symbols.push(Symbol { name: "Again".into(), art: Arc::new(marked(0.0)), dynamic: false });
        let mut brushes = vectorcraft_brush::library(&doc);
        let mut gone = brushes[0].clone();
        gone.name = "Gone".into();
        let vectorcraft_brush::BrushKind::Scatter(scatter) = &mut gone.kind else { panic!("scatter brush") };
        scatter.art = again();
        brushes.push(gone);
        vectorcraft_brush::store(&mut doc, &brushes);
        let mut line = marked(50.0);
        line.appearance.stroke_mut().unwrap().brush = Some("Gone".into());
        def.art.push(Arc::new(line));
        let tile = (doc, def);
        let (holds, all) = checked(&tile, MAX_TILE_CHECKS);
        assert!(holds && all > 10, "{all} pieces");
        assert_eq!(checked(&tile, all as u64), (true, all));
        assert_eq!(checked_copying(&tile, all + 1, MAX_TILE_POINTS), (true, all));
    }
}
