//! How much the tiles of pattern fills take to write, for the exporters that write them one by one.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use vectorcraft_doc::color::cms::Intent;
use vectorcraft_doc::color::swatch::REGISTRATION;
use vectorcraft_doc::color::{Color, Gradient, GradientKind, Paint};
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::pattern::MAX_TILE_WORK;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Dash, Document, FillLayer, MAX_COORD, Node, NodeKind, PatternDef, StrokeAlign, StrokeLayer, TextObject, TextRun, live,
};
use vectorcraft_text::{ByRun, FontDb, PositionedGlyph, TextLayout};

use crate::drawn::{BrushArt, MAX_NEST, item_path};
use crate::reshape::{take_row_copies, type_outline, whole_type_outline};
use crate::stroke::{self, without_lobe_fallback};

/// The warning for pattern fills written as one color because [`TileWork::reserve`] had no room.
pub const TILES_TOO_DETAILED: &str = "pattern fills whose tiles would take the page past 10,000,000 objects and points are written as one color";
/// The warning for those on a separation's plate, where gray is the plate's own ink.
pub const TILES_TOO_DETAILED_OFF_PLATE: &str = "pattern fills whose tiles would take the page past 10,000,000 objects and points are left out of plates when their art is an image, a symbol, type, a brush or another pattern";

/// The most copies of its art that one period of a pattern on the page holds without counting toward
/// [`TileWork`]. Art that reaches into the tiles around its own takes 9 in a grid, and a few times that
/// where the tiles are shifted or it reaches a tile farther.
pub const FREE_PERIOD_COPIES: usize = 36;

/// How many copies of its art one period of each pattern holds, for the formats that repeat one whole period
/// ([`PatternDef::period`]). Each pattern is counted once: as for [`TileWork`], the documents that hold the
/// patterns are kept, unmoved and unchanged, for as long as this is used.
#[derive(Debug, Default)]
pub struct PeriodCopies(RefCell<HashMap<usize, Option<usize>>>);

impl PeriodCopies {
    fn copies(&self, def: &PatternDef) -> Option<usize> {
        *self.0.borrow_mut().entry(std::ptr::from_ref(def).addr()).or_insert_with(|| {
            let period = Rect::from_origin_size((0.0, 0.0), def.period());
            let copies = def.offsets_covering(period).len();
            (copies != 0 || !def.exceeds_tile_limit(Affine::IDENTITY, period)).then_some(copies)
        })
    }

    /// Whether the copies in the period aren't looked for: that takes more tile positions than a fill
    /// places, or the art is too far away to number them ([`PatternDef::exceeds_tile_limit`]).
    pub fn refused(&self, def: &PatternDef) -> bool {
        self.copies(def).is_none()
    }

    /// How many tiles of `def` its period takes from [`TileWork`]: the copies of the art that reach into
    /// the period. `None` for a refused walk or a top-level pattern with at most [`FREE_PERIOD_COPIES`].
    pub fn counted(&self, def: &PatternDef, depth: u32) -> Option<usize> {
        self.copies(def).filter(|&copies| depth > 0 || copies > FREE_PERIOD_COPIES)
    }
}

/// What a writer writes of a tile's art besides its shown objects.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct TileWriter {
    /// Hidden objects.
    pub hidden: bool,
    /// The art of opacity masks.
    pub masks: bool,
    /// With [`Self::masks`], that of disabled masks too.
    pub disabled_masks: bool,
    /// Type as its glyph outlines.
    pub type_outlines: bool,
    /// How deep the inline graphics in type are written inside one another; 0 for a writer that leaves
    /// them out.
    pub inline_depth: u32,
    /// Objects, fills and strokes at 0% opacity.
    pub clear: bool,
    /// Paths that are guides.
    pub guides: bool,
    /// Every stroke as its outline, which has a shape for each dash.
    pub stroke_outlines: bool,
    /// A stroke that may leave out an inner lobe ([`stroke::trims_inner_lobes`]) as its outline.
    pub trimmed_outlines: bool,
    /// The dashed lines the format's pen draws; each dash of any other line is a line or a shape of its
    /// own. `None` for a format whose pen draws every pattern of dashes.
    pub dash_pen: Option<DashPen>,
    /// Strokes aligned to a side of their path, and those with a gradient within them, as strokes
    /// inside a clip, and a gradient along or across a stroke as its slices.
    pub clipped_strokes: bool,
    /// An opaque gradient mesh as one shading.
    pub shaded_meshes: bool,
    /// Symbols in symbols as deep as a document draws them, in place of the 8 levels the other
    /// writers follow. Those in an inline graphic count that deep for every writer that draws it.
    pub deep_symbols: bool,
    /// How many wedges a turn of a conic gradient is written as; 0 for a writer that draws it whole.
    pub conic_wedges: usize,
    /// A diamond gradient as four linear ones, each on a piece of its own
    /// ([`vectorcraft_doc::color::GradientGeom::diamond_quadrants`]).
    pub diamond_quadrants: bool,
    /// The most bands of one color a linear or radial gradient, or each quadrant of a diamond one, is
    /// written as, none thinner than [`MIN_GRADIENT_BAND`]; 0 for a writer of smooth gradients.
    pub gradient_bands: usize,
    /// The bands, wedges and quadrants of an overprinting gradient once for each ink it uses.
    pub gradients_by_ink: bool,
    /// Art in an overprinting solid process color once for each process ink of the color, for a format
    /// without color spaces that hold several inks.
    pub solids_by_ink: bool,
    /// All of the tile's art overprints: that of a tile in a fill that does.
    pub overprinting: bool,
    /// How the strokes of characters are written where type is its outlines.
    pub type_strokes: TypeStrokes,
    /// How many times its stored size a tile is drawn at ([`Self::drawn_under`]), for the pieces that
    /// distorted images in live art are cut into, the points of outlines and the bands of gradients: 2 to
    /// the power of this many sixteenths.
    pub scale: i32,
}

