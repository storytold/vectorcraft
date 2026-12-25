//! How much the tiles of pattern fills take to write, for the exporters that write them one by one.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_geom::{Affine, BezPath, FillRule, PathData, Rect, Shape};
use vectorcraft_doc::color::{GradientKind, Paint};
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::image_quad::max_stretch;
use vectorcraft_doc::pattern::MAX_TILE_WORK;
use vectorcraft_doc::{
    Appearance, AppearanceItem, Dash, Document, FillLayer, MAX_COORD, Node, NodeKind, PatternDef, StrokeAlign, StrokeLayer, TextObject, TextRun, live,
};
use vectorcraft_text::{ByRun, FontDb, PositionedGlyph, TextLayout};

use crate::drawn::{BrushArt, MAX_NEST, item_path};
use crate::stroke::{self, without_lobe_fallback};

/// The warning for pattern fills written as one color because [`TileWork::reserve`] had no room.
pub const TILES_TOO_DETAILED: &str = "pattern fills whose tiles would take the page past 10,000,000 objects and points are written as one color";
/// The warning for those on a separation's plate, where gray is the plate's own ink.
pub const TILES_TOO_DETAILED_OFF_PLATE: &str = "pattern fills whose tiles would take the page past 10,000,000 objects and points are left out of plates when their art is an image, a symbol, type, a brush or another pattern";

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
    /// How many times its stored size a tile is drawn at ([`Self::drawn_under`]), for the pieces that
    /// distorted images in live art are cut into and the points of outlines: 2 to the power of this
    /// many sixteenths.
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

/// The sixteenths that 2 is raised to the power of for how much `placed` stretches art, rounded up.
fn sixteenths_of(placed: Affine) -> i32 {
    (max_stretch(placed).log2() * 16.0).ceil() as i32
}