impl TileWriter {
    /// The writer of tiles drawn under `placed`, whose scale is rounded up by less than 5% so that the
    /// tile of a pattern placed at many scales is measured only a few times.
    pub fn drawn_under(self, placed: Affine) -> Self {
        Self { scale: sixteenths_of(placed), ..self }
    }

    /// How finely art is measured: that drawn smaller than it is stored counts as at its own size.
    fn fineness(&self) -> f64 {
        power(self.scale.max(0))
    }
}

/// The thinnest band that a writer of stepped gradients writes, in points at the size it is drawn at.
pub const MIN_GRADIENT_BAND: f64 = 0.25;

/// How a writer writes the strokes of the characters of type that is its outlines, where the type's
/// transform stretches or slants them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TypeStrokes {
    /// As outlines made for the type's own size ([`crate::outline_text`]).
    #[default]
    Filled,
    /// As strokes in the type's space.
    InType,
    /// As outlines made for the size they are drawn at.
    Outlined,
}

/// The sixteenths that 2 is raised to the power of for how much `placed` stretches art, rounded up.
fn sixteenths_of(placed: Affine) -> i32 {
    (max_stretch(placed).log2() * 16.0).ceil() as i32
}

/// 2 to the power of `sixteenths` sixteenths.
fn power(sixteenths: i32) -> f64 {
    (f64::from(sixteenths) / 16.0).exp2()
}

/// How many of 255 levels the color component that changes most goes through from `a` to `b`, in RGB or
/// in CMYK inks, at least 1.
fn color_levels(a: &Color, b: &Color) -> usize {
    let most = |a: &[f32], b: &[f32]| a.iter().zip(b).map(|(x, y)| (x - y).abs()).fold(0.0, f32::max);
    let inks = |c: &Color| c.to_cmyk_managed(Intent::default());
    let change = most(&a.to_rgb(), &b.to_rgb()).max(most(&inks(a), &inks(b)));
    (f64::from(change) * 255.0).ceil().clamp(1.0, 255.0) as usize
}

/// How many of the four process inks the CMYK colors `inks` use.
fn process_inks(inks: impl Iterator<Item = [f32; 4]>) -> usize {
    let inks: Vec<_> = inks.collect();
    (0..4).filter(|&i| inks.iter().any(|ink| ink[i] > 0.0)).count()
}

/// The stops `gradient` is written with, the midpoints between two colors in inks mixed in inks
/// ([`Gradient::with_ink_midpoints`]).
fn written_stops(gradient: &Gradient) -> Vec<(f32, Color, f32)> {
    gradient.with_ink_midpoints().as_ref().unwrap_or(gradient).expanded_stops()
}

/// A pattern of dashes starts at the start of the path when its offset is shorter than this.
const NO_OFFSET: f64 = 1e-9;

/// The patterns of dashes a format's pen draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum DashPen {
    /// Those that start at the start of the path, with at most `entries` dashes and gaps once an odd
    /// number of them is doubled, none shorter than 2 to the power of `shortest` sixteenths and offset
    /// by less than 2 to the power of `offset` sixteenths, in the tile's points.
    FromStart { entries: usize, shortest: i32, offset: i32 },
    /// Those that repeat a list of at most this many dashes and gaps ([`Self::shortest_list`]).
    Repeating(usize),
}

impl DashPen {
    /// [`Self::FromStart`] with dashes and gaps of at least `shortest` in a tile drawn `scale` times its
    /// size. Both lengths are rounded by less than 5% to where the pen draws fewer patterns, so that the
    /// tile of a pattern placed at many scales is measured only a few times.
    pub fn from_start(entries: usize, shortest: f64, scale: f64) -> Self {
        let sixteenths = |length: f64| (length / scale).log2() * 16.0;
        Self::FromStart { entries, shortest: sixteenths(shortest).ceil() as i32, offset: sixteenths(NO_OFFSET).floor() as i32 }
    }

    /// Whether the pen draws `dash`. A line the pattern leaves solid counts as drawn.
    pub fn draws(self, dash: &Dash) -> bool {
        let count = dash.pattern.len();
        !dash.is_drawn()
            || match self {
                Self::FromStart { entries, shortest, offset } => {
                    let shortest = power(shortest);
                    dash.offset.abs() < power(offset) && count + count % 2 <= entries && dash.pattern.iter().all(|entry| *entry >= shortest)
                }
                Self::Repeating(most) => Self::shortest_list(&dash.pattern, most).is_some(),
            }
    }

    /// The shortest list of dashes and gaps that `pattern` repeats, exactly equal. `None` for one of
    /// more than `most`, where a list of an odd number counts twice: dashes and gaps swap places when
    /// it repeats.
    pub fn shortest_list(pattern: &[f64], most: usize) -> Option<&[f64]> {
        (1..=pattern.len().min(most))
            .filter(|n| n % 2 == 0 || 2 * n <= most)
            .find(|n| pattern.len().is_multiple_of(*n) && pattern.iter().enumerate().all(|(i, v)| *v == pattern[i % n]))
            .map(|n| &pattern[..n])
    }
}

/// The art that type is written with beside its characters: what a writer that writes characters as
/// text draws of it as paths. Asked of a writer without [`TileWriter::type_outlines`].
pub type TypeArt<'a> = &'a mut dyn FnMut(&Node, &TextObject) -> Option<TypePieces>;

/// What is drawn as paths of a type object ([`TypeArt`]).
#[derive(Debug)]
pub struct TypePieces {
    /// The pieces in the space the type object is in.
    pub placed: Node,
    /// Those in the type's own space, which its transform places: the characters' strokes and color
    /// glyphs.
    pub in_type: Option<Node>,
}

impl From<Node> for TypePieces {
    fn from(placed: Node) -> Self {
        Self { placed, in_type: None }
    }
}

/// The art of type `n` (`t`, laid out as `layout`) beside the glyphs written as text, those `as_text`
/// is true for (with their run and their place in the layout): the other glyphs, the ruby and the
/// underline and strikethrough bars in their runs' fills, the characters' strokes, color glyphs, the type
/// path's own look, and `items`, fills and strokes of the object's own, on the outlines of all of it. When
/// the outlines that those would copy pass the limit on copies, they are one path.
pub fn type_beside_text(
    n: &Node,
    t: &TextObject,
    layout: &TextLayout,
    items: &[AppearanceItem],
    as_text: &mut dyn FnMut(&TextRun, usize, &PositionedGlyph) -> bool,
) -> TypePieces {
    let all_bars = vectorcraft_text::decorations(layout, FontDb::global(), t);
    let glyphs = ByRun::new(&layout.glyphs, t.runs.len(), |g| g.run);
    let ruby = ByRun::new(&layout.ruby, t.runs.len(), |g| g.run);
    let bars = ByRun::new(&all_bars, t.runs.len(), |(run, _)| *run);
    let mut placed: Vec<Arc<Node>> = n.type_path_shape().map(Arc::new).into_iter().collect();
    let mut in_type = vec![];
    let piece = |outlines: &BezPath, items: Vec<AppearanceItem>| {
        (!outlines.elements().is_empty() && !items.is_empty())
            .then(|| Arc::new(Node::path(n.id, PathData::from_bezpath(outlines), Appearance { items, ..Default::default() })))
    };
    for (i, run) in t.runs.iter().enumerate() {
        let stroked = run.style.has_stroke();
        let (mut whole, mut drawn) = (BezPath::new(), BezPath::new());
        for (at, glyph) in glyphs.of(i) {
            if stroked {
                whole.extend(type_outline(&glyph.outline, true).iter());
            }
            let shown = as_text(run, at, glyph);
            if !shown {
                drawn.extend(glyph.outline.iter());
            }
            // Without a fill, the text that shows a color glyph is invisible and its art is drawn.
            if !shown || run.style.fill.is_none() {
                in_type.extend(glyph.placed_colour(Affine::IDENTITY).map(Arc::new));
            }
        }
        for outline in ruby.of(i).map(|(_, g)| &g.outline).chain(bars.of(i).map(|(_, (_, bar))| bar)) {
            if stroked {
                whole.extend(type_outline(outline, true).iter());
            }
            drawn.extend(outline.iter());
        }
        if !run.style.fill.is_none() {
            drawn.apply_affine(t.xf);
            let fill = FillLayer {
                opacity: run.style.fill_opacity,
                overprint: run.style.overprint_fill,
                ..FillLayer::new(laid_out(&run.style.fill, layout.bounds, t.xf))
            };
            placed.extend(piece(&drawn, vec![AppearanceItem::Fill(fill)]));
        }
        if stroked {
            let mut stroke = run.style.stroke_layer();
            stroke.paint = laid_out(&stroke.paint, stroke.paint_bounds(layout.bounds), Affine::IDENTITY);
            in_type.extend(piece(&whole, vec![AppearanceItem::Stroke(stroke)]));
        }
    }
    // The object's own fills and strokes are drawn outside the type's space, at their own size.
    let own: Vec<AppearanceItem> = items.iter().filter(|item| crate::paints(item)).cloned().collect();
    if !own.is_empty() {
        let mut all = whole_type_outline(layout, &all_bars, &own);
        all.apply_affine(t.xf);
        // Past the limit on copies, the fills and strokes share the path that strokes follow.
        let rows = if take_row_copies(&all, &[&own]) { all.rows(&own) } else { vec![(all.stroke(), own.as_slice())] };
        placed.extend(rows.into_iter().filter_map(|(outlines, items)| piece(outlines, items.to_vec())));
    }
    TypePieces { placed: Node::group(n.id, placed), in_type: (!in_type.is_empty()).then(|| Node::group(n.id, in_type)) }
}

/// `paint` of characters in type whose layout fits a gradient to `bounds`, moved by `xf`.
fn laid_out(paint: &Paint, bounds: Rect, xf: Affine) -> Paint {
    let mut paint = paint.clone();
    if let Paint::Gradient(g) = &mut paint {
        g.pin(bounds);
        g.transform(xf);
    }
    paint
}