/// 2 to the power of `sixteenths` sixteenths.
fn power(sixteenths: i32) -> f64 {
    (f64::from(sixteenths) / 16.0).exp2()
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
/// path's own look, and `items`, fills and strokes of the object's own, on the outlines of all of it.
pub fn type_beside_text(
    n: &Node,
    t: &TextObject,
    layout: &TextLayout,
    items: &[AppearanceItem],
    as_text: &mut dyn FnMut(&TextRun, usize, &PositionedGlyph) -> bool,
) -> TypePieces {
    let bars = vectorcraft_text::decorations(layout, FontDb::global(), t);
    let glyphs = ByRun::new(&layout.glyphs, t.runs.len(), |g| g.run);
    let ruby = ByRun::new(&layout.ruby, t.runs.len(), |g| g.run);
    let bars = ByRun::new(&bars, t.runs.len(), |(run, _)| *run);
    let mut placed: Vec<Arc<Node>> = n.type_path_shape().map(Arc::new).into_iter().collect();
    let mut in_type = vec![];
    let piece = |outlines: &BezPath, items: Vec<AppearanceItem>| {
        (!outlines.elements().is_empty() && !items.is_empty())
            .then(|| Arc::new(Node::path(n.id, PathData::from_bezpath(outlines), Appearance { items, ..Default::default() })))
    };
    let mut all = BezPath::new();
    for (i, run) in t.runs.iter().enumerate() {
        let (mut whole, mut drawn) = (BezPath::new(), BezPath::new());
        for (at, glyph) in glyphs.of(i) {
            whole.extend(glyph.outline.iter());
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
            whole.extend(outline.iter());
            drawn.extend(outline.iter());
        }
        if !run.style.fill.is_none() {
            drawn.apply_affine(t.xf);
            placed.extend(piece(&drawn, vec![AppearanceItem::Fill(FillLayer::new(run.style.fill.clone()))]));
        }
        if run.style.has_stroke() {
            in_type.extend(piece(&whole, vec![AppearanceItem::Stroke(run.style.stroke_layer())]));
        }
        all.extend(whole.iter());
    }
    // The object's own fills and strokes are drawn outside the type's space, at their own size.
    all.apply_affine(t.xf);
    placed.extend(piece(&all, items.iter().filter(|item| crate::paints(item)).cloned().collect()));
    TypePieces { placed: Node::group(n.id, placed), in_type: (!in_type.is_empty()).then(|| Node::group(n.id, in_type)) }
}

/// What the tiles of the pattern fills on one page may still hold: objects, path points and bytes of
/// the text of type, [`MAX_TILE_WORK`] in all. A path counts its points once for each fill and stroke, and
/// live art, symbols, brushed strokes, and strokes and type written as outlines count as the art they make.
///
/// The fills in a pattern's own tile are not counted with it. Its writer reserves the tiles of each one
/// it comes to, in every tile.
#[derive(Debug)]
pub struct TileWork {
    left: usize,
    /// The size of one tile, by the pattern's name and what is written of it.
    sizes: HashMap<(String, TileWriter), Size>,
    /// The patterns with [`TypePieces::in_type`], which any scale changes the size of. The tiles of
    /// others are the same size at every scale below their own.
    scaled_type: HashSet<String>,
}

/// The size of a tile, as far as it was measured.
#[derive(Clone, Copy, Debug)]
enum Size {
    Whole(usize),
    /// More than this.
    Over(usize),
}

impl Default for TileWork {
    fn default() -> Self {
        Self::with_limit(MAX_TILE_WORK)
    }
}

impl TileWork {
    /// Room for `limit` in place of [`MAX_TILE_WORK`].
    pub fn with_limit(limit: usize) -> Self {
        Self { left: limit, sizes: HashMap::new(), scaled_type: HashSet::new() }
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
        let key = |scaled_type: &HashSet<String>| {
            let scale = if scaled_type.contains(&def.name) { writer.scale } else { writer.scale.max(0) };
            (def.name.clone(), TileWriter { scale, ..writer })
        };
        let seen = self.sizes.get(&key(&self.scaled_type)).copied();
        let size = match seen {
            Some(Size::Whole(size)) => Some(size),
            Some(Size::Over(size)) if size >= most => None,
            _ => {
                // Going at least twice as far each time keeps the measurements of one pattern few.
                let up_to = match seen {
                    Some(Size::Over(size)) => most.max(size.saturating_mul(2)).min(self.left),
                    _ => most,
                };
                let mut measure =
                    Measure { doc, writer, brush_art, type_art, left: up_to, copies: live::MAX_GENERATED, nest: 0, inlines: 0, scaled_type: false };
                let size = tile_size(def, &mut measure);
                if measure.scaled_type {
                    self.scaled_type.insert(def.name.clone());
                }
                self.sizes.insert(key(&self.scaled_type), size.map_or(Size::Over(up_to), Size::Whole));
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
    /// Whether it came to [`TypePieces::in_type`].
    scaled_type: bool,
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
                let before = self.left;
                if !children.iter().all(|c| self.node(c, false)) {
                    return false;
                }
                // The fills and strokes of a group paint the shapes of its members.
                let rows = n.appearance.items.iter().filter(|i| self.writes(i)).count();
                self.take((before - self.left).saturating_mul(rows))
            }
            NodeKind::Text(t) => {
                if !self.take(t.runs.iter().map(|r| r.text.len()).sum()) {
                    return false;
                }
                // The outlines leave out the inline graphics.
                let art = if self.writer.type_outlines { crate::outline_text(n).map(TypePieces::from) } else { (self.type_art)(n, t) };
                if let Some(TypePieces { placed, in_type }) = art {
                    if !self.node(&placed, true) {
                        return false;
                    }
                    self.scaled_type |= in_type.is_some();
                    let scale = self.writer.scale;
                    self.writer.scale = scale.saturating_add(sixteenths_of(t.xf));
                    let fits = in_type.is_none_or(|art| self.node(&art, true));
                    self.writer.scale = scale;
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
                written.map_or(0, |written| written.slices.iter().map(|(shape, _)| 1 + shape.elements().len()).sum())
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
                    if left == 0 || !pieces.iter().all(|piece| self.node(piece, true)) {
                        return false;
                    }
                    continue;
                }
            }
            let pieces = match item.paint() {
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
            let more = match item {
                AppearanceItem::Stroke(st) => self.stroke_points(n, st),
                AppearanceItem::Fill(_) => 0,
            };
            if !self.take(points.saturating_add(more).saturating_add(pieces)) {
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