/// Type `n` (`t`) as the outlines that a writer with `strokes` writes. The strokes of characters that the
/// type's transform stretches or slants are [`TypePieces::in_type`] for one that writes them at the size
/// they are drawn at. Those of type whose letters a Pathfinder effect combines ([`Node::combines_letters`])
/// are filled paths.
pub fn type_as_outlines(n: &Node, t: &TextObject, strokes: TypeStrokes) -> Option<TypePieces> {
    if strokes == TypeStrokes::Filled || crate::reshape::is_similarity(t.xf) || n.combines_letters() {
        return crate::outline_text_to_paint(n).map(TypePieces::from);
    }
    let layout = vectorcraft_text::layout(FontDb::global(), t);
    Some(type_beside_text(n, t, &layout, &n.appearance.items, &mut |_, _, _| false))
}

/// What the tiles of the pattern fills on one page may still hold: objects, path points and bytes of
/// the text of type, [`MAX_TILE_WORK`] in all. A path counts its points once for each fill and stroke, and
/// live art, symbols, brushed strokes, and strokes and type written as outlines count as the art they make.
///
/// The fills in a pattern's own tile are not counted with it. Its writer reserves the tiles of each one
/// it comes to, in every tile.
///
/// The documents given to one `TileWork` are all kept, unmoved and unchanged, for as long as it is used:
/// it tells the patterns of two of them apart by where the documents are.
#[derive(Debug)]
pub struct TileWork {
    left: usize,
    /// The size of one tile, by its pattern and what is written of it.
    sizes: HashMap<(PatternKey, TileWriter), Size>,
    /// The patterns with [`TypePieces::in_type`] or gradients written in bands, which any scale changes
    /// the size of. The tiles of others are the same size at every scale below their own.
    scaled: HashSet<PatternKey>,
}

/// A pattern: the address of its document and its name there.
type PatternKey = (usize, String);

/// The size of a tile, as far as it was measured.
#[derive(Clone, Copy, Debug)]
enum Size {
    Whole(usize),
    /// More than this.
    Over(usize),
}

/// The lesser of [`MAX_TILE_WORK`] and four times the limit on generated objects
/// ([`live::max_generated`]). It is [`MAX_TILE_WORK`] unless a test lowers that limit.
fn max_tile_work() -> usize {
    MAX_TILE_WORK.min(live::max_generated().saturating_mul(4))
}

impl Default for TileWork {
    /// Room for the tiles of one page ([`max_tile_work`]).
    fn default() -> Self {
        Self::with_limit(max_tile_work())
    }
}

impl TileWork {
    /// Room for `limit` in place of [`MAX_TILE_WORK`].
    pub fn with_limit(limit: usize) -> Self {
        Self { left: limit, sizes: HashMap::new(), scaled: HashSet::new() }
    }

    /// What is left, for [`Self::give_back`].
    pub fn left(&self) -> usize {
        self.left
    }

    /// Leave `left`: what there was before some tiles that are written again ([`Self::left`]), or the
    /// share of one of the copies of a page.
    pub fn give_back(&mut self, left: usize) {
        self.left = left;
    }

    /// Reserve `tiles` tiles of `def`, a pattern of `doc`, for `writer`, before any is written. `false`,
    /// with nothing reserved, when they hold more than is left. `brush_art` gives the pieces of any
    /// brush the writer draws strokes with, one without art of its own included. A tile is measured only
    /// about as far as the size that fits, and its size is kept for the pattern's other fills.
    pub fn reserve(&mut self, doc: &Document, def: &PatternDef, tiles: usize, writer: TileWriter, brush_art: BrushArt<'_>) -> bool {
        self.reserve_typed(doc, def, tiles, writer, brush_art, &mut |n, _| n.type_path_shape().map(TypePieces::from))
    }

    /// [`Self::reserve`] for a writer that writes some type as text, with `type_art` giving what it draws
    /// of type beside that. It gives the same for the same type each time.
    pub fn reserve_typed(
        &mut self,
        doc: &Document,
        def: &PatternDef,
        tiles: usize,
        writer: TileWriter,
        brush_art: BrushArt<'_>,
        type_art: TypeArt<'_>,
    ) -> bool {
        if tiles == 0 {
            return true;
        }
        let most = self.left / tiles;
        let pattern: PatternKey = (std::ptr::from_ref(doc) as usize, def.name.clone());
        let key = |scaled: &HashSet<PatternKey>| {
            let scale = if scaled.contains(&pattern) { writer.scale } else { writer.scale.max(0) };
            (pattern.clone(), TileWriter { scale, ..writer })
        };
        let seen = self.sizes.get(&key(&self.scaled)).copied();
        let size = match seen {
            Some(Size::Whole(size)) => Some(size),
            Some(Size::Over(size)) if size >= most => None,
            _ => {
                // Going at least twice as far each time keeps the measurements of one pattern few.
                let up_to = match seen {
                    Some(Size::Over(size)) => most.max(size.saturating_mul(2)).min(self.left),
                    _ => most,
                };
                let mut measure = Measure {
                    doc,
                    writer,
                    brush_art,
                    type_art,
                    left: up_to,
                    copies: live::max_generated(),
                    nest: 0,
                    inlines: 0,
                    brush_overprints: false,
                    scaled: false,
                };
                let size = tile_size(def, &mut measure);
                if measure.scaled {
                    self.scaled.insert(pattern.clone());
                }
                self.sizes.insert(key(&self.scaled), size.map_or(Size::Over(up_to), Size::Whole));
                size
            }
        };
        let Some(size) = size.filter(|size| *size <= most) else { return false };
        self.left -= size * tiles;
        true
    }
}

/// The size of one tile of `def`; `None` for more than `measure` has left.
fn tile_size(def: &PatternDef, measure: &mut Measure<'_>) -> Option<usize> {
    let most = measure.left;
    // Live art that is being drawn around the tile keeps its own budget.
    let (budget, refusals) = (live::generation_left(), live::generation_refusals());
    live::restore_generation(None);
    // The tile counts as an object, so tiles that hold nothing are limited too.
    let fits = measure.take(1) && without_lobe_fallback(|| def.art.iter().all(|n| measure.node(n, false)));
    live::restore_generation(budget);
    live::forget_generation_refusals(refusals);
    fits.then(|| most - measure.left)
}

struct Measure<'a> {
    doc: &'a Document,
    writer: TileWriter,
    brush_art: BrushArt<'a>,
    type_art: TypeArt<'a>,
    /// How much more the tile may hold.
    left: usize,
    /// How many more objects of symbols and live art, hidden ones included, may be made to measure it.
    copies: usize,
    /// Symbols measured inside one another.
    nest: u32,
    /// Those of them that are inline graphics.
    inlines: u32,
    /// Whether the brush art being measured is that of an overprinting stroke, which all of it overprints
    /// with.
    brush_overprints: bool,
    /// Whether it came to [`TypePieces::in_type`] or a gradient written in bands.
    scaled: bool,
}

impl Measure<'_> {
    /// Take `count` off what the tile may hold; `false` when there is less.
    fn take(&mut self, count: usize) -> bool {
        let left = self.left.checked_sub(count);
        self.left = left.unwrap_or(0);
        left.is_some()
    }

    /// Take what is written of `n`, shown whatever it says when `force` is set.
    fn node(&mut self, n: &Node, force: bool) -> bool {
        let guide = matches!(n.kind, NodeKind::Path { guide: true, .. }) && !self.writer.guides;
        let shown = (force || self.writer.hidden || n.visible) && (self.writer.clear || n.opacity > 0.0);
        if n.is_ruler_guide() || n.is_template() || guide || !shown {
            return true;
        }
        if !self.take(1) {
            return false;
        }
        if self.writer.masks
            && let Some(mask) = n.extras().mask.as_deref().filter(|m| self.writer.disabled_masks || !m.disabled)
            && !self.node(&mask.art, true)
        {
            return false;
        }
        let points = |n: &Node| n.path_data().map_or(0, |p| p.subpaths.iter().map(|s| s.anchors.len()).sum::<usize>());
        match &n.kind {
            NodeKind::Path { .. } => self.shape(n, points(n)),
            NodeKind::Compound { children, .. } => self.shape(n, children.iter().map(|c| points(c)).sum()),
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                if !children.iter().all(|c| self.node(c, false)) {
                    return false;
                }
                self.group_paint(n)
            }
            NodeKind::Text(t) => {
                if !self.take(t.runs.iter().map(|r| r.text.len() * self.solid_passes(&r.style.fill, r.style.overprint_fill)).sum()) {
                    return false;
                }
                // The outlines leave out the inline graphics.
                let strokes = self.writer.type_strokes;
                let art = if self.writer.type_outlines { type_as_outlines(n, t, strokes) } else { (self.type_art)(n, t) };
                if let Some(TypePieces { placed, in_type }) = art {
                    if !self.node(&placed, true) {
                        return false;
                    }
                    self.scaled |= in_type.is_some();
                    let writer = self.writer;
                    self.writer.scale = writer.scale.saturating_add(sixteenths_of(t.xf));
                    self.writer.stroke_outlines |= strokes == TypeStrokes::Outlined;
                    let fits = in_type.is_none_or(|art| self.node(&art, true));
                    self.writer = writer;
                    if !fits {
                        return false;
                    }
                }
                self.inline_art(t)
            }
            NodeKind::SymbolInstance { symbol, xf } => {
                let doc = self.doc;
                let Some(sym) = doc.symbols.iter().find(|s| &s.name == symbol) else { return true };
                self.nested(|m| {
                    let Some(copies) = m.copies.checked_sub(sym.art.count_with_masks()) else { return false };
                    m.copies = copies;
                    let art = vectorcraft_doc::symbol_overrides::instance_art(&sym.art, n);
                    doc.place_symbol_art(symbol, &art, *xf).is_none_or(|placed| m.node(&placed, true))
                })
            }
            NodeKind::RulerGuide { .. } => true,
            NodeKind::Image(_) if !n.is_distorted_image() => true,
            // Twelve points a patch. One with see-through points is written as its pieces.
            NodeKind::Mesh(m) if self.writer.shaded_meshes && m.points.iter().all(|p| p.opacity >= 1.0) => {
                self.take((m.rows as usize).saturating_mul(m.cols as usize).saturating_mul(12))
            }
            NodeKind::Image(_)
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Mesh(_)
            | NodeKind::Repeat(_)
            | NodeKind::PlacedDocument(_)
            | NodeKind::Intertwine { .. } => {
                let art = crate::live::expanded_live_group_scaled_charged(self.doc, n, self.writer.fineness(), &mut self.copies);
                art.is_some_and(|(group, _)| self.node(&group, true))
            }
        }
    }

    /// Take the fills and strokes that group or layer `n` has of its own, each on the shapes of its
    /// members ([`crate::group::own_paint_shapes`]).
    fn group_paint(&mut self, n: &Node) -> bool {
        let rows: Vec<&AppearanceItem> = n.appearance.items.iter().filter(|i| self.writes(i)).collect();
        if rows.is_empty() {
            return true;
        }
        let shapes = crate::group::own_paint_shapes(Some(self.doc), n, |i| self.writes(i));
        let bounds = crate::reshape::clip_bounds(Some(self.doc), n);
        rows.into_iter().all(|row| crate::group::item_art(n.id, row, shapes.of(row), bounds).is_none_or(|art| self.node(&art, true)))
    }

    /// Take the art of the inline graphics in `t` that the writer draws, placed as the type places it. A
    /// symbol that shows itself inline has no bounds and is an empty slot.
    fn inline_art(&mut self, t: &TextObject) -> bool {
        if self.inlines >= self.writer.inline_depth || t.runs.iter().all(|r| r.inline.is_none()) {
            return true;
        }
        let doc = self.doc;
        let t = doc.inline_resolved(t);
        let layout = vectorcraft_text::layout(FontDb::global(), &t);
        self.inlines += 1;
        let fits = layout.inlines.iter().all(|graphic| {
            let Some(inline) = t.runs.get(graphic.run).and_then(|r| r.inline.as_ref()) else { return true };
            let Some(sym) = doc.symbols.iter().find(|s| s.name == inline.symbol) else { return true };
            self.nested(|m| {
                let Some(copies) = m.copies.checked_sub(sym.art.count_with_masks()) else { return false };
                m.copies = copies;
                let mut art = (*sym.art).clone();
                doc.inline_placement(&inline.symbol, t.xf * graphic.xf).place(&mut art);
                m.node(&art, true)
            })
        });
        self.inlines -= 1;
        fits
    }

    /// Whether `item` is written. One that overprints without a paint takes the points of its path, as
    /// it does on the separation plates it puts ink on.
    fn writes(&self, item: &AppearanceItem) -> bool {
        item.visible()
            && (self.writer.clear || item.opacity() > 0.0)
            && (!item.paint().is_none() || item.overprint())
            && !matches!(item, AppearanceItem::Stroke(st) if st.width <= 0.0)
    }

    /// About how many points stroke `st` along `n` takes beyond those of its path: those of its outline
    /// where it is written as one, at least four for each dash that is written as a shape or a line of
    /// its own, those of its arrowheads, and those of the slices of a gradient along or across it.
    fn stroke_points(&self, n: &Node, st: &StrokeLayer) -> usize {
        let clipped = self.writer.clipped_strokes;
        let sliced = clipped && st.path_gradient().is_some();
        let Some(path) = item_path(n) else { return 0 };
        let area_paint = match &st.paint {
            Paint::Gradient(g) => !clipped || matches!(g.gradient.kind, GradientKind::Freeform | GradientKind::Contour),
            paint => matches!(paint, Paint::Pattern { .. }),
        };
        let mut pen = st.clone();
        if clipped {
            // The brush here has no art, and these writers draw a plain line for it.
            (pen.align, pen.brush) = (StrokeAlign::Center, None);
        }
        let width = stroke::aligned_width(st, stroke::is_closed(&path));
        // Dashes count as shapes where any lobe may be left out, however large.
        let trimmed = || {
            self.writer.trimmed_outlines
                && stroke::trims_inner_lobes()
                && stroke::may_have_inner_lobe(&path, st, width)
                && (st.dash.is_some() || self.loses_lobe(&path, st))
        };
        let outlined = self.writer.stroke_outlines || area_paint || !stroke::is_plain(&pen) || trimmed();
        let cut = |dash: &&Dash| outlined || self.writer.dash_pen.is_some_and(|pen| !pen.draws(dash));
        let mut points = st.dash.as_ref().filter(cut).map_or(0, |dash| stroke::dash_count(&path, dash)).saturating_mul(4);
        // A dash can go round many corners. Dashes that are too many already are not outlined.
        if outlined && points <= self.left {
            points = points.max(self.outline_points(&path, st, width));
        }
        if outlined {
            let heads = stroke::stroke_pieces(&path, st).heads;
            points = heads.iter().fold(points, |sum, head| sum.saturating_add(head.outline.elements().len()));
        }
        if sliced {
            // A slice is an object too.
            let slices = self.drawn_points(|scale| {
                let written = stroke::written_slices_placed(&path, FillRule::NonZero, st, &[], Affine::scale(scale));
                let size = |(shape, paint): &(BezPath, Paint)| {
                    let area = shape.bounding_box();
                    let shapes = (1 + shape.elements().len()).saturating_mul(self.solid_passes(paint, st.overprint));
                    shapes.saturating_add(self.band_points(paint, area, area, st.overprint))
                };
                written.map_or(0, |written| written.slices.iter().map(size).fold(0, usize::saturating_add))
            });
            points = points.saturating_add(slices);
        }
        points
    }

    /// What `points` gives for the size the tile is drawn at. The writers follow a curve as closely as
    /// that size needs, so it takes more points in a larger tile. `points` is asked for the tile's own
    /// size first, then for sizes [`Self::LARGER`] times apart, and no more once one gives more than may
    /// be left.
    fn drawn_points(&self, points: impl Fn(f64) -> usize) -> usize {
        let drawn = self.writer.fineness().min(MAX_COORD);
        let mut scale = 1.0;
        loop {
            let count = points(scale);
            if scale >= drawn || count > self.left {
                return count;
            }
            scale = (scale * Self::LARGER).min(drawn);
        }
    }

    /// How many times larger each size that [`Self::drawn_points`] asks for is than the one before it: a
    /// curve flattened as closely as the larger one needs has 8 times as many points.
    const LARGER: f64 = 64.0;

    /// Whether the outline of `st` along `path` leaves an inner lobe out at the size the tile is drawn.
    /// Also `true` for a path that does not fit itself ([`Self::outline_points`]).
    fn loses_lobe(&self, path: &BezPath, st: &StrokeLayer) -> bool {
        let scale = self.writer.fineness();
        path.elements().len() / 3 > self.left
            || stroke::loses_inner_lobe(&(Affine::scale(scale) * path), &StrokeLayer { width: st.width * scale, ..st.clone() })
    }

    /// How many points the outline of `st` along `path`, `width` wide, has beyond those of `path`. More
    /// than may be left for a path that does not fit itself, which is not outlined.
    fn outline_points(&self, path: &BezPath, st: &StrokeLayer, width: f64) -> usize {
        let along = path.elements().len();
        if along / 3 > self.left {
            return usize::MAX;
        }
        // The writers outline the stroke enlarged to the size it is drawn at
        // ([`stroke::outline_region_placed`]).
        let outline = |scale: f64| {
            let mut large = StrokeLayer { width: st.width * scale, dash: st.dash.clone().filter(Dash::is_drawn), ..st.clone() };
            if let Some(dash) = &mut large.dash {
                dash.scale(scale);
            }
            let outline = stroke::line_outline(&(Affine::scale(scale) * path), &large, width * scale, stroke::OUTLINE_TOL);
            outline.elements().len().saturating_sub(along)
        };
        self.drawn_points(outline)
    }

    /// [`Self::band_points`] of fill or stroke `item` of `n`, without those of the slices of a gradient
    /// along or across a stroke ([`Self::stroke_points`]).
    fn item_bands(&self, n: &Node, item: &AppearanceItem) -> usize {
        let paint = item.paint();
        if self.writer.gradient_bands == 0 || !matches!(paint, Paint::Gradient(_)) {
            return 0;
        }
        let area = item_path(n).map_or(Rect::ZERO, |path| path.bounding_box());
        match item {
            AppearanceItem::Stroke(st) if st.path_gradient().is_some() => 0,
            AppearanceItem::Stroke(st) => self.band_points(paint, st.paint_bounds(area), area.inflate(st.reach(), st.reach()), st.overprint),
            AppearanceItem::Fill(f) => self.band_points(paint, area, area, f.overprint),
        }
    }

    /// About how many points and objects the bands of `paint` take, up to [`TileWriter::gradient_bands`] in
    /// each of its linear or radial gradients at the size the tile is drawn at: 0 for a paint of another
    /// kind. An unplaced gradient fits `bounds`, and one that repeats goes on over `area`.
    fn band_points(&self, paint: &Paint, bounds: Rect, area: Rect, overprint: bool) -> usize {
        let Paint::Gradient(g) = paint else { return 0 };
        if self.writer.gradient_bands == 0 {
            return 0;
        }
        let geom = g.resolve(bounds);
        // One that repeats or reflects is written with its stops repeated.
        let (gradient, geom) = match g.gradient.padded_over(&geom, area) {
            Some(padded) => (Cow::Owned(padded.gradient), padded.geom),
            None => (g.gradient.unrolled(), geom),
        };
        let lengths = match gradient.kind {
            GradientKind::Linear | GradientKind::Radial => vec![geom.length()],
            GradientKind::Diamond => {
                geom.diamond_quadrants(area).map_or_else(Vec::new, |quadrants| quadrants.iter().map(|(_, q)| q.length()).collect())
            }
            _ => return 0,
        };
        let stops = written_stops(&gradient);
        let segments: Vec<_> = stops.windows(2).filter(|w| w[1].0 > w[0].0).collect();
        let most = (self.writer.gradient_bands / segments.len().max(1)).max(1);
        // Spot inks are stepped by their tints, which the stops here don't have.
        let spots = self.spot_names(&gradient);
        let tinted =
            !spots.is_empty() && gradient.stops.windows(2).any(|w| (w[0].tint, &w[0].swatch, w[0].plates) != (w[1].tint, &w[1].swatch, w[1].plates));
        let bands = |length: f64| {
            let thinnest = length * power(self.writer.scale) / MIN_GRADIENT_BAND;
            let of = |w: &&[(f32, Color, f32)]| {
                // A band for each level the colors go through, of 255.
                let levels = if tinted { 255 } else { color_levels(&w[0].1, &w[1].1) };
                let by_size = (f64::from(w[1].0 - w[0].0) * thinnest).ceil().max(1.0) as usize;
                levels.min(by_size).min(most)
            };
            // The padding past each end is a shape too.
            segments.iter().map(of).fold(2, usize::saturating_add)
        };
        // A band is an object of four points.
        lengths.into_iter().map(bands).fold(0, usize::saturating_add).saturating_mul(5 * self.gradient_passes(&gradient, overprint))
    }

    /// Whether art marked to overprint, or not (`overprint`), does where it is written: it also takes it
    /// from the fill its tile is in and from the stroke whose brush art it is.
    fn overprints(&self, overprint: bool) -> bool {
        overprint || self.brush_overprints || self.writer.overprinting
    }

    /// How many times a gradient like `gradient` is written: once for each ink with
    /// [`TileWriter::gradients_by_ink`] where it overprints ([`Self::overprints`]).
    fn gradient_passes(&self, gradient: &Gradient, overprint: bool) -> usize {
        if !self.writer.gradients_by_ink || !self.overprints(overprint) {
            return 1;
        }
        let cmyk = |c: &Color| c.to_cmyk_managed(Intent::default());
        let in_process = || process_inks(written_stops(gradient).iter().map(|(_, c, _)| cmyk(c))).max(1);
        let names = self.spot_names(gradient);
        let spots = names.iter().filter(|name| name.as_str() != REGISTRATION).count();
        // Only stops mixed the Classic way are written in their spot inks.
        if spots == 0 || !gradient.method.is_classic() {
            return in_process();
        }
        // A spot ink's stop prints no process inks but the plates it has.
        let process = process_inks(gradient.stops.iter().map(|s| match s.swatch.as_deref() {
            Some(REGISTRATION) => [1.0; 4],
            Some(name) if names.contains(name) => s.plates.unwrap_or_default(),
            _ => cmyk(&s.color),
        }));
        // One that mixes both is in process colors without the color spaces that hold several inks.
        if process > 0 && self.writer.solids_by_ink { in_process() } else { process + spots }
    }

    /// How many times art in `paint` is written: once for each process ink of a solid color with
    /// [`TileWriter::solids_by_ink`] where it overprints ([`Self::overprints`]). Spot inks and paints of
    /// other kinds are written once.
    fn solid_passes(&self, paint: &Paint, overprint: bool) -> usize {
        match paint {
            Paint::Solid { color, swatch, .. } if self.writer.solids_by_ink && self.overprints(overprint) => {
                let spot = swatch.as_deref().is_some_and(|name| name == REGISTRATION || self.doc.swatch(name).is_some_and(|w| w.spot));
                if spot { 1 } else { process_inks(std::iter::once(color.to_cmyk_managed(Intent::default()))).max(1) }
            }
            _ => 1,
        }
    }

    /// The spot swatches that the stops of `gradient` are linked to: all of the document's for one linked
    /// to Registration, which prints with every ink.
    fn spot_names(&self, gradient: &Gradient) -> BTreeSet<String> {
        let linked = || gradient.stops.iter().filter_map(|s| s.swatch.as_deref());
        let mut names: BTreeSet<String> = linked().filter(|n| self.doc.swatch(n).is_some_and(|w| w.spot)).map(str::to_string).collect();
        if linked().any(|n| n == REGISTRATION) {
            names.insert(REGISTRATION.to_string());
            names.extend(self.doc.spot_ink_names());
        }
        names
    }

    /// Take the `points` points of path or compound path `n` for each fill and stroke it is painted
    /// with, or once when it has none, as a clipping path.
    fn shape(&mut self, n: &Node, points: usize) -> bool {
        let mut unpainted = true;
        for item in &n.appearance.items {
            if !self.writes(item) {
                continue;
            }
            unpainted = false;
            if let AppearanceItem::Stroke(st) = item
                && st.brush.is_some()
                && let Some(path) = item_path(n)
            {
                // No more pieces are made once nothing is left, so one more than fits is asked for.
                let mut left = self.left.saturating_add(1);
                if let Some(pieces) = (self.brush_art)(Some(&path), st, &mut left) {
                    let outer = std::mem::replace(&mut self.brush_overprints, st.overprint);
                    let fits = left > 0 && pieces.iter().all(|piece| self.node(piece, true));
                    self.brush_overprints = outer;
                    if !fits {
                        return false;
                    }
                    continue;
                }
            }
            // The slices of a gradient along or across a stroke are counted with the stroke.
            let sliced = self.writer.clipped_strokes && matches!(item, AppearanceItem::Stroke(st) if st.path_gradient().is_some());
            let pieces = match item.paint() {
                _ if sliced => 0,
                // A wedge is an object of at least three points.
                Paint::Gradient(g) if self.writer.conic_wedges > 0 && g.gradient.kind == GradientKind::Conic => {
                    g.gradient.conic_wedge_count(self.writer.conic_wedges).saturating_mul(4)
                }
                Paint::Gradient(g) if self.writer.diamond_quadrants && g.gradient.kind == GradientKind::Diamond => {
                    let area = item_path(n).map_or(Rect::ZERO, |path| path.bounding_box());
                    let quadrants = g.resolve(area).diamond_quadrants(area);
                    quadrants.map_or(0, |quadrants| quadrants.iter().map(|(outline, _)| 1 + outline.len()).sum())
                }
                _ => 0,
            };
            self.scaled |= self.writer.gradient_bands > 0 && matches!(item.paint(), Paint::Gradient(_));
            let passes = match item.paint() {
                Paint::Gradient(g) if pieces > 0 => self.gradient_passes(&g.gradient, item.overprint()),
                _ => 1,
            };
            let pieces = pieces.saturating_mul(passes).saturating_add(self.item_bands(n, item));
            let more = match item {
                AppearanceItem::Stroke(st) => self.stroke_points(n, st),
                AppearanceItem::Fill(_) => 0,
            };
            let shapes = points.saturating_add(more).saturating_mul(self.solid_passes(item.paint(), item.overprint()));
            if !self.take(shapes.saturating_add(pieces)) {
                return false;
            }
        }
        !unpainted || self.take(points)
    }

    /// `measure` the art of a symbol, one level deeper; `true` where the writer stops following them.
    fn nested(&mut self, measure: impl FnOnce(&mut Self) -> bool) -> bool {
        // An inline graphic can be drawn as the art its symbols make, however deep they are
        // ([`crate::outline_text_with_graphics`]).
        let deepest = if self.writer.deep_symbols || self.inlines > 0 { MAX_DRAWN_DEPTH as u32 } else { MAX_NEST };
        if self.nest >= deepest {
            return true;
        }
        self.nest += 1;
        let fits = measure(self);
        self.nest -= 1;
        fits
    }
}
