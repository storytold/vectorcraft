//! What a page's transparency group is written for: transparency and blending of the objects on the
//! page and of the art they draw, including live objects, symbols, pattern tiles, brushes, placed
//! files, images and color glyphs.

use std::borrow::Cow;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::sync::Arc;

use craft_geom::{Affine, Vec2};
use vectorcraft_brush::BrushKind;
use vectorcraft_doc::depth::MAX_DRAWN_DEPTH;
use vectorcraft_doc::overprint::{
    DiscardWhite, any_overprints, image_overprints_whole, image_row_draws, is_white, mode_overprints, refuses_colorize,
};
use vectorcraft_doc::symbol_overrides::{instance_art, part, scales_art_strokes, stain};
use vectorcraft_doc::{ImageBlob, ImageObject, PatternDef, StandIn, SymbolBoxes};

use super::exporter::{address, covers, rects_share_area};
use super::nodes::{OPACITY_KNOCKS_OUT, art_overprint_paint, character_overprints};
use super::paint::{drawn_about, may_move_object, may_move_tiles, tile_origin, writes_tiling};
use super::parts::{Whole, marker_runs, run_paints};
use super::{
    AppearanceItem, BezPath, BlendMode, Exporter, MAX_INLINE_DEPTH, Node, NodeKind, Paint, Rect, Shape, StrokeLayer, Surface, TextLayout, TextObject,
};

/// The warning for an object drawn in an isolated group where no mask can cover the page.
pub(super) const BLENDING_STAYS_INSIDE: &str = concat!(
    "blend modes inside some see-through or blended objects do not reach the art below them: ",
    "the objects are placed so that a mask over the page is past PDF's number limits"
);

/// Which objects the file holds.
#[derive(Clone, Copy)]
pub(super) struct Written<'w> {
    non_printing: bool,
    layer_index: Option<&'w HashMap<usize, usize>>,
}

impl Written<'_> {
    /// Whether the object is written, including hidden layers with their optional content off.
    pub(super) fn writes(self, n: &Node) -> bool {
        if let NodeKind::Layer { template, printable, .. } = n.kind {
            if template || !(printable || self.non_printing) {
                return false;
            }
            return n.visible || self.layer_index.is_some_and(|index| index.contains_key(&address(n)));
        }
        n.visible
    }
}

impl Exporter<'_> {
    pub(super) fn written(&self) -> Written<'_> {
        Written { non_printing: self.non_printing, layer_index: self.layers.then_some(&self.layer_index) }
    }

    /// The box of what type object `n` (`t`) of the document paints: the glyphs, underlines and type path
    /// that have a paint, and not the rest of its frame. `measured`, the box of the whole object, when it
    /// has effects, is in perspective, or holds color glyphs or inline graphics.
    pub(super) fn type_box(&self, n: &Node, t: &TextObject, measured: Option<Rect>) -> Option<Rect> {
        if let Some(known) = self.type_boxes.borrow().get(&address(n)) {
            return *known;
        }
        let painted = self.painted_type_box(n, t, measured);
        self.type_boxes.borrow_mut().insert(address(n), painted);
        painted
    }

    /// [`Self::type_box`], measured. Type that is not an object of the document, such as a part of a
    /// clipping path, uses this: its address can be given to another object later.
    pub(super) fn painted_type_box(&self, n: &Node, t: &TextObject, measured: Option<Rect>) -> Option<Rect> {
        let has_effects = |a: &vectorcraft_doc::Appearance| !a.effects.is_empty() || a.items.iter().any(|i| !i.effects().is_empty());
        let path = n.type_path_shape();
        if has_effects(&n.appearance) || path.as_ref().is_some_and(|p| has_effects(&p.appearance)) || n.extras().perspective.is_some() {
            return measured;
        }
        let art = TextArt::new(self.doc, t);
        if !art.layout.inlines.is_empty() || art.layout.glyphs.iter().any(|g| g.colour.is_some()) {
            return measured;
        }
        // The object's own fills and strokes paint all the characters.
        let own = n.appearance.items.iter().any(|i| self.item_shows(i));
        let characters = art.painted_box(|run| {
            own || art.text.runs.get(run).is_none_or(|r| {
                let stroke = || r.style.has_stroke().then(|| r.style.stroke_layer());
                self.paint_shows(&r.style.fill, r.style.fill_opacity) || stroke().is_some_and(|st| self.paint_shows(&st.paint, st.opacity))
            })
        });
        let characters_reach = art.text.char_paint_reach_of(|paint, opacity| self.paint_shows(paint, opacity));
        let reach = self.shown_outset(&n.appearance).max(characters_reach);
        let path = path.filter(|p| p.appearance.items.iter().any(|i| self.item_shows(i)));
        let path = path.and_then(|p| self.shown_box(&p, self.painted_box(&p)));
        craft_geom::union_opt(characters.map(|b| b.inflate(reach, reach)), path)
    }

    /// How far the fills and strokes of `a` that show ([`Self::item_shows`]) can paint past any geometry:
    /// [`vectorcraft_doc::Appearance::outset`] without those that are clear.
    pub(super) fn shown_outset(&self, a: &vectorcraft_doc::Appearance) -> f64 {
        let reach = |i: &AppearanceItem| match i {
            AppearanceItem::Fill(f) => f.paint.contour_outset(),
            AppearanceItem::Stroke(st) => st.reach(),
        };
        a.items.iter().filter(|i| self.item_shows(i)).map(reach).fold(0.0, f64::max)
    }

    /// Whether an object on the page that shows `page`, or art it draws, shows transparency, which
    /// CMYK pages put in a group of its own. Art outside [`Self::shown`] does not count. The page may
    /// draw `room` more symbol objects.
    pub(super) fn shows_transparency(&mut self, page: Rect, room: u64) -> bool {
        let mut search = Search::new(self, Sought::Transparency, room);
        if search.layers(page) {
            return true;
        }
        // Images are decoded last, each once per output depth in an export.
        let images = search.images;
        images.into_iter().any(|((address, sixteen_bit), blob)| {
            let shows = crate::images::is_see_through(&blob, sixteen_bit);
            self.see_through.insert((address, sixteen_bit), ((*blob).clone(), shows));
            shows
        })
    }

    /// Whether blending on the page that shows `page`, including the art its objects draw, reaches
    /// the paper. Art outside [`Self::shown`] does not count. The page may draw `room` more symbol
    /// objects.
    pub(super) fn blends_with_paper(&self, page: Rect, room: u64) -> bool {
        Search::new(self, Sought::Blending, room).layers(page)
    }

    /// Whether `n`, a full opacity object that is not a container of members ([`draws_members`]),
    /// is to be drawn in an isolated group: it isolates blending, and one of its fills or strokes,
    /// or the art it draws, blends or overprints ([`Self::kept_apart`]). It also is when the search
    /// runs out of the objects it may visit.
    #[inline(never)]
    pub(super) fn isolates_paints(&self, n: &Node) -> bool {
        if !n.isolate || n.opacity < 1.0 || draws_members(n) {
            return false;
        }
        if paints_blend(n) {
            return true;
        }
        let sought = self.kept_apart(n);
        if sought == Sought::Blending && !draws_art(n) {
            return false;
        }
        let mut open = n.clone();
        (open.isolate, open.blend, open.visible) = (false, BlendMode::Normal, true);
        let mut search = Search::new(self, sought, self.symbol_limit.saturating_sub(self.symbol_nodes));
        search.pattern_depth = self.pattern_depth;
        search.node(&open, Some(TILE_PAGE), At { inline_depth: self.inline_depth, area: Some(TILE_PAGE), ..At::default() })
    }

    /// Whether paint that overprints in an object that isolates blending opens an isolated group for
    /// the object. PDF 1.3 has no groups, and a flattened page that keeps overprinting as a setting of
    /// the paint opens none for it. Paint that overprints with Darken blends, so it opens one there too.
    pub(super) fn groups_overprints(&self) -> bool {
        !self.pdf13 && (self.darken_overprints || (self.overprint && !self.flattened))
    }

    /// Whether the one paint `found` that a pattern is written as overprints the art below the fill, as its
    /// art does. The overprint of art that isolates blending stays inside it where the file has a group for
    /// it ([`Self::groups_overprints`]).
    pub(super) fn stand_in_overprints(&self, found: &StandIn) -> bool {
        found.overprint && !(found.isolated && self.groups_overprints())
    }

    /// What the isolated group of `n` keeps from the art below it. Paint that overprints in the group
    /// finds no inks to leave (ISO 32000-1, 11.7.4), so it covers the art below the object, as on the
    /// canvas with Overprint Preview. An image that overprints as a whole does so as an object, with
    /// the art below it.
    fn kept_apart(&self, n: &Node) -> Sought {
        let whole = || self.overprint && n.colorize_overprints() && image_overprints_whole(n, &DiscardWhite::of(self.doc), &self.doc.images);
        if self.groups_overprints() && !whole() { Sought::Mixing } else { Sought::Blending }
    }

    /// Whether `n`, or art it draws, that of its brushes included, blends with or overprints what is
    /// below it. It also does when the search runs out of the objects it may visit.
    #[inline(never)]
    pub(super) fn mixes_below(&self, n: &Node) -> bool {
        self.search_below(n, Sought::Mixing)
    }

    fn search_below(&self, n: &Node, sought: Sought) -> bool {
        let mut search = Search::new(self, sought, self.symbol_limit.saturating_sub(self.symbol_nodes));
        search.pattern_depth = self.pattern_depth;
        search.node(n, Some(TILE_PAGE), At { inline_depth: self.inline_depth, area: Some(TILE_PAGE), ..At::default() })
    }

    /// The group to open for `n`, which needs `whole` at full opacity: one that starts from the art below
    /// it when paint in it overprints that art ([`Self::overprints_through`]). An isolated group holds
    /// no inks for the paint to leave (ISO 32000-1, 11.7.4), so it knocks out, with a warning, where the
    /// file can't hold the mask that the other one is drawn through.
    #[inline(never)]
    pub(super) fn open_to_overprints(&mut self, s: &Surface, n: &Node, page: Rect, whole: Whole, knockout: bool) -> Whole {
        // Brush art or tiles that the paint around them marks to overprint do so whatever their own paints
        // are set to.
        let marked = self.keeps_inks_below() && self.holds_groups() && n.blend == BlendMode::Normal && n.opacity > 0.0;
        let grouped = n.opacity < 1.0 || (whole == Whole::Isolated && (n.blend != BlendMode::Normal || (marked && n.isolate)));
        let masked = !n.isolate && covers(s, page);
        let isolates_without_mask = n.opacity < 1.0 || (whole != Whole::No && !(knockout && n.blend == BlendMode::Normal));
        // A clear object shows no ink, so nothing of it blends with or overprints the art below.
        let shown = n.opacity > 0.0 && !self.unseen_art;
        if shown && !n.isolate && !masked && isolates_without_mask && (whole == Whole::Open || n.blends_through_in(&self.symbols)) {
            let mut open = n.clone();
            (open.opacity, open.blend, open.visible) = (1.0, BlendMode::Normal, true);
            if self.search_below(&open, Sought::Blending) {
                self.warn(BLENDING_STAYS_INSIDE);
            }
        }
        if (whole == Whole::Open && masked) || (whole != Whole::Open && !grouped) {
            return whole;
        }
        let overprints = marked || self.overprints_through(n);
        if overprints && masked {
            return Whole::Open;
        }
        if overprints && shown {
            self.warn(OPACITY_KNOCKS_OUT);
        }
        if whole == Whole::Open { Whole::Isolated } else { whole }
    }

    /// Whether paint that overprints in `n`, whatever the opacity and blend mode of `n`, reaches the art
    /// below `n`. It does unless `n` isolates blending. The search counts as finding such paint when it
    /// runs out of the objects it may visit.
    fn overprints_through(&self, n: &Node) -> bool {
        if n.isolate || self.plain_rgb || !self.holds_groups() || !self.groups_overprints() {
            return false;
        }
        if !draws_art(n) && !any_overprints(n) {
            return false;
        }
        let mut open = n.clone();
        (open.opacity, open.blend, open.visible) = (1.0, BlendMode::Normal, true);
        // A colorized image is drawn in its own blend mode only, unless spot inks take it as Normal.
        if open.colorize_overprints() && !mode_overprints(n.blend) {
            open.extras_mut().colorize_overprint = false;
        }
        let mut search = Search::new(self, Sought::Overprinting, self.symbol_limit.saturating_sub(self.symbol_nodes));
        search.pattern_depth = self.pattern_depth;
        search.node(&open, Some(TILE_PAGE), At { inline_depth: self.inline_depth, area: Some(TILE_PAGE), ..At::default() })
    }

    /// Whether the instance `n` of the symbol `name`, placed by `xf`, fits in the symbol objects the page
    /// may still draw. One that does not is left out.
    pub(super) fn has_room_for(&self, n: &Node, name: &str, xf: Affine) -> bool {
        Search::new(self, Sought::Mixing, self.symbol_limit.saturating_sub(self.symbol_nodes)).instance_fits(n, name, xf, true)
    }

    /// Whether blending in `art`, the art of an opacity mask, reaches what the mask draws below it. The
    /// art counts as visible.
    pub(super) fn mask_art_blends(&self, art: &Node) -> bool {
        let room = self.symbol_limit.saturating_sub(self.symbol_nodes);
        Search::new(self, Sought::Blending, room).root(art, None, At::default())
    }

    /// Whether blending in the tiles of `def`, written as tile instances, reaches what is below them.
    /// `moved` is whether their placement may have all of them drawn already placed
    /// ([`may_move_tiles`]). Symbols count whatever number of symbol objects the page may still draw.
    pub(super) fn instances_blend(&self, def: &PatternDef, moved: bool) -> bool {
        let mut search = Search::new(self, Sought::Blending, u64::MAX);
        (search.pattern_depth, search.dense_stand_ins) = (self.pattern_depth, true);
        let form = if moved { Tiles::Moved } else { Tiles::Instances };
        search.tiles(def, form, At { inline_depth: self.inline_depth, area: Some(TILE_PAGE), ..At::default() })
    }

    /// Whether blending in `pieces`, the brush art of a stroke, reaches what is below them when no group
    /// isolates them. Symbols count whatever number of symbol objects the page may still draw.
    pub(super) fn pieces_blend(&self, pieces: &[Node]) -> bool {
        let mut search = Search::new(self, Sought::Blending, u64::MAX);
        (search.pattern_depth, search.dense_stand_ins) = (self.pattern_depth, true);
        let at = At { inline_depth: self.inline_depth, area: Some(TILE_PAGE), ..At::default() };
        pieces.iter().any(|piece| !search.charge(piece) || search.node(piece, Some(TILE_PAGE), at))
    }
}

/// Whether the object is drawn as members of its own. The members of a compound path are one shape.
pub(super) fn draws_members(n: &Node) -> bool {
    n.is_container() && !matches!(n.kind, NodeKind::Compound { .. })
}

/// Whether blending and overprinting inside the object, in the document of `symbols`, stay inside it.
/// The writer draws one that is not a container in a group when something inside does either
/// ([`Exporter::isolates_paints`]).
pub(super) fn isolates(symbols: &SymbolBoxes, n: &Node) -> bool {
    n.isolate || (n.opacity < 1.0 && !n.blends_through_in(symbols))
}

/// Whether the object, apart from its members and the art it draws, blends with the art below it.
fn own_blending(symbols: &SymbolBoxes, n: &Node) -> bool {
    n.blend != BlendMode::Normal || (!draws_members(n) && !isolates(symbols, n) && paints_blend(n))
}

/// Whether a fill or stroke of the object, or of its type path, blends. A stroke without a width and
/// a paint at opacity 0 draw nothing, nor does the fill of a symbol instance, which stains the
/// symbol's art, or a fill or stroke of an image without a shape of its own ([`image_row_draws`]).
fn paints_blend(n: &Node) -> bool {
    if matches!(n.kind, NodeKind::SymbolInstance { .. }) {
        return false;
    }
    let image = matches!(n.kind, NodeKind::Image(_));
    let has_width = |i: &AppearanceItem| !matches!(i, AppearanceItem::Stroke(st) if st.width <= 0.0);
    let drawn = |i: &AppearanceItem| i.visible() && i.opacity() > 0.0 && !i.paint().is_none() && has_width(i) && (!image || image_row_draws(i));
    n.appearance.items.iter().any(|i| drawn(i) && i.blend() != BlendMode::Normal) || n.type_path_shape().is_some_and(|shape| paints_blend(&shape))
}

/// Whether the object draws more than its own shape and plain paints: members it places or clips,
/// art by name, or an image. Only the layout of type says whether it draws color glyphs.
fn draws_art(n: &Node) -> bool {
    let pattern = |p: &Paint| matches!(p, Paint::Pattern { .. });
    let by_kind = matches!(
        n.kind,
        NodeKind::Layer { .. }
            | NodeKind::Group { .. }
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Repeat(_)
            | NodeKind::Intertwine { .. }
            | NodeKind::SymbolInstance { .. }
            | NodeKind::PlacedDocument(_)
            | NodeKind::Image(_)
            | NodeKind::Text(_)
    );
    by_kind || n.appearance.items.iter().any(|i| pattern(i.paint()) || matches!(i, AppearanceItem::Stroke(st) if st.brush.is_some()))
}

#[cfg(test)]
std::thread_local! {
    /// The objects this thread has checked with [`Search::outgrows_box`] (tests).
    static BOX_CHECKS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Whether `instance` paints a brushed stroke that has no paint in its symbol's art `art`. Of the
/// changes an instance makes, only the stroke paint of an override adds brush art. A clip keeps its
/// members' brush art inside its path.
fn paints_brushed_stroke(art: &Node, instance: &Node) -> bool {
    instance.extras().symbol_overrides.iter().filter(|o| o.stroke.as_ref().is_some_and(|paint| !paint.is_none())).any(|o| {
        let clipped_in = |at: usize| part(art, &o.path[..at]).and_then(Node::clipping_path_index).is_some_and(|clip| clip != o.path[at] as usize);
        let clipped = || (0..o.path.len()).any(clipped_in);
        part(art, &o.path).and_then(|n| n.appearance.stroke()).is_some_and(|stroke| stroke.visible && stroke.brush.is_some()) && !clipped()
    })
}

/// The box of the path that the fills and strokes of `n` paint on, for a path or compound path without
/// effects of its own.
fn plain_path_box(n: &Node) -> Option<Rect> {
    if !n.appearance.effects.is_empty() {
        return None;
    }
    vectorcraft_brush::node_bezpath(n).map(|path| path.bounding_box())
}

/// Whether a fill or stroke with paint `p` at `opacity` shows what is below it.
fn transparent_paint(p: &Paint, opacity: f32) -> bool {
    (opacity < 1.0 && !p.is_none()) || vectorcraft_doc::coverage::paint_shows_below(p)
}

fn transparent_run(r: &vectorcraft_doc::TextRun) -> bool {
    transparent_paint(&r.style.fill, r.style.fill_opacity)
        || (r.style.stroke_width > 0.0 && transparent_paint(&r.style.stroke, r.style.stroke_opacity))
}

fn run_draws_art(r: &vectorcraft_doc::TextRun, sought: Sought) -> bool {
    r.inline.is_some()
        || matches!(r.style.fill, Paint::Pattern { .. })
        || (r.style.stroke_width > 0.0 && matches!(r.style.stroke, Paint::Pattern { .. }))
        || (sought == Sought::Transparency && transparent_run(r))
}

/// The laid-out outlines shared by appearance rows, character paints and brush expansion.
struct TextArt<'a> {
    text: Cow<'a, TextObject>,
    layout: Arc<TextLayout>,
    bars: Vec<(usize, BezPath)>,
}

impl<'a> TextArt<'a> {
    fn new(doc: &super::Document, t: &'a TextObject) -> Self {
        let (text, layout) = super::text_layout(doc, t);
        let bars = vectorcraft_text::decorations(&layout, vectorcraft_text::FontDb::global(), &text);
        Self { text, layout, bars }
    }

    fn outlines(&self) -> impl Iterator<Item = (usize, &BezPath)> {
        self.layout.glyphs.iter().chain(&self.layout.ruby).map(|g| (g.run, &g.outline)).chain(self.bars.iter().map(|(run, bar)| (*run, bar)))
    }

    /// The box in document space of the outlines of the runs that `painted` picks, and of the images of
    /// all runs, which draw whatever the paint is. Type far from the origin of its own space, where the
    /// file places it, grows by what rounds off there.
    fn painted_box(&self, painted: impl Fn(usize) -> bool) -> Option<Rect> {
        let xf = self.text.xf;
        let placed = |own: Rect, shown: Rect| super::nodes::placed_out(own, xf, shown);
        let outlines = self.outlines().filter(|(run, outline)| !outline.elements().is_empty() && painted(*run));
        let images = self.layout.glyphs.iter().filter_map(|g| g.placed_image());
        let images = images.map(|(image, place)| placed(place.transform_rect_bbox(image.rect()), (xf * place).transform_rect_bbox(image.rect())));
        outlines.map(|(_, outline)| placed(outline.bounding_box(), (xf * outline).bounding_box())).chain(images).reduce(|a, b| a.union(b))
    }

    /// Object appearance strokes are measured in document space.
    fn reaches(&self, page: Option<Rect>, reach: f64) -> bool {
        page.is_none_or(|page| {
            self.outlines().any(|(_, outline)| {
                !outline.elements().is_empty()
                    && super::exporter::rects_overlap(self.text.xf.transform_rect_bbox(outline.bounding_box()).inflate(reach, reach), page)
            })
        })
    }
}

/// What a [`Search`] looks for.
#[derive(Clone, Copy, PartialEq)]
enum Sought {
    /// Transparency of any kind.
    Transparency,
    /// A blend mode other than Normal that reaches the paper.
    Blending,
    /// Such a blend mode, or paint that overprints in the file and reaches the paper.
    Mixing,
    /// Only paint that overprints in the file and reaches the paper. It reaches it from a see-through
    /// object that does not isolate ([`Exporter::open_to_overprints`]).
    Overprinting,
}

/// A pattern can draw art wrapped from neighboring cells. Search it at its own size over a
/// rectangle much larger than the canvas, with finite width, height and area.
const TILE_PAGE: Rect = Rect::new(-1e100, -1e100, 1e100, 1e100);

/// The page in the space of art that `transform` places. An unrestricted tile search stays
/// unrestricted there.
fn source_page(page: Rect, transform: Affine) -> Rect {
    let page = if page == TILE_PAGE { TILE_PAGE } else { transform.inverse().transform_rect_bbox(page) };
    if page.area().is_finite() && [page.x0, page.y0, page.x1, page.y1].iter().all(|v| v.is_finite()) { page } else { TILE_PAGE }
}

/// The transforms of the pattern paints in art, compared with the ones they are written with under
/// the mounted origin.
#[derive(Clone, Copy, Default, PartialEq)]
enum PaintTransforms {
    /// Not known: the ones they are stored with or the rebased ones.
    #[default]
    Either,
    /// The ones they are stored with.
    Stored,
    /// The ones they are stored with, rebased to the mounted origin.
    Rebased,
}

/// Where an object is drawn.
#[derive(Clone, Copy, Default)]
struct At {
    /// The objects, symbols and patterns it is drawn under.
    depth: usize,
    /// The inline graphics it is drawn in.
    inline_depth: u32,
    /// Whether it is part of the brush art from which expansion removes brushed strokes and
    /// named art that draws them.
    in_brush: bool,
    /// The transforms its pattern paints are written with: the stored ones when it is searched on a
    /// page.
    paints: PaintTransforms,
    /// The page's whole area, which decides what the writer draws, in the space the object is searched
    /// in. `None` when it is searched without a page.
    area: Option<Rect>,
    /// Whether it may be drawn moved with the tile of a pattern ([`may_move_tiles`],
    /// [`may_move_object`]), its pattern paints and those of the source art it draws with it.
    moved: bool,
}

/// How the tiles of a pattern are written.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Tiles {
    /// As a tiling pattern.
    Cell,
    /// As tile instances in the space the tile's art is stored in.
    Instances,
    /// As tile instances whose placement may have them all drawn already placed ([`may_move_tiles`]).
    Moved,
}

impl At {
    fn inside(self) -> Self {
        Self { depth: self.depth + 1, ..self }
    }
}

type Images = HashMap<(usize, bool), Arc<ImageBlob>>;

/// Source art searched in one context: its address, inline depth, pattern depth, brush context,
/// whether it may be moved with a tile, the mounted origin's bits and how a pattern's tiles are
/// written.
type ArtKey = (usize, u32, u32, bool, bool, [u64; 2], Option<Tiles>);

enum Answer {
    Searching,
    Found,
    /// Not found by uses drawn at least this deep: 0 when the depth limit skipped nothing.
    NotFound(Images, usize),
}

/// A search of the objects on a page, and of the art they draw, for what is [`Sought`]. Pattern
/// tiles count as a whole when drawn on the page; placed art is searched where it is drawn.
struct Search<'s, 'a> {
    ex: &'s Exporter<'a>,
    written: Written<'s>,
    sought: Sought,
    mounted_origin: Vec2,
    /// Whether the searched page is only the part of the page's area that shows.
    cropped: bool,
    /// Whether the art of each symbol can outgrow its box ([`Self::outgrows_box`]), by its address.
    outgrown: HashMap<usize, bool>,
    pattern_depth: u32,
    /// Answers for source art.
    seen: HashMap<ArtKey, Answer>,
    /// Answers for source art in see-through objects of a search for [`Sought::Mixing`], where only
    /// [`Sought::Overprinting`] counts.
    seen_overprinting: HashMap<ArtKey, Answer>,
    /// Recursive uses skipped so far, which can make a negative answer incomplete.
    recursive_uses: usize,
    /// Objects, and cached searches that left some out, skipped so far for being drawn too deep.
    depth_cuts: usize,
    /// Which named art brush expansion leaves out.
    brushed: vectorcraft_brush::Known,
    /// Remaining work for materialized art, uncached definitions and named art image entries.
    left: usize,
    /// The symbol objects the page may still draw when it starts. An instance that holds more is
    /// left out of the page, so it does not count.
    room: u64,
    /// The objects in the art of each symbol, by its address.
    symbol_counts: HashMap<usize, u64>,
    /// The one paint of each pattern nested too deep for its tiles, by its address.
    stand_ins: HashMap<usize, Option<StandIn>>,
    /// Whether the one paint of a pattern counts too where its tiles may be too many to write.
    dense_stand_ins: bool,
    /// The images found whose pixels were not looked at yet, by the address of their bytes and
    /// whether they are written at 16 bits.
    images: Images,
    /// Discard White Overprint as the document sets it, once a white is found overprinting.
    discard_white: Option<DiscardWhite>,
}

impl<'s, 'a> Search<'s, 'a> {
    fn new(ex: &'s Exporter<'a>, sought: Sought, room: u64) -> Self {
        Self {
            ex,
            written: ex.written(),
            sought,
            mounted_origin: ex.mounted_origin,
            cropped: false,
            outgrown: HashMap::new(),
            pattern_depth: 0,
            seen: HashMap::new(),
            seen_overprinting: HashMap::new(),
            recursive_uses: 0,
            depth_cuts: 0,
            brushed: vectorcraft_brush::Known::new(),
            left: vectorcraft_doc::MAX_SYMBOL_NODES as usize,
            room,
            symbol_counts: HashMap::new(),
            stand_ins: HashMap::new(),
            dense_stand_ins: matches!(sought, Sought::Mixing | Sought::Overprinting),
            images: HashMap::new(),
            discard_white: None,
        }
    }

    /// Whether the document shows what is sought on the page that shows `area`, within
    /// [`Exporter::shown`].
    fn layers(&mut self, area: Rect) -> bool {
        // Mapping the paper back to the document can round an uncropped page short.
        const ROUNDING: f64 = 1e-6;
        let ex = self.ex;
        let shown = ex.shown.map_or(area, |shown| area.intersect(shown));
        self.cropped = !shown.inflate(ROUNDING, ROUNDING).contains_rect(area);
        let page = if self.cropped { shown } else { area };
        let at = At { area: Some(area), ..At::default() };
        ex.doc.layers.iter().any(|l| self.node(l, Some(page), at))
    }

    /// Whether `n`, or art it draws, shows what is sought on `page`. Without a page, the art is
    /// drawn elsewhere and its geometry can scale independently of stroke weights. Charged art
    /// counts as showing it once [`Self::left`] runs out.
    fn node(&mut self, n: &Node, page: Option<Rect>, at: At) -> bool {
        let at = if page.is_some() { At { paints: PaintTransforms::Stored, ..at } } else { at };
        if at.depth >= MAX_DRAWN_DEPTH || n.is_guide() || !self.written.writes(n) {
            self.depth_cuts += usize::from(at.depth >= MAX_DRAWN_DEPTH);
            return false;
        }
        let mut filtered;
        let n = if at.in_brush {
            let doc = self.ex.doc;
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
                && vectorcraft_brush::draws_brushed(doc, (false, symbol), &mut self.brushed)
            {
                return false;
            }
            let leaves_out = |paint: &Paint, known: &mut vectorcraft_brush::Known| matches!(paint, Paint::Pattern { pattern, .. } if vectorcraft_brush::draws_brushed(doc, (true, pattern), known));
            if vectorcraft_doc::swatches::node_paints(n).any(|paint| leaves_out(paint, &mut self.brushed)) {
                filtered = n.clone();
                for paint in vectorcraft_doc::swatches::node_paints_mut(&mut filtered) {
                    if leaves_out(paint, &mut self.brushed) {
                        *paint = Paint::None;
                    }
                }
                &filtered
            } else {
                n
            }
        } else {
            n
        };
        if self.shows(n) {
            return self.reaches(n, page, at)
                && self.brush_art_reaches(n, page, at)
                && match (&n.kind, page) {
                    (NodeKind::Text(t), Some(page)) => self.text_reaches(n, t, page, at),
                    (NodeKind::SymbolInstance { symbol, xf }, _) => self.instance_fits(n, symbol, *xf, page.is_some()),
                    _ => true,
                };
        }
        if self.keeps_inside(n) {
            return self.sought == Sought::Mixing && self.overprints_inside(n, page, at);
        }
        if !draws_art(n) {
            return false;
        }
        let inside = at.inside();
        if let NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } = &n.kind {
            return children.iter().any(|c| self.node(c, page, inside));
        }
        if !self.reaches(n, page, at) {
            return false;
        }
        match &n.kind {
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                let Some((clip, mut rest)) = vectorcraft_doc::split_clipping_path(children) else { return false };
                let paint = clip.clip_paint();
                if paint.background.is_some_and(|part| self.node(&part, page, inside)) {
                    return true;
                }
                // Without a region to clip by, only the background is drawn.
                let Some((outline, _)) = vectorcraft_effects::clip_outline(clip).filter(|(outline, _)| !outline.elements().is_empty()) else {
                    return false;
                };
                if [paint.fill, paint.stroke].into_iter().flatten().any(|part| self.node(&part, page, inside)) {
                    return true;
                }
                // A scaled instance can keep stroke weights that reach into the region.
                let region = outline.bounding_box();
                let page = page.map(|page| page.intersect(region));
                let inside = At { area: inside.area.map(|area| area.intersect(region)), ..inside };
                let has_area = |r: Rect| r.x0 < r.x1 && r.y0 < r.y1;
                has_area(region) && page.is_none_or(has_area) && rest.any(|c| self.node(c, page, inside))
            }
            // These draw their members in other places than the members' own.
            NodeKind::Repeat(_)
            | NodeKind::Blend { .. }
            | NodeKind::Envelope { .. }
            | NodeKind::Intertwine { .. }
            | NodeKind::SymbolInstance { .. }
            | NodeKind::PlacedDocument(_) => self.relocated(n, page, inside),
            NodeKind::Image(im) => self.image(n, im),
            NodeKind::Text(t) => n.type_path_shape().is_some_and(|shape| self.node(&shape, page, inside)) || self.text_art(n, t, page, at),
            _ => self.rows(n, page, inside, None),
        }
    }

    /// Whether what is sought stays inside `n`: it isolates blending, or it is see-through and only what
    /// overprints in it reaches the art below it.
    fn keeps_inside(&self, n: &Node) -> bool {
        match self.sought {
            Sought::Transparency => false,
            Sought::Blending | Sought::Mixing => self.stays_inside(n),
            Sought::Overprinting => n.isolate,
        }
    }

    /// Whether paint in `n`, a see-through object that nothing blends through, overprints what is below
    /// `n` ([`Exporter::open_to_overprints`]).
    fn overprints_inside(&mut self, n: &Node, page: Option<Rect>, at: At) -> bool {
        if n.isolate || n.opacity <= 0.0 || self.ex.plain_rgb || !self.ex.holds_groups() || !self.ex.groups_overprints() {
            return false;
        }
        self.sought = Sought::Overprinting;
        std::mem::swap(&mut self.seen, &mut self.seen_overprinting);
        let found = self.node(n, page, at);
        std::mem::swap(&mut self.seen, &mut self.seen_overprinting);
        self.sought = Sought::Mixing;
        found
    }

    /// Whether the object itself, apart from its members and the art it draws, shows what is sought.
    fn shows(&mut self, n: &Node) -> bool {
        // The type path and transparent character gradients are searched against their own geometry.
        let run_gradients = self.sought == Sought::Transparency && matches!(&n.kind, NodeKind::Text(t) if t.runs.iter().any(transparent_run));
        if n.type_path_shape().is_some() || run_gradients {
            let mut letters = n.clone();
            if let NodeKind::Text(t) = &mut letters.kind {
                t.type_path_paint = None;
                if run_gradients {
                    for r in &mut t.runs {
                        r.style.fill = Paint::None;
                        r.style.stroke = Paint::None;
                    }
                }
            }
            return self.shows(&letters);
        }
        match self.sought {
            // A layer written hidden shows what it shows when it is turned on.
            Sought::Transparency if !n.visible => {
                let mut layer = n.clone();
                layer.visible = true;
                layer.shows_own_transparency()
            }
            Sought::Transparency => n.shows_own_transparency(),
            // The art of symbols is searched where it is drawn ([`Self::relocated`]).
            Sought::Blending => own_blending(&self.ex.symbols, n),
            Sought::Mixing => {
                own_blending(&self.ex.symbols, n)
                    || (!draws_members(n) && if self.stays_inside(n) { n.opacity >= 1.0 && self.overprints_whole(n) } else { self.overprints(n) })
            }
            Sought::Overprinting => !draws_members(n) && if n.isolate { n.opacity >= 1.0 && self.overprints_whole(n) } else { self.overprints(n) },
        }
    }

    /// Whether what is sought stays inside the object in the file ([`isolates`]). An object that only
    /// isolates blending has no group in a PDF 1.3 file, so its paint overprints what is below it there.
    fn stays_inside(&self, n: &Node) -> bool {
        let symbols = &self.ex.symbols;
        let grouped = !self.ex.pdf13 || self.sought != Sought::Mixing;
        if grouped { isolates(symbols, n) } else { n.opacity < 1.0 && !n.blends_through_in(symbols) }
    }

    /// Whether the object is an image that overprints as a whole in the file.
    fn overprints_whole(&mut self, n: &Node) -> bool {
        let ex = self.ex;
        ex.overprint && n.colorize_overprints() && image_overprints_whole(n, self.discard_white(), &ex.doc.images)
    }

    /// Whether one of the object's fills, strokes or characters, or the color of an image,
    /// overprints in the file.
    fn overprints(&mut self, n: &Node) -> bool {
        let ex = self.ex;
        let image = matches!(n.kind, NodeKind::Image(_));
        // A symbol instance's fill stains its art and is not drawn.
        let rows = if matches!(n.kind, NodeKind::SymbolInstance { .. }) { &[][..] } else { &n.appearance.items[..] };
        rows.iter().any(|i| i.overprint() && (!image || image_row_draws(i)) && self.row_overprints(n, i))
            || ((ex.overprint || ex.darken_overprints) && matches!(&n.kind, NodeKind::Text(t) if self.type_overprints(t)))
            || (ex.overprint
                && n.colorize_overprints()
                && n.extras().colorize.as_deref().is_some_and(|p| !self.discards_white(p))
                && !refuses_colorize(n, &ex.doc.images))
    }

    /// Whether the overprinting fill or stroke `row` of `n` overprints where it is drawn
    /// ([`Exporter::overprinting`]), which one that only blends does not ([`mode_overprints`]). A brushed
    /// stroke does so on a plate through its brush art, in the inks of its own paint and not in the plate's
    /// gray, which can be white. Under a white stroke, the marks of the brush can decide
    /// ([`super::nodes::art_overprint_paint`]).
    fn row_overprints(&mut self, n: &Node, row: &AppearanceItem) -> bool {
        let ex = self.ex;
        if !row.visible() || row.opacity() <= 0.0 || !mode_overprints(row.blend()) {
            return false;
        }
        let mut paint = Cow::Borrowed(row.paint());
        if let AppearanceItem::Stroke(st) = row {
            if st.width <= 0.0 {
                return false;
            }
            if let Some(brush) = ex.brushes.stroke(ex.doc, st) {
                if ex.brush_plate.is_some() {
                    return !st.plate_source.as_deref().unwrap_or(&st.paint).is_none();
                }
                let marks = |white: &mut dyn FnMut(&Paint) -> bool| brush.marks_overprint(ex.doc, n, st, white);
                paint = art_overprint_paint(st, &mut |p| self.discards_white(p), marks);
            }
        }
        ex.overprint && !paint.is_none() && !self.discards_white(&paint)
    }

    /// Whether the characters, decorations or a list marker of `t` overprint. A run that paints no
    /// characters or decorations can overprint through its paragraph's list marker. Type in which color
    /// glyphs and inline graphics darken what is below them counts whether or not it has any.
    fn type_overprints(&mut self, t: &TextObject) -> bool {
        if t.runs.iter().any(|r| r.style.outlines_darken) {
            return true;
        }
        let mut may_overprint_marker = false;
        for r in t.runs.iter().filter(|r| self.style_overprints(&r.style)) {
            if run_paints(r) {
                return true;
            }
            may_overprint_marker = true;
        }
        if !may_overprint_marker || std::iter::once(&t.para).chain(&t.paras).all(|p| p.list.is_none()) {
            return false;
        }
        let (text, layout) = super::text_layout(self.ex.doc, t);
        marker_runs(&layout).any(|run| text.runs.get(run).is_some_and(|r| self.style_overprints(&r.style)))
    }

    /// Whether the fill or stroke of characters in style `c` overprints where they are drawn
    /// ([`Exporter::char_overprinting`]).
    fn style_overprints(&mut self, c: &vectorcraft_doc::CharStyle) -> bool {
        let ex = self.ex;
        let mut inks =
            |on, p: &Paint, opacity| ex.paint_shows(p, opacity) && character_overprints(on, p, ex.brush_plate.is_some(), |p| self.discards_white(p));
        inks(c.overprint_fill, &c.fill, c.fill_opacity) || (c.has_stroke() && inks(c.overprint_stroke, &c.stroke, c.stroke_opacity))
    }

    /// Whether paint `p` loses its overprint to Discard White Overprint.
    fn discards_white(&mut self, p: &Paint) -> bool {
        is_white(p) && self.discard_white().discards(p)
    }

    fn discard_white(&mut self) -> &DiscardWhite {
        let doc = self.ex.doc;
        self.discard_white.get_or_insert_with(|| DiscardWhite::of(doc))
    }

    /// Whether the object paints within `page`: a plain group or layer does where a member does. The
    /// writer draws what its box puts on the page's area, so on a cropped page an object whose art
    /// can outgrow its box counts by that area.
    fn reaches(&mut self, n: &Node, page: Option<Rect>, at: At) -> bool {
        let Some(page) = page else { return true };
        if let NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } = &n.kind {
            return children.iter().any(|c| self.written.writes(c) && self.reaches(c, Some(page), at));
        }
        if n.is_guide() {
            return false;
        }
        let Some(b) = self.ex.painted_box(n) else { return false };
        let meets = |page: Rect| b.x0 < page.x1 && page.x0 < b.x1 && b.y0 < page.y1 && page.y0 < b.y1;
        meets(page) || (self.cropped && at.area.is_none_or(meets) && self.outgrows_box(n))
    }

    /// Whether a path that [`Self::reaches`] the page does so where its paints and brush art lie. Its
    /// box leaves room on every side for the farthest that brush art can reach, and a clipping path can
    /// keep only such room. Other objects count by their box.
    fn brush_art_reaches(&self, n: &Node, page: Option<Rect>, at: At) -> bool {
        let ex = self.ex;
        let Some(page) = page else { return true };
        let plain = matches!(n.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && n.appearance.effects.is_empty();
        if !plain || vectorcraft_brush::reach(&ex.symbols, n) <= 0.0 {
            return true;
        }
        let page = if self.cropped { at.area.unwrap_or(TILE_PAGE) } else { page };
        let meets = |b: Option<Rect>| b.is_some_and(|b| super::exporter::rects_overlap(b, page));
        if meets(n.visual_bounds_with(&ex.symbols)) {
            return true;
        }
        let Some(bp) = vectorcraft_brush::node_bezpath(n) else { return true };
        n.appearance.items.iter().filter(|i| i.visible()).any(|i| {
            let AppearanceItem::Stroke(st) = i else { return false };
            let Some(brush) = ex.brushes.stroke(ex.doc, st) else { return false };
            let mut used = 0;
            let mut budget = vectorcraft_brush::BrushSymbolBudget::new(&mut used, ex.symbol_limit);
            let effects = |pieces| ex.brush_effects.measure(ex.doc, pieces);
            budget.effects = Some(&effects);
            let geometry = (self.mounted_origin, None);
            let (pieces, _) = vectorcraft_brush::without_counting_cuts(|| {
                vectorcraft_brush::drawing_pieces_with_budget(ex.doc, &brush, &bp, st, ex.brush_plate, geometry, &mut budget)
            });
            budget.left_out || pieces.iter().any(|piece| meets(ex.painted_box(piece)))
        })
    }

    /// Whether the object can paint outside the box it is measured by. The box bounds plain paths and
    /// images. It only estimates how far brush art reaches, and it can leave out type past its frame
    /// or path, the steps of a blend and the art of a placed file.
    fn outgrows_box(&mut self, n: &Node) -> bool {
        #[cfg(test)]
        BOX_CHECKS.with(|checks| checks.set(checks.get() + 1));
        if vectorcraft_brush::reach(&self.ex.symbols, n) > 0.0 {
            return true;
        }
        match &n.kind {
            NodeKind::Path { .. } | NodeKind::Compound { .. } | NodeKind::Image(_) => false,
            // The clip keeps its members inside its path.
            NodeKind::Layer { children, .. } | NodeKind::Group { children, .. } => {
                let shown = n.clipping_path().map_or(children.as_slice(), std::slice::from_ref);
                shown.iter().any(|c| self.outgrows_box(c))
            }
            NodeKind::SymbolInstance { symbol, .. } => {
                self.symbol_outgrows_box(symbol) || self.ex.symbols.symbol(symbol).is_some_and(|sym| paints_brushed_stroke(&sym.art, n))
            }
            _ => true,
        }
    }

    /// [`Self::outgrows_box`] for the art of the symbol `name`.
    fn symbol_outgrows_box(&mut self, name: &str) -> bool {
        let ex = self.ex;
        let Some(sym) = ex.symbols.symbol(name) else { return false };
        let address = std::ptr::from_ref(sym).addr();
        if let Some(outgrows) = self.outgrown.get(&address) {
            return *outgrows;
        }
        // A symbol that draws itself has no box that bounds it.
        self.outgrown.insert(address, true);
        let outgrows = self.outgrows_box(&sym.art);
        self.outgrown.insert(address, outgrows);
        outgrows
    }

    /// A text frame can span pages that have none of its painted text. Keep the frame's answer
    /// when effects or an unknown painted extent prevent a tighter measurement.
    fn text_reaches(&mut self, n: &Node, t: &TextObject, page: Rect, at: At) -> bool {
        // How far brush art reaches past the type is an estimate, so a cropped page counts it by the
        // page's area.
        let estimated = self.cropped
            && (vectorcraft_brush::reach(&self.ex.symbols, n) > 0.0
                || t.runs.iter().filter_map(|r| r.inline.as_ref()).any(|g| self.symbol_outgrows_box(&g.symbol)));
        let page = if estimated { at.area.unwrap_or(TILE_PAGE) } else { page };
        let meets = |bounds: Rect| {
            ![bounds.x0, bounds.y0, bounds.x1, bounds.y1].iter().all(|v| v.is_finite()) || super::exporter::rects_overlap(bounds, page)
        };
        if !n.appearance.effects.is_empty() || n.appearance.items.iter().any(|i| !i.effects().is_empty()) || n.extras().perspective.is_some() {
            return true;
        }
        // The room for brush art past the glyphs doesn't count what live effects in it add.
        if vectorcraft_effects::draws_live_brush_art(&self.ex.symbols, &self.ex.brushes, n) {
            return true;
        }
        if let Some(shape) = n.type_path_shape()
            && self.ex.painted_box(&shape).is_none_or(meets)
        {
            return true;
        }
        let art = TextArt::new(self.ex.doc, t);
        // Colour glyph art may paint beyond its geometric bounds.
        if art.layout.glyphs.iter().any(|g| g.colour.is_some()) {
            return true;
        }
        let xf = art.text.xf;
        let bounds = art.layout.ink_bounds_in(xf);
        let bounds = art.bars.iter().filter(|(_, bar)| !bar.elements().is_empty()).fold(bounds, |bounds, (_, bar)| {
            let bar = xf.transform_rect_bbox(bar.bounding_box());
            Some(bounds.map_or(bar, |b| b.union(bar)))
        });
        let reach = n.appearance.outset().max(art.text.char_paint_reach()) + vectorcraft_brush::reach(&self.ex.symbols, n);
        if bounds.is_none_or(|b| meets(b.inflate(reach, reach))) {
            return true;
        }
        // Inline layout bounds reserve the symbol's room, but its brushed strokes and other
        // painted art may extend further. Measure it where the writer places it.
        art.layout.inlines.iter().any(|ig| {
            let Some(g) = art.text.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { return true };
            let Some(sym) = self.ex.symbols.symbol(&g.symbol) else { return true };
            let mut node = (*sym.art).clone();
            let origin = self.mounted_origin;
            let source = vectorcraft_doc::placed_document::mounted_source_xf(n, xf, origin);
            self.ex.doc.inline_placement(&g.symbol, source.unwrap_or(xf) * ig.xf).place(&mut node);
            if source.is_some() {
                vectorcraft_doc::placed_document::rebase_mounted_art(&mut node, origin);
            } else {
                vectorcraft_doc::placed_document::rebase_materialized_art(&mut node, origin);
            }
            self.ex.painted_box(&node).is_none_or(|b| meets(b.inflate(reach, reach)))
        })
    }

    /// Search the source art first, then the art as drawn on the page if the source may show
    /// what is sought. Only images in the drawn art are retained for a page search.
    fn relocated(&mut self, n: &Node, page: Option<Rect>, at: At) -> bool {
        let doc = self.ex.doc;
        if let NodeKind::SymbolInstance { symbol, .. } = &n.kind
            && !self.has_room(symbol)
        {
            return false;
        }
        if let Some(page) = page {
            if !self.may_show(|search| search.relocated(n, None, at)) {
                return false;
            }
            return match &n.kind {
                NodeKind::SymbolInstance { symbol, xf } => {
                    let Some(sym) = self.ex.symbols.symbol(symbol) else { return false };
                    let art = &*Self::shown_art(&sym.art, n);
                    let source = vectorcraft_doc::placed_document::mounted_source_xf(n, *xf, self.mounted_origin);
                    let xf = source.unwrap_or(*xf);
                    let map = doc.symbol_slice_map(symbol, xf);
                    let count = map.map_or_else(|| art.count_with_masks() as u64, |m| m.most_placed(art, doc));
                    // Art placed through 9-slice guides needs room for the most objects it can make.
                    if map.is_some() && count > self.room {
                        return false;
                    }
                    let Some(left) = usize::try_from(count).ok().and_then(|count| self.left.checked_sub(count)) else { return true };
                    self.left = left;
                    let mut art = match map {
                        Some(m) => m.place(art, doc),
                        None => {
                            let mut art = art.clone();
                            art.transform(xf, false);
                            art
                        }
                    };
                    if source.is_some() {
                        vectorcraft_doc::placed_document::rebase_mounted_art(&mut art, self.mounted_origin);
                    } else {
                        vectorcraft_doc::placed_document::rebase_materialized_art(&mut art, self.mounted_origin);
                    }
                    self.root(&art, Some(page), At { in_brush: false, ..at })
                }
                NodeKind::PlacedDocument(p) => p.mounted_art(doc).is_some_and(|(art, transform, origin)| {
                    transform.determinant().abs() > 0.0
                        && self.with_origin(origin, |search| {
                            // Its art is drawn in its own space, wherever the file is placed.
                            let at = At { in_brush: false, moved: false, area: at.area.map(|area| source_page(area, transform)), ..at };
                            !search.charge(&art) || search.node(&art, Some(source_page(page, transform)), at)
                        })
                }),
                _ => vectorcraft_doc::live::with_generation_budget(super::nodes::generation_limit(), || {
                    let (art, painted) = vectorcraft_doc::symbol_overrides::with_source_inks(|| {
                        let mut art = if let Some(source) = &n.extras().mounted_live_source {
                            let mut art = vectorcraft_effects::expand_live_deep_mounted(doc, source, Vec2::ZERO, Affine::IDENTITY);
                            vectorcraft_doc::placed_document::rebase_mounted_art(&mut art, self.mounted_origin);
                            art
                        } else {
                            vectorcraft_effects::expand_live_deep_mounted(doc, n, self.mounted_origin, Affine::IDENTITY)
                        };
                        let painted = vectorcraft_effects::paint_groups(Some(doc), &mut art);
                        (art, painted)
                    });
                    !painted || !self.charge(&art) || art.children().into_iter().flatten().any(|c| self.node(c, Some(page), at))
                }),
            };
        }
        // A live object's expansion can keep or rebase the transforms of its members.
        let at = self.source_at(at, PaintTransforms::Either);
        match &n.kind {
            // Blend steps can expose hidden key art and interpolate hidden appearance rows.
            // Envelopes can also introduce opacity masks when warping images.
            NodeKind::Blend { .. } | NodeKind::Envelope { .. } => true,
            NodeKind::Repeat(r) => r.repeated().iter().any(|c| self.node(c, None, at)),
            NodeKind::SymbolInstance { symbol, .. } => self.symbol(symbol, Self::changes_symbol(n).then_some(n), At { in_brush: false, ..at }),
            NodeKind::PlacedDocument(p) => {
                // The art of a placed file is mounted already rebased to its origin, and is drawn in
                // its own space, wherever the file is placed.
                let at = At { in_brush: false, moved: false, paints: PaintTransforms::Stored, ..at };
                doc.mounted_placement(p).is_some_and(|read| {
                    self.named(Arc::as_ptr(read).addr(), at, None, |search| {
                        p.mounted_art(doc)
                            .is_some_and(|(art, _, origin)| !search.charge(&art) || search.with_origin(origin, |search| search.node(&art, None, at)))
                    })
                })
            }
            _ => n.children().into_iter().flatten().any(|c| self.node(c, None, at)),
        }
    }

    /// The context for source art whose pattern paints are written with the transforms `paints`
    /// under a mounted origin. Without one, no art is rebased.
    fn source_at(&self, at: At, paints: PaintTransforms) -> At {
        At { paints: if self.mounted_origin == Vec2::ZERO { PaintTransforms::Stored } else { paints }, ..at }
    }

    /// Search art rebased to a different source origin.
    fn with_origin(&mut self, origin: Vec2, search: impl FnOnce(&mut Self) -> bool) -> bool {
        let outer = std::mem::replace(&mut self.mounted_origin, origin);
        let found = search(self);
        self.mounted_origin = outer;
        found
    }

    /// Search source art without retaining images that may be absent from the drawn art.
    fn may_show(&mut self, search: impl FnOnce(&mut Self) -> bool) -> bool {
        let images = std::mem::take(&mut self.images);
        let found = search(self) || !self.images.is_empty();
        self.images = images;
        found
    }

    /// Whether an instance of the symbol `name` can fit in the page's symbol objects, wherever it
    /// is placed: placing the art makes at least as many objects as the art holds.
    fn has_room(&mut self, name: &str) -> bool {
        let Some(sym) = self.ex.symbols.symbol(name) else { return false };
        let count = *self.symbol_counts.entry(std::ptr::from_ref(sym).addr()).or_insert_with(|| sym.art.count() as u64);
        count <= self.room
    }

    /// Whether the instance `n` of the symbol `name` fits in the page's symbol objects. Only an
    /// instance on the page (`placed`) has the transform `xf` it is drawn with, which decides how
    /// many objects 9-slice guides cut its art into.
    fn instance_fits(&mut self, n: &Node, name: &str, xf: Affine, placed: bool) -> bool {
        if !self.has_room(name) {
            return false;
        }
        let ex = self.ex;
        let (true, Some(sym)) = (placed, ex.symbols.symbol(name)) else { return true };
        let xf = vectorcraft_doc::placed_document::mounted_source_xf(n, xf, self.mounted_origin).unwrap_or(xf);
        ex.doc.symbol_slice_map(name, xf).is_none_or(|map| map.most_placed(&Self::shown_art(&sym.art, n), ex.doc) <= self.room)
    }

    /// The art of a symbol as the instance `n` shows it.
    fn shown_art<'n>(art: &'n Node, n: &Node) -> Cow<'n, Node> {
        if Self::changes_symbol(n) { Cow::Owned(instance_art(art, n)) } else { Cow::Borrowed(art) }
    }

    /// Whether the exporter uses modified symbol art for this instance.
    fn changes_symbol(n: &Node) -> bool {
        !n.extras().symbol_overrides.is_empty() || n.extras().repeater_color.is_some() || stain(n).is_some() || scales_art_strokes(n)
    }

    /// Search named art once at the same inline and pattern depths and brush context. Art drawn
    /// under another mounted origin, or moved with a tile, is searched separately, because symbols and
    /// brushes in it can be rebased, and so is a pattern whose `tiles` are written another way.
    fn named(&mut self, address: usize, at: At, tiles: Option<Tiles>, search: impl FnOnce(&mut Self) -> bool) -> bool {
        // Adding 0 makes a negative zero positive.
        let origin = [self.mounted_origin.x, self.mounted_origin.y].map(|v| (v + 0.0).to_bits());
        let key = (address, at.inline_depth, self.pattern_depth, at.in_brush, at.moved, origin, tiles);
        match self.seen.get(&key) {
            Some(Answer::Searching) => {
                self.recursive_uses += 1;
                return false;
            }
            Some(Answer::Found) => return true,
            Some(Answer::NotFound(images, depth)) if at.depth >= *depth => {
                self.depth_cuts += usize::from(*depth > 0);
                let Some(left) = self.left.checked_sub(images.len()) else { return true };
                self.left = left;
                for (key, blob) in images.iter() {
                    self.images.entry(*key).or_insert_with(|| blob.clone());
                }
                return false;
            }
            // A use drawn less deep may show what the depth limit skipped.
            Some(Answer::NotFound(..)) | None => {}
        }
        self.seen.insert(key, Answer::Searching);
        let outer = std::mem::take(&mut self.images);
        let before = self.recursive_uses;
        let cuts = self.depth_cuts;
        let found = search(self);
        let images = std::mem::replace(&mut self.images, outer);
        let cache = !found && self.recursive_uses == before;
        let cost = images.len().saturating_mul(if cache { 2 } else { 1 });
        let Some(left) = self.left.checked_sub(cost) else {
            self.seen.insert(key, Answer::Found);
            return true;
        };
        self.left = left;
        for (key, blob) in images.iter() {
            self.images.entry(*key).or_insert_with(|| blob.clone());
        }
        if found {
            self.seen.insert(key, Answer::Found);
        } else if cache {
            let depth = if self.depth_cuts == cuts { 0 } else { at.depth };
            self.seen.insert(key, Answer::NotFound(images, depth));
        } else {
            // An enclosing definition may find what a recursive use skipped. A later search
            // outside that definition needs its own answer, so only cache complete misses.
            self.seen.remove(&key);
        }
        found
    }

    /// Charge searches of materialized art and uncached definitions to the shared work limit.
    /// Exceeding the limit counts as finding what is sought.
    fn charge(&mut self, art: &Node) -> bool {
        let Some(left) = self.left.checked_sub(art.count_with_masks()) else { return false };
        self.left = left;
        true
    }

    /// [`Self::node`] for the art of a definition, which is drawn even when its root object is hidden.
    fn root(&mut self, art: &Node, page: Option<Rect>, at: At) -> bool {
        if art.visible {
            return self.node(art, page, at);
        }
        let mut shown = art.clone();
        shown.visible = true;
        self.node(&shown, page, at)
    }

    /// Whether the art of the symbol `name`, as `instance` changes it, if any, shows what is sought.
    fn symbol(&mut self, name: &str, instance: Option<&Node>, at: At) -> bool {
        // The writer rebases the art of every instance, those in tile instances included.
        let at = self.source_at(at, PaintTransforms::Rebased);
        let Some(sym) = self.ex.symbols.symbol(name) else { return false };
        if let Some(n) = instance {
            if !self.charge(&sym.art) {
                return true;
            }
            return self.root(&instance_art(&sym.art, n), None, at);
        }
        self.named(std::ptr::from_ref(sym).addr(), at, None, |search| !search.charge(&sym.art) || search.root(&sym.art, None, at))
    }

    /// Whether appearance rows, color glyphs, laid-out character paints or inline graphic art show
    /// what is sought on the page. Brush expansion leaves inline graphics in place.
    fn text_art(&mut self, n: &Node, t: &TextObject, page: Option<Rect>, at: At) -> bool {
        let rows = n.appearance.items.iter().filter(|i| i.visible()).any(|i| match i {
            AppearanceItem::Fill(fl) => matches!(fl.paint, Paint::Pattern { .. }),
            AppearanceItem::Stroke(st) => !st.paint.is_none() && st.width > 0.0 && (matches!(st.paint, Paint::Pattern { .. }) || st.brush.is_some()),
        });
        let art = TextArt::new(self.ex.doc, t);
        let inside = at.inside();
        if rows && self.rows(n, page, inside, Some(&art)) {
            return true;
        }
        // Rebasing type leaves the paints of its characters and color glyphs in text space.
        let inside = At { paints: PaintTransforms::Stored, ..inside };
        if self.color_glyphs(&art, page, At { in_brush: false, ..inside }) {
            return true;
        }
        if !t.runs.iter().any(|r| run_draws_art(r, self.sought)) {
            return false;
        }
        let TextArt { text, layout, .. } = &art;
        let meets = |bounds: Rect| page.is_none_or(|page| super::exporter::rects_overlap(text.xf.transform_rect_bbox(bounds), page));
        let paints = |search: &mut Self, run: usize, outline: &BezPath| {
            let Some(r) = text.runs.get(run) else { return false };
            if outline.elements().is_empty() {
                return false;
            }
            let bounds = outline.bounding_box();
            // Cover projecting caps and miter spikes, including an outside-aligned stroke.
            let reach = (r.style.stroke_width + r.style.stroke.contour_outset()) * r.style.stroke_miter_limit.max(std::f64::consts::SQRT_2);
            let paint = |search: &mut Self, p: &Paint, opacity: f32| {
                (search.sought == Sought::Transparency && transparent_paint(p, opacity)) || search.paint(p, opacity, inside)
            };
            // An outward contour gradient paints around the outline.
            let outset = r.style.fill.contour_outset();
            (meets(bounds.inflate(outset, outset)) && paint(search, &r.style.fill, r.style.fill_opacity))
                || (r.style.stroke_width > 0.0 && meets(bounds.inflate(reach, reach)) && paint(search, &r.style.stroke, r.style.stroke_opacity))
        };
        if art.outlines().any(|(run, outline)| paints(self, run, outline)) {
            return true;
        }
        if at.inline_depth >= MAX_INLINE_DEPTH {
            return false;
        }
        let at = At { depth: 0, inline_depth: at.inline_depth + 1, area: at.area, moved: at.moved, ..At::default() };
        layout.inlines.iter().any(|ig| {
            let Some(g) = text.runs.get(ig.run).and_then(|r| r.inline.as_ref()) else { return false };
            let Some(page) = page else { return self.symbol(&g.symbol, None, at) };
            if !self.may_show(|search| search.symbol(&g.symbol, None, at)) {
                return false;
            }
            let Some(sym) = self.ex.symbols.symbol(&g.symbol) else { return false };
            if !self.charge(&sym.art) {
                return true;
            }
            let mut art = (*sym.art).clone();
            let origin = self.mounted_origin;
            let source = vectorcraft_doc::placed_document::mounted_source_xf(n, text.xf, origin);
            self.ex.doc.inline_placement(&g.symbol, source.unwrap_or(text.xf) * ig.xf).place(&mut art);
            if source.is_some() {
                vectorcraft_doc::placed_document::rebase_mounted_art(&mut art, origin);
            } else {
                vectorcraft_doc::placed_document::rebase_materialized_art(&mut art, origin);
            }
            self.root(&art, Some(page), at)
        })
    }

    /// Whether the color glyphs of `text` on the page (bitmaps, COLR layers and SVG art, which
    /// paint themselves whatever the character paints) show what is sought. Glyphs that share their
    /// art have it searched once before it is placed.
    fn color_glyphs(&mut self, text: &TextArt<'_>, page: Option<Rect>, at: At) -> bool {
        let xf = text.text.xf;
        // Type that its transform flattens shows no bitmaps, and the writer leaves out its COLR and
        // SVG art.
        if xf.determinant() == 0.0 {
            return false;
        }
        let meets = |to_doc: Affine, bounds: Rect| page.is_none_or(|page| super::exporter::rects_overlap(to_doc.transform_rect_bbox(bounds), page));
        // Whether each art may show what is sought.
        let mut arts: HashMap<*const Node, bool> = HashMap::new();
        text.layout.glyphs.iter().any(|g| {
            if let Some((image, to_text)) = g.placed_image()
                && meets(xf * to_text, image.rect())
                && self.pixels(&image.blob, self.ex.sixteen_bit)
            {
                return true;
            }
            let Some(art) = &g.colour else { return false };
            let shows = *arts.entry(Arc::as_ptr(art)).or_insert_with(|| {
                let source = |search: &mut Self| !search.charge(art) || search.root(art, None, at);
                // Without a page, the images in the art are kept for the search it is part of.
                if page.is_some() { self.may_show(source) } else { source(self) }
            });
            let Some(page) = page.filter(|_| shows) else { return shows };
            // The writer places the art in text space, which scales its strokes evenly, and draws it
            // from there, where an uneven transform stretches them.
            let at = At { area: at.area.map(|area| source_page(area, xf)), ..at };
            g.placed_colour(Affine::IDENTITY).is_some_and(|art| {
                self.ex.painted_box(&art).is_none_or(|bounds| meets(xf, bounds))
                    && (!self.charge(&art) || self.root(&art, Some(source_page(page, xf)), at))
            })
        })
    }

    /// Whether the tiles and brush art of the object's fills and strokes show what is sought on
    /// `page`, or when drawn elsewhere without one.
    fn rows(&mut self, n: &Node, page: Option<Rect>, at: At, text: Option<&TextArt<'_>>) -> bool {
        // A paint at opacity 0 draws nothing that blends or overprints.
        let shown = self.sought == Sought::Transparency;
        let path = std::cell::LazyCell::new(|| if text.is_none() { plain_path_box(n) } else { None });
        // A row of a path counts where it paints, within `reach` of the path. The box of the object holds
        // all of them.
        let path_reaches = |reach: f64| page.is_none_or(|page| (*path).is_none_or(|path| rects_share_area(path.inflate(reach, reach), page)));
        n.appearance.items.iter().filter(|i| i.visible() && (shown || i.opacity() > 0.0)).any(|i| match i {
            AppearanceItem::Fill(fl) => {
                matches!(fl.paint, Paint::Pattern { .. })
                    && text.is_none_or(|text| text.reaches(page, 0.0))
                    && (!fl.effects.is_empty() || path_reaches(0.0))
                    && self.paint(&fl.paint, fl.opacity, at)
            }
            // Brush art counts where its pieces are.
            AppearanceItem::Stroke(st) => {
                !st.paint.is_none()
                    && st.width > 0.0
                    && (st.brush.is_some() || (matches!(st.paint, Paint::Pattern { .. }) && (!st.effects.is_empty() || path_reaches(st.reach()))))
                    && self.stroke(n, st, page, at, text)
            }
        })
    }

    /// Whether the tiles of a stroke's paint, or the brush art drawn in its place, show what is
    /// sought. Brush pieces count where the stroke places them on the page. Art drawn elsewhere
    /// can scale independently of stroke weights. The brush art of a translucent stroke is drawn
    /// in an isolated group, unless it overprints and does not blend ([`Exporter::pieces_blend`]).
    fn stroke(&mut self, n: &Node, st: &StrokeLayer, page: Option<Rect>, at: At, text: Option<&TextArt<'_>>) -> bool {
        let brush = if at.in_brush { None } else { self.ex.brushes.stroke(self.ex.doc, st) };
        let Some(brush) = brush else {
            return matches!(st.paint, Paint::Pattern { .. })
                && text.is_none_or(|text| text.reaches(page, st.reach()))
                && self.paint(&st.paint, st.opacity, at);
        };
        if self.sought != Sought::Transparency && st.opacity < 1.0 && self.ex.brush_plate.is_none() {
            return false;
        }
        // Bristle and calligraphic pieces copy the stroke's paint as it is written. The writer rebases
        // the art of the other brushes.
        let source_at = At { in_brush: true, ..self.source_at(at, PaintTransforms::Rebased) };
        let source_art = |search: &mut Self| match &brush.kind {
            BrushKind::Bristle(_) if search.sought == Sought::Transparency => true,
            // Bristle opacity can round to 1.0 in calli::bristle, including with stroke overrides.
            BrushKind::Bristle(b) if page.is_none() => {
                let opacity = if !st.brush_options.is_empty()
                    && let Ok(edited) = brush.with_stroke_options(&st.brush_options)
                    && let BrushKind::Bristle(b) = edited.kind
                {
                    b.opacity
                } else {
                    b.opacity
                };
                (opacity.clamp(1.0, 100.0) / 100.0) as f32 >= 1.0 && search.paint(&st.paint, 1.0, at)
            }
            BrushKind::Bristle(_) | BrushKind::Calligraphic(_) => search.paint(&st.paint, 1.0, at),
            // The lookup keeps the brush, so its address stays its own.
            _ => search.named(Arc::as_ptr(&brush).addr(), source_at, None, |search| {
                brush.art().into_iter().any(|art| !search.charge(art) || search.node(art, None, source_at))
            }),
        };
        let Some(page) = page else { return source_art(self) };
        if !self.may_show(source_art) {
            return false;
        }
        let mut text_source = None;
        let bp = if let Some(text) = text {
            let bp = vectorcraft_effects::whole_type_outline(&text.layout, &text.bars, &n.appearance.items).into_stroke();
            text_source = vectorcraft_doc::placed_document::mounted_source_xf(n, text.text.xf, self.mounted_origin).map(|xf| xf * &bp);
            text.text.xf * bp
        } else if let Some(bp) = vectorcraft_brush::node_bezpath(n) {
            bp
        } else {
            return source_art(self);
        };
        let source = text_source.as_ref().or_else(|| {
            n.extras().mounted_stroke_path.as_deref().filter(|(_, rebased)| rebased.elements() == bp.elements()).map(|(source, _)| source)
        });
        let mut used = 0;
        let mut budget = vectorcraft_brush::BrushSymbolBudget::new(&mut used, self.ex.symbol_limit);
        let effects = |pieces| self.ex.brush_effects.measure(self.ex.doc, pieces);
        budget.effects = Some(&effects);
        let geometry = (self.mounted_origin, source);
        let (pieces, _) = vectorcraft_brush::without_counting_cuts(|| {
            vectorcraft_brush::drawing_pieces_with_budget(self.ex.doc, &brush, &bp, st, self.ex.brush_plate, geometry, &mut budget)
        });
        pieces.iter().any(|piece| !self.charge(piece) || self.node(piece, Some(page), at))
    }

    /// Whether the tiles of a pattern paint show what is sought. A tiling pattern draws its cell as
    /// a non-isolated group (ISO 32000-1, 11.6.7), so blending in the tiles reaches the art below.
    /// A pattern written as its tile instances isolates their blending when its opacity is below 1, or
    /// overprints without a group when they don't blend ([`Exporter::instances_blend`]).
    fn paint(&mut self, p: &Paint, opacity: f32, at: At) -> bool {
        let Paint::Pattern { pattern, xf } = p else { return false };
        let Some(def) = self.ex.doc.pattern(pattern) else { return false };
        // No tile covers the painted area under a transform without an inverse.
        if !xf.inverse().is_finite() {
            return false;
        }
        if def.nests_too_deep(*xf, self.pattern_depth) {
            return self.stand_in(def, opacity);
        }
        let stored = || writes_tiling(def, *xf);
        let rebased = || writes_tiling(def, Affine::translate(-self.mounted_origin) * *xf);
        let (tiling, rebased_tiling) = match at.paints {
            // Moving it with a tile can give any transform, so it may be written either way, unless no
            // transform makes it a tiling pattern: its period is too large.
            _ if at.moved => (stored(), !stored() && writes_tiling(def, Affine::IDENTITY)),
            PaintTransforms::Either => (stored(), rebased()),
            PaintTransforms::Stored => (stored(), stored()),
            PaintTransforms::Rebased => (rebased(), rebased()),
        };
        let at = At { in_brush: false, ..at };
        if tiling || rebased_tiling {
            // A cell whose copies aren't looked for is never written.
            let cell = !self.ex.period_copies.refused(def) && self.tiles(def, Tiles::Cell, at);
            if cell || (self.ex.may_be_one_paint(def) && self.stand_in(def, opacity)) {
                return true;
            }
        }
        let blending = self.sought != Sought::Transparency;
        // Search tile instances if neither transform writes a tiling pattern, or if only one does
        // and blending or overprinting is sought, since the patterns in tiles that are moved may be
        // written another way, which affects which of it is isolated.
        let expanded = (!tiling && !rebased_tiling) || (blending && tiling != rebased_tiling);
        if !expanded {
            return false;
        }
        // A fill of too many tiles is written as one paint, which no group of the tiles isolates.
        if self.dense_stand_ins && self.stand_in(def, opacity) {
            return true;
        }
        if blending && opacity < 1.0 {
            return false;
        }
        let form = if at.moved || may_move_tiles(*xf) { Tiles::Moved } else { Tiles::Instances };
        self.tiles(def, form, at)
    }

    /// Whether the one paint written for a fill of `def` at `opacity`, nested too deep or too dense for
    /// its tiles, shows what is sought. It overprints as its art does
    /// ([`Exporter::stand_in_overprints`]), and blends as its art does only where the fill is opaque. The
    /// search of its art for that paint is made once, and charged as [`Self::charge`] does.
    fn stand_in(&mut self, def: &PatternDef, opacity: f32) -> bool {
        let ex = self.ex;
        let found = match self.stand_ins.entry(std::ptr::from_ref(def).addr()) {
            Entry::Occupied(known) => known.into_mut(),
            Entry::Vacant(unknown) => {
                let Some(left) = self.left.checked_sub(def.stand_in_work()) else { return true };
                self.left = left;
                unknown.insert(def.stand_in_paint(ex.brush_plate.is_some(), &|st| ex.brushes.stroke(ex.doc, st).is_some()))
            }
        };
        let Some(found) = found.as_ref().filter(|found| !found.paint.is_none()) else { return false };
        let blends = opacity >= 1.0 && found.blend != BlendMode::Normal;
        let overprints = ex.overprint && ex.stand_in_overprints(found);
        let discard_white = &mut self.discard_white;
        let mut discards = |p: &Paint| is_white(p) && discard_white.get_or_insert_with(|| DiscardWhite::of(ex.doc)).discards(p);
        match self.sought {
            Sought::Transparency => blends || found.opacity < 1.0,
            Sought::Blending => blends,
            Sought::Mixing => blends || (overprints && !discards(&found.paint)),
            Sought::Overprinting => overprints && !discards(&found.paint),
        }
    }

    /// Whether the tiles of `def`, written as `form`, show what is sought. They are one level of
    /// pattern nesting.
    fn tiles(&mut self, def: &PatternDef, form: Tiles, at: At) -> bool {
        let expanded = form != Tiles::Cell;
        self.named(std::ptr::from_ref(def).addr(), at, Some(form), |search| {
            search.pattern_depth += 1;
            // Hidden objects of a tile are not written.
            let found = def.art.iter().filter(|art| art.visible).any(|art| {
                // Each object of a tile is drawn about its own origin, whatever origin the art around
                // the tile is rebased to.
                let origin = tile_origin(def.tile, art, &search.ex.symbols);
                let may_move = form == Tiles::Moved || may_move_object(def, art, origin, !expanded, &search.ex.symbols);
                // Expanded tiles are placed with the paint's transform, and their pattern paints move to
                // the object's origin when they are written. The art of a cell is searched as it is
                // drawn there, already moved.
                let paints = if expanded && origin != Vec2::ZERO { PaintTransforms::Rebased } else { PaintTransforms::Stored };
                let at = At { paints, area: Some(TILE_PAGE), moved: may_move, ..at };
                let moved = (!expanded && origin != Vec2::ZERO).then(|| drawn_about(Node::clone(art), origin));
                let page = (!expanded).then_some(TILE_PAGE);
                search.with_origin(origin, |search| !search.charge(art) || search.node(moved.as_ref().unwrap_or(art), page, at))
            });
            search.pattern_depth -= 1;
            found
        })
    }

    /// [`Self::pixels`] of image `im` of `n`, as it is shown.
    fn image(&mut self, n: &Node, im: &ImageObject) -> bool {
        let shown = self.ex.doc.shown_image(n, im);
        let Some(blob) = self.ex.doc.image_blob(&shown) else { return false };
        // Opaque colorization writes the image's own alpha at 8 bits.
        let colorized = n.colorize_opaque() && matches!(n.extras().colorize.as_deref(), Some(Paint::Solid { .. })) && blob.takes_colorize();
        self.pixels(blob, self.ex.sixteen_bit && !colorized)
    }

    /// Whether the image in `blob`, written at 16 bits when `sixteen_bit`, is known to have
    /// see-through pixels, which are written as a soft mask. An image not looked at yet is added to
    /// [`Self::images`].
    fn pixels(&mut self, blob: &ImageBlob, sixteen_bit: bool) -> bool {
        if self.sought != Sought::Transparency {
            return false;
        }
        let key = (Arc::as_ptr(&blob.bytes).addr(), sixteen_bit);
        if let Some((_, shows)) = self.ex.see_through.get(&key) {
            return *shows;
        }
        self.images.entry(key).or_insert_with(|| Arc::new(blob.clone()));
        false
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{Affine, Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, NodeId, Symbol};

    use super::super::Document;
    use super::*;

    /// Mounts a placed file that shows the 40 by 20 `frame` of `art` and adds it to `d` at the origin.
    fn place(d: &mut Document, key: String, source: Document, art: Node, frame: Rect) {
        let placed = vectorcraft_doc::PlacedDocument {
            link: vectorcraft_doc::LinkInfo::new("/art/placed.vectorcraft"),
            key,
            bounding: false,
            page_box: vectorcraft_doc::placed_document::PageBox::Crop,
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        let blob = ImageBlob::new("application/json", vec![]);
        vectorcraft_doc::placed_document::prime(&placed, blob.bytes.clone(), (source, art, frame));
        d.images.insert(placed.key.clone(), blob);
        d.mount_placed_resources([placed.clone()]);
        let id = d.alloc_id();
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::PlacedDocument(Box::new(placed)))).unwrap();
    }

    /// A square from x = 10 to 50 filled with `paint`.
    fn painted(paint: Paint) -> Node {
        Node::path(NodeId(0), shapes::rectangle(Rect::new(10.0, 0.0, 50.0, 20.0)), Appearance::basic(paint, Paint::None, 0.0))
    }

    /// An instance of a symbol "Art" added to `d`, a square painted at 50% with the pattern "Tile",
    /// placed `x` pt to the right. Its tile multiplies. A tiling pattern does not isolate that
    /// blending, and tile instances do.
    fn tiled_symbol(d: &mut Document, x: f64) -> Node {
        let multiplied = Node { blend: BlendMode::Multiply, ..painted(Paint::solid(Color::BLACK)) };
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(multiplied)]));
        let mut art = painted(Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((x, 0.0)) });
        art.appearance.fill_mut().unwrap().opacity = 0.5;
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(art) });
        Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY })
    }

    /// Searching a page for the art of a brush stroke cut at its limit counts no cut: writing the art does.
    #[test]
    fn a_search_of_brush_art_counts_no_cut_stroke() {
        use craft_geom::{Anchor, PathData, SubPath};
        use vectorcraft_brush::{Brush, Scatter, store, strokes_cut};
        use vectorcraft_doc::OpacityMask;

        let square = shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0));
        let mut art = Node::path(NodeId(0), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        art.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        // The disabled mask paints nothing, and its anchors count toward the limit: about 200 copies reach it.
        let anchors = (0..10_000).map(|i| Anchor::corner((f64::from(i % 100) / 100.0, f64::from(i / 100) / 100.0).into())).collect();
        let mask = Node::path(NodeId(0), PathData::single(SubPath::new(anchors, false)), Appearance::default_art());
        art.extras_mut().mask = Some(Box::new(OpacityMask { disabled: true, linked: false, ..OpacityMask::new(mask, true) }));
        let mut d = Document::new(100.0, 400.0);
        store(&mut d, &[Brush { name: "Stamp".into(), kind: BrushKind::Scatter(Scatter { art, spacing: (20.0, 20.0), ..Default::default() }) }]);
        let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        look.stroke_mut().unwrap().brush = Some("Stamp".into());
        let line = Node::path(NodeId(1), shapes::line((10.0, 20.0).into(), (90.0, 20.0).into()), look);

        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
        let (near, far) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(0.0, 300.0, 100.0, 400.0));
        let before = strokes_cut();
        let stroke = line.appearance.stroke().unwrap();
        let blends = [near, far].map(|page| search.stroke(&line, stroke, Some(page), At::default(), None));
        assert_eq!((blends, strokes_cut() - before), ([true, false], 0), "the stroke's art");
        assert_eq!((search.brush_art_reaches(&line, Some(far), At::default()), strokes_cut() - before), (false, 0), "its reach");
    }

    /// A writer that draws overprinting characters with Darken does not isolate a see-through group that
    /// holds some, nor see-through type of its own, so that they meet the ink below.
    #[test]
    fn darkened_characters_keep_a_see_through_group_open() {
        let d = Document::new(100.0, 100.0);
        let set = crate::PdfSettings::default();
        for overprint_fill in [false, true] {
            let style = vectorcraft_doc::CharStyle { fill: Paint::solid(Color::BLACK), overprint_fill, ..Default::default() };
            let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(20.0, 40.0), "A", style);
            let text = Node { opacity: 0.5, ..Node::new(NodeId(1), NodeKind::Text(Box::new(text))) };
            let inside = Node { opacity: 1.0, ..text.clone() };
            let group = Node { opacity: 0.5, ..Node::group(NodeId(2), vec![Arc::new(inside)]) };
            for darken in [false, true] {
                let mut ex = Exporter::new(&d, &set);
                ex.set_darken_overprints(darken);
                let found = [&text, &group].map(|n| isolates(&ex.symbols, n));
                assert_eq!(found, [!(overprint_fill && darken); 2], "overprint {overprint_fill}, darken {darken}");
            }
        }
    }

    /// Moving a placed file's art to its own origin can bring a pattern paint in a symbol within the
    /// PDF number limits, which writes the pattern as a tiling pattern.
    #[test]
    fn a_placed_files_origin_counts_for_the_pattern_paints_in_its_symbols() {
        for (x, blends) in [(1e9 + 5.0, true), (2e9, false)] {
            let mut source = Document::new(60.0, 20.0);
            let instance = tiled_symbol(&mut source, x);
            let mut d = Document::new(200.0, 200.0);
            let art = Node::group(NodeId(0), vec![Arc::new(instance)]);
            place(&mut d, format!("placed-origin-{x}"), source, art, Rect::new(10.0, 0.0, 50.0, 20.0));
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            let page = Rect::new(0.0, 0.0, 40.0, 20.0);
            assert_eq!(ex.blends_with_paper(page, vectorcraft_doc::MAX_SYMBOL_NODES), blends, "pattern paint moved by {x}");
        }
    }

    /// A mounted origin can change whether a pattern in a symbol is written as tile instances when
    /// its transform crosses the PDF number limits. A pattern in a tile instance, which is drawn in
    /// the tile's own space, keeps its transform.
    #[test]
    fn art_under_a_mounted_origin_is_searched_apart() {
        // Each origin brings the pattern paint back within the limits, leaves it past them or takes it
        // past them.
        for (x, origin, unmoved, moved) in [(1e9 + 5.0, 10.0, false, true), (2e9, 10.0, false, false), (1e9 - 5.0, -10.0, true, false)] {
            let mut d = Document::new(200.0, 200.0);
            let instance = tiled_symbol(&mut d, x);
            d.patterns.push(PatternDef::new("Tiles", vec![Arc::new(instance)]));
            // A transform past the PDF number limits writes the pattern as tile instances.
            let tiles = Paint::Pattern { pattern: "Tiles".into(), xf: Affine::translate((2e9, 0.0)) };
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
            let placed = At { paints: PaintTransforms::Stored, ..At::default() };
            assert_eq!(search.symbol("Art", None, At::default()), unmoved, "symbol at {x}");
            assert_eq!(search.paint(&tiles, 1.0, placed), unmoved, "tile instances at {x}");
            let origin = Vec2::new(origin, 0.0);
            assert_eq!(search.with_origin(origin, |search| search.symbol("Art", None, At::default())), moved, "symbol at {x} under a mounted origin");
            let in_tiles = search.with_origin(origin, |search| search.paint(&tiles, 1.0, placed));
            assert_eq!(in_tiles, unmoved, "tile instances at {x} under a mounted origin");
        }
    }

    /// Two mounted origins can put a pattern in a symbol on either side of the PDF number limits.
    #[test]
    fn art_is_searched_apart_under_each_mounted_origin() {
        let mut d = Document::new(200.0, 200.0);
        tiled_symbol(&mut d, 1e9 + 7.0);
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
        let blends = [5.0, 10.0].map(|x| search.with_origin(Vec2::new(x, 0.0), |search| search.symbol("Art", None, At::default())));
        assert_eq!(blends, [false, true]);
    }

    /// Tile instances whose placement can go past the PDF number limits may be drawn already placed,
    /// with the patterns in them moved: one placed past the limits may be written as a tiling pattern.
    #[test]
    fn a_pattern_moved_with_its_tile_counts_written_either_way() {
        for (scale, blends) in [(1.0, false), (1e4, true)] {
            let mut d = Document::new(200.0, 200.0);
            tiled_symbol(&mut d, 2e9);
            let art = d.symbols[0].art.clone();
            d.patterns.push(PatternDef::new("Tiles", vec![art]));
            let tiles = Paint::Pattern { pattern: "Tiles".into(), xf: Affine::translate((2e9, 0.0)) * Affine::scale(scale) };
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
            assert_eq!(search.paint(&tiles, 1.0, At { paints: PaintTransforms::Stored, ..At::default() }), blends, "placed at {scale}");
        }
    }

    /// A pattern past the deepest nesting is searched as the one paint it is written in, which blends
    /// only in an opaque fill. Within the limit all of its tile counts.
    #[test]
    fn a_pattern_past_the_deepest_nesting_is_searched_as_its_one_paint() {
        let multiplied = |paint: Paint| Arc::new(Node { blend: BlendMode::Multiply, ..painted(paint) });
        let faded = |opacity: f32| Arc::new(Node { opacity, ..painted(Paint::solid(Color::WHITE)) });
        let mut d = Document::new(200.0, 200.0);
        for (name, art) in [
            ("multiplied", vec![multiplied(Paint::solid(Color::BLACK))]),
            ("multiplied above", vec![faded(1.0), multiplied(Paint::solid(Color::BLACK))]),
            ("faded", vec![faded(0.5)]),
            ("no paint", vec![multiplied(Paint::None)]),
            ("no color", vec![multiplied(Paint::Pattern { pattern: "faded".into(), xf: Affine::IDENTITY })]),
        ] {
            d.patterns.push(PatternDef::new(name, art));
        }
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let shows = |sought: Sought, pattern_depth: u32, name: &str, opacity: f32| {
            let mut search = Search::new(&ex, sought, vectorcraft_doc::MAX_SYMBOL_NODES);
            search.pattern_depth = pattern_depth;
            let tiles = Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
            search.paint(&tiles, opacity, At { paints: PaintTransforms::Stored, ..At::default() })
        };
        let limit = vectorcraft_doc::pattern::MAX_TILE_DEPTH;
        for (name, opacity, blends, transparent) in [
            ("multiplied", 1.0, true, true),
            ("multiplied", 0.5, false, false),
            ("multiplied above", 1.0, false, false),
            ("faded", 1.0, false, true),
            ("no paint", 1.0, false, false),
            ("no color", 1.0, false, false),
        ] {
            let found = [Sought::Blending, Sought::Transparency].map(|sought| shows(sought, limit, name, opacity));
            assert_eq!(found, [blends, transparent], "{name} at {opacity}");
        }
        assert!(shows(Sought::Blending, limit - 1, "multiplied above", 1.0), "within the limit");
        // The two objects of its art are charged at its first use, with one for the pattern. A pattern
        // there is no room for counts as showing what is sought.
        let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
        (search.pattern_depth, search.left) = (limit, 3);
        let tiles = |name: &str| Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY };
        for time in ["first", "second"] {
            assert!(!search.paint(&tiles("multiplied above"), 1.0, At::default()), "{time} use");
            assert_eq!(search.left, 0, "{time} use");
        }
        assert!(search.paint(&tiles("faded"), 1.0, At::default()), "past the work limit");
    }

    /// The one paint of a pattern past the deepest nesting overprints as the fill it comes from does, at
    /// any opacity. So does the one of a pattern that is not a tiling pattern, whose tiles can be too
    /// many to place, in a see-through fill. The overprint of an object that isolates blending stays
    /// inside it (ISO 32000-1, 11.7.4), and does not reach the art below the one paint either.
    #[test]
    fn the_one_paint_of_a_pattern_overprints_as_its_art() {
        let square = |color: Color, overprint: bool| {
            let mut n = painted(Paint::solid(color));
            n.appearance.fill_mut().unwrap().overprint = overprint;
            Arc::new(n)
        };
        let mut d = Document::new(200.0, 200.0);
        for (name, art) in [
            ("inks", vec![square(Color::BLACK, true)]),
            ("inks above", vec![square(Color::BLACK, false), square(Color::BLACK, true)]),
            ("discarded white", vec![square(Color::WHITE, true)]),
            ("isolated inks", vec![Arc::new(Node { isolate: true, ..Node::clone(&square(Color::BLACK, true)) })]),
        ] {
            d.patterns.push(PatternDef::new(name, art));
        }
        let set = crate::PdfSettings::default();
        let limit = vectorcraft_doc::pattern::MAX_TILE_DEPTH;
        for overprints in [false, true] {
            let mut ex = Exporter::new(&d, &set);
            ex.overprint = overprints;
            let shows = |name: &str, depth: u32, x: f64, opacity: f32| {
                let mut search = Search::new(&ex, Sought::Mixing, vectorcraft_doc::MAX_SYMBOL_NODES);
                search.pattern_depth = depth;
                let tiles = Paint::Pattern { pattern: name.into(), xf: Affine::translate((x, 0.0)) };
                search.paint(&tiles, opacity, At { paints: PaintTransforms::Stored, ..At::default() })
            };
            for (name, mixes) in [("inks", true), ("inks above", false), ("discarded white", false), ("isolated inks", false)] {
                // A transform past the PDF number limits writes no tiling pattern.
                for (how, depth, x, opacity) in [("deep", limit, 0.0, 1.0), ("deep and see-through", limit, 0.0, 0.5), ("see-through", 0, 2e9, 0.5)] {
                    assert_eq!(shows(name, depth, x, opacity), mixes && overprints, "{name}, {how}, overprints {overprints}");
                }
            }
            assert!(!shows("isolated inks", 0, 2e9, 1.0), "opaque, overprints {overprints}");
            // A flattened page opens no group for the object, so the paint overprints as its art does there.
            ex.flattened = true;
            let mut search = Search::new(&ex, Sought::Mixing, vectorcraft_doc::MAX_SYMBOL_NODES);
            search.pattern_depth = limit;
            let tiles = Paint::Pattern { pattern: "isolated inks".into(), xf: Affine::IDENTITY };
            assert_eq!(search.paint(&tiles, 1.0, At::default()), overprints, "flattened, overprints {overprints}");
        }
    }

    /// The overprint of an isolated object stays in the cell of a tiling pattern, and is left out of the
    /// one paint that a pattern across many tiles may be written as. Without the setting it reaches the
    /// art below.
    #[test]
    fn a_tiling_pattern_keeps_the_overprint_of_an_isolated_object_inside() {
        let mut doc = Document::new(100.0, 100.0);
        for (name, width, isolate) in [("Near", 10.0, true), ("Wide", 500.0, true), ("Open", 500.0, false)] {
            let mut art = Node::path(
                NodeId(0),
                shapes::rectangle(Rect::new(0.0, 0.0, width, 4.0)),
                Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            art.isolate = isolate;
            art.appearance.fill_mut().unwrap().overprint = true;
            let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            doc.patterns.push(PatternDef { tile, ..PatternDef::new(name, vec![Arc::new(art)]) });
        }
        // The cell of the last one is never written: only the color of its first object is.
        let art = [false, true].map(|overprint| {
            let area = shapes::rectangle(Rect::new(0.0, 0.0, 6_000.0, 6_000.0));
            let mut art = Node::path(NodeId(0), area, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            art.appearance.fill_mut().unwrap().overprint = overprint;
            Arc::new(art)
        });
        doc.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("Refused", art.to_vec()) });
        let settings = crate::PdfSettings::default();
        let mut ex = Exporter::new(&doc, &settings);
        ex.overprint = true;
        let mut search = Search::new(&ex, Sought::Mixing, vectorcraft_doc::MAX_SYMBOL_NODES);
        let mut mixes = |name: &str| search.paint(&Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY }, 1.0, At::default());
        assert_eq!(["Near", "Wide", "Open", "Refused"].map(&mut mixes), [false, false, true, false]);
    }

    /// Art past the PDF number limits in the cell of a tiling pattern may be drawn already placed, so
    /// a pattern placed past them in it, or in a symbol or type in its group, may be written as a
    /// tiling pattern. That doesn't count for the objects beside it, which are drawn where they are stored, or for
    /// the art of a placed file, which is drawn in its own space.
    #[test]
    fn a_pattern_in_oversized_art_of_a_cell_counts_written_either_way() {
        for (how, width, blends) in [
            ("painted", 50.0, false),
            ("painted", 2e5, false),
            ("painted", 2e9, true),
            ("symbol in a group", 2e9, true),
            ("inline graphic in a group", 2e9, true),
            ("placed file in a group", 2e9, false),
            ("symbol beside it", 2e9, false),
        ] {
            let mut d = Document::new(200.0, 200.0);
            let instance = tiled_symbol(&mut d, 2e9);
            let wide = |look: Appearance| Arc::new(Node::path(NodeId(0), shapes::rectangle(Rect::new(-width, 0.0, 50.0, 20.0)), look));
            let grouped = |n: Node| vec![Arc::new(Node::group(NodeId(0), vec![wide(Appearance::default()), Arc::new(n)]))];
            let art = match how {
                "painted" => vec![wide(Appearance::clone(&d.symbols[0].art.appearance))],
                "symbol in a group" => grouped(instance),
                "placed file in a group" => {
                    let mut source = Document::new(60.0, 20.0);
                    let art = Node::group(NodeId(0), vec![Arc::new(tiled_symbol(&mut source, 2e9))]);
                    place(&mut d, "placed-in-a-cell".into(), source, art, Rect::new(0.0, 0.0, 40.0, 20.0));
                    let placed = d.layers[0].children().into_iter().flatten().next().unwrap();
                    grouped(Node::clone(placed))
                }
                "inline graphic in a group" => {
                    let style = vectorcraft_doc::CharStyle::default();
                    let mut t = TextObject::point(craft_geom::Point::new(0.0, 15.0), "", style.clone());
                    t.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Art"), style)];
                    grouped(Node::new(NodeId(0), NodeKind::Text(Box::new(t))))
                }
                _ => vec![wide(Appearance::default()), Arc::new(instance)],
            };
            let mut cell = PatternDef::new("Cell", art);
            // The widest art crosses 20,000 tiles in a row. Across too many, its copies wouldn't be looked
            // for and the cell never written.
            cell.tile = Rect::new(0.0, 0.0, 100_000.0, 20.0);
            d.patterns.push(cell);
            let cell = Paint::Pattern { pattern: "Cell".into(), xf: Affine::IDENTITY };
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            assert!(!ex.period_copies.refused(d.pattern("Cell").unwrap()), "{how}, {width} pt");
            let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
            assert_eq!(search.paint(&cell, 1.0, At { paints: PaintTransforms::Stored, ..At::default() }), blends, "{how}, {width} pt");
        }
    }

    /// Before art is placed on the page, its pattern paints are searched with the transforms they
    /// are written with: the writer rebases brush art once, and leaves the paints of characters and
    /// of mounted art as they are stored.
    #[test]
    fn source_art_is_searched_with_the_transforms_it_is_written_with() {
        use vectorcraft_brush::{ArtBrush, Brush, BrushKind, store};

        // An origin of 10 brings the paint at `x` back within the PDF number limits, and one of -10
        // takes it past them.
        for (x, origin, unmoved, moved) in [(1e9 + 5.0, 10.0, false, true), (1e9 - 5.0, -10.0, true, false)] {
            let mut d = Document::new(200.0, 200.0);
            tiled_symbol(&mut d, x);
            let art = (*d.symbols[0].art).clone();
            // Characters are painted at 100%. Only tile instances of this pattern draw its wide art
            // already placed, and with it a pattern whose blending they then don't isolate.
            let mut inner = Appearance::basic(Paint::Pattern { pattern: "Tile".into(), xf: Affine::translate((2e9, 0.0)) }, Paint::None, 0.0);
            inner.fill_mut().unwrap().opacity = 0.5;
            let wide = Node::path(NodeId(0), shapes::rectangle(Rect::new(-2e5, 0.0, 50.0, 20.0)), inner);
            d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 50.0, 20.0), ..PatternDef::new("Wide", vec![Arc::new(wide)]) });
            let paint = Paint::Pattern { pattern: "Wide".into(), xf: Affine::translate((x, 0.0)) };
            store(&mut d, &[Brush { name: "Brush".into(), kind: BrushKind::Art(ArtBrush { art, ..Default::default() }) }]);
            let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
            look.stroke_mut().unwrap().brush = Some("Brush".into());
            let brushed = Node::path(NodeId(0), shapes::line((0.0, 0.0).into(), (40.0, 0.0).into()), look);
            let style = vectorcraft_doc::CharStyle { size: 20.0, fill: paint, ..Default::default() };
            let letter = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::ZERO, "A", style))));
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            for (name, n, stored, rebased) in [("brush art", &brushed, unmoved, moved), ("a character", &letter, !unmoved, !unmoved)] {
                let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
                assert_eq!(search.node(n, None, At::default()), stored, "{name} at {x}");
                let found = search.with_origin(Vec2::new(origin, 0.0), |search| search.node(n, None, At::default()));
                assert_eq!(found, rebased, "{name} at {x} under a mounted origin");
            }
        }

        // Mounting a file whose frame starts at 10 rebases the paint once: from `x` to `x - 10`.
        for (x, blends) in [(1e9 + 5.0, true), (1e9 + 15.0, false)] {
            let mut source = Document::new(60.0, 20.0);
            tiled_symbol(&mut source, x);
            let art = Node::group(NodeId(0), vec![source.symbols[0].art.clone()]);
            let mut d = Document::new(200.0, 200.0);
            place(&mut d, format!("placed-once-{x}"), source, art, Rect::new(10.0, 0.0, 50.0, 20.0));
            let placed = d.layers[0].children().unwrap()[0].clone();
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
            assert_eq!(search.node(&placed, None, At::default()), blends, "mounted art with a paint at {x}");
        }
    }

    /// Only the part of the page that shows counts.
    #[test]
    fn art_outside_the_shown_part_of_a_page_does_not_count() {
        let mut d = Document::new(200.0, 200.0);
        for (x, blend) in [(0.0, BlendMode::Normal), (100.0, BlendMode::Multiply)] {
            let square = shapes::rectangle(Rect::new(x, 0.0, x + 50.0, 50.0));
            let mut n = Node::path(d.alloc_id(), square, Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            (n.opacity, n.blend) = (0.5, blend);
            d.insert(d.default_layer(), 0, n).unwrap();
        }
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        let (page, room) = (Rect::new(0.0, 0.0, 200.0, 200.0), vectorcraft_doc::MAX_SYMBOL_NODES);
        for (shown, expected) in [
            (None, (true, true)),
            (Some(Rect::new(0.0, 0.0, 80.0, 200.0)), (true, false)),
            (Some(Rect::new(60.0, 0.0, 90.0, 200.0)), (false, false)),
            (Some(Rect::new(60.0, 0.0, 120.0, 200.0)), (true, true)),
        ] {
            ex.shown = shown;
            assert_eq!((ex.shows_transparency(page, room), ex.blends_with_paper(page, room)), expected, "shown: {shown:?}");
        }
    }

    /// Tiles count on the pages that the fill or stroke they paint reaches. A wider stroke of the same object
    /// can reach another page.
    #[test]
    fn a_pattern_counts_where_the_fill_or_stroke_with_it_paints() {
        let mut d = Document::new(200.0, 200.0);
        let tile = Node { blend: BlendMode::Multiply, ..painted(Paint::solid(Color::BLACK)) };
        d.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
        let tiles = Paint::Pattern { pattern: "Tile".into(), xf: Affine::IDENTITY };
        let look = |fill: Paint| Appearance::basic(fill, Paint::solid(Color::BLACK), 40.0);
        let mut narrow = look(Paint::None);
        let stroke = StrokeLayer { paint: tiles.clone(), width: 2.0, ..narrow.stroke().unwrap().clone() };
        narrow.items.push(AppearanceItem::Stroke(stroke));
        let set = crate::PdfSettings::default();
        for (case, look) in [("fill", look(tiles)), ("narrow stroke", narrow)] {
            let mut d = d.clone();
            let n = Node::path(d.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), look);
            d.insert(d.default_layer(), 0, n).unwrap();
            let ex = Exporter::new(&d, &set);
            let blends = [(40.0, 60.0), (62.0, 80.0), (100.0, 200.0)]
                .map(|(x0, x1)| ex.blends_with_paper(Rect::new(x0, 0.0, x1, 50.0), vectorcraft_doc::MAX_SYMBOL_NODES));
            assert_eq!(blends, [true, false, false], "{case}");
        }
    }

    /// The box of type on a path is the path's, here at the letter's baseline.
    #[test]
    fn type_on_a_path_counts_where_its_letters_show() {
        let style = vectorcraft_doc::CharStyle { size: 40.0, ..Default::default() };
        let mut t = TextObject::point(craft_geom::Point::ZERO, "A", style);
        t.kind = vectorcraft_doc::TextKind::OnPath { path: shapes::line((10.0, 50.0).into(), (90.0, 50.0).into()), start: 0.0, end: None };
        let mut d = Document::new(100.0, 100.0);
        let mut n = Node::new(d.alloc_id(), NodeKind::Text(Box::new(t)));
        n.blend = BlendMode::Multiply;
        d.insert(d.default_layer(), 0, n).unwrap();
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (top, bottom, blends) in [(0.0, 45.0, true), (60.0, 100.0, false)] {
            ex.shown = Some(Rect::new(0.0, top, 100.0, bottom));
            assert_eq!(ex.blends_with_paper(page, vectorcraft_doc::MAX_SYMBOL_NODES), blends, "shown from {top} to {bottom}");
        }
    }

    /// Rounding in the box of the shown part does not make a page a cropped one.
    #[test]
    fn a_page_shown_whole_is_not_cropped() {
        let d = Document::new(100.0, 100.0);
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        let page = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (right, cropped) in [(100.0, false), (100.0 - 1e-12, false), (99.0, true)] {
            ex.shown = Some(Rect::new(0.0, 0.0, right, 100.0));
            let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
            assert!(!search.layers(page), "an empty document");
            assert_eq!(search.cropped, cropped, "shown to {right}");
        }
    }

    /// A placed file is drawn as the art read from it, whose transparency and blending count.
    #[test]
    fn a_placed_files_art_counts() {
        for (opacity, blend, shows, blends) in
            [(1.0, BlendMode::Normal, false, false), (0.5, BlendMode::Normal, true, false), (1.0, BlendMode::Multiply, true, true)]
        {
            let page = Rect::new(0.0, 0.0, 40.0, 20.0);
            let mut square = Node::path(NodeId(0), shapes::rectangle(page), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            (square.opacity, square.blend) = (opacity, blend);
            let art = Node::group(NodeId(0), vec![Arc::new(square)]);
            let mut d = Document::new(200.0, 200.0);
            place(&mut d, format!("placed-{blend:?}-{opacity}"), Document::new(40.0, 20.0), art, page);
            let set = crate::PdfSettings::default();
            let mut ex = Exporter::new(&d, &set);
            let room = vectorcraft_doc::MAX_SYMBOL_NODES;
            assert_eq!((ex.shows_transparency(page, room), ex.blends_with_paper(page, room)), (shows, blends), "{blend:?} at {opacity}");
            // The file is off a page that shows other art.
            let other = Rect::new(100.0, 100.0, 200.0, 200.0);
            assert!(!ex.shows_transparency(other, room) && !ex.blends_with_paper(other, room), "{blend:?} at {opacity}: another page");
        }
    }

    /// An instance's own opacity and blend mode count only when its art, here 2 objects, has room.
    #[test]
    fn an_instance_without_room_does_not_count_its_own_opacity_or_blend_mode() {
        let page = Rect::new(0.0, 0.0, 40.0, 20.0);
        for (opacity, blend, blends) in [(0.5, BlendMode::Normal, false), (1.0, BlendMode::Multiply, true)] {
            let square = Node::path(NodeId(0), shapes::rectangle(page), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
            let mut d = Document::new(200.0, 200.0);
            d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(Node::group(NodeId(0), vec![Arc::new(square)])) });
            let id = d.alloc_id();
            let mut n = Node::new(id, NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
            (n.opacity, n.blend) = (opacity, blend);
            d.insert(d.default_layer(), 0, n).unwrap();
            let set = crate::PdfSettings::default();
            let mut ex = Exporter::new(&d, &set);
            for (room, expected) in [(1, (false, false)), (2, (true, blends))] {
                assert_eq!((ex.shows_transparency(page, room), ex.blends_with_paper(page, room)), expected, "{blend:?} at {opacity}, room {room}");
            }
        }
    }

    #[test]
    fn nested_symbols_register_an_image_with_unknown_pixels_once() {
        use image::ImageEncoder;

        let mut d = Document::new(100.0, 100.0);
        let mut png = Vec::new();
        image::codecs::png::PngEncoder::new(&mut png).write_image(&[60, 120, 200, 255], 1, 1, image::ExtendedColorType::Rgba8).unwrap();
        d.images.insert("opaque".into(), ImageBlob::new("image/png", png));
        let instance = |index| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: format!("Symbol {index}"), xf: Affine::IDENTITY });
        let image =
            ImageObject { key: "opaque".into(), width: 1, height: 1, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
        for index in (0..40).rev() {
            let art = if index == 39 {
                Node::new(NodeId(0), NodeKind::Image(Box::new(image.clone())))
            } else {
                Node::group(NodeId(0), vec![Arc::new(instance(index + 1)), Arc::new(instance(index + 1))])
            };
            d.symbols.push(Symbol { dynamic: false, name: format!("Symbol {index}"), art: Arc::new(art) });
        }
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let mut search = Search::new(&ex, Sought::Transparency, vectorcraft_doc::MAX_SYMBOL_NODES);
        assert!(!search.node(&instance(0), None, At::default()));
        assert_eq!(search.images.len(), 1);
        assert!(!search.images.iter().any(|((_, sixteen_bit), blob)| crate::images::is_see_through(blob, *sixteen_bit)));

        // A source probe discards its images, but a subsequent search must register them again.
        search.images.clear();
        let left = search.left;
        assert!(search.may_show(|search| search.node(&instance(0), None, At::default())));
        assert!(search.images.is_empty());
        assert!(!search.node(&instance(0), None, At::default()));
        assert_eq!(search.images.len(), 1);
        assert_eq!(search.left, left - 2);
    }

    /// A character's outward contour fill paints on a page that its outline does not reach.
    #[test]
    fn a_characters_outward_contour_fill_counts_where_it_paints() {
        use vectorcraft_color::{ContourDirection, ContourGradient, Gradient, GradientKind, GradientPaint, GradientStop};

        let mut stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::WHITE)];
        stops[0].opacity = 0.5;
        let fill = Paint::Gradient(Box::new(GradientPaint {
            contour: Some(ContourGradient { distance: 100.0, direction: ContourDirection::Outward, ..Default::default() }),
            ..GradientPaint::new(Gradient::new(GradientKind::Contour, stops))
        }));
        // The letter is narrower than its size of 20, so its fill ends before x = 120.
        let style = vectorcraft_doc::CharStyle { size: 20.0, fill, ..Default::default() };
        let mut d = Document::new(300.0, 100.0);
        let id = d.alloc_id();
        let letter = Node::new(id, NodeKind::Text(Box::new(TextObject::point(craft_geom::Point::new(0.0, 50.0), "A", style))));
        d.insert(d.default_layer(), 0, letter).unwrap();
        let set = crate::PdfSettings::default();
        let mut ex = Exporter::new(&d, &set);
        for (x, shows) in [(0.0, true), (50.0, true), (200.0, false)] {
            let page = Rect::new(x, 0.0, x + 40.0, 100.0);
            assert_eq!(ex.shows_transparency(page, vectorcraft_doc::MAX_SYMBOL_NODES), shows, "page at {x}");
        }
    }

    /// Color glyphs of type flattened onto a line cover no area, so they do not count, though a
    /// slanted line has a box on the page.
    #[test]
    fn color_glyphs_in_flattened_type_do_not_count() {
        use vectorcraft_text::test_fonts::{COLOUR_CHAR, COLOUR_PPEM, colour_bitmap_font_as, colr_alpha_font, solid_png};

        let (layer, bitmap) = ("Pdfgroup Flat Layer", "Pdfgroup Flat Bitmap");
        let fonts = vectorcraft_text::FontDb::global();
        fonts.add_font(colr_alpha_font(layer, 0.5).unwrap());
        fonts.add_font(colour_bitmap_font_as(bitmap, true, &solid_png(COLOUR_PPEM.into(), [255, 0, 0, 128])).unwrap());
        for family in [layer, bitmap] {
            for (xf, shows) in [(Affine::translate((10.0, 50.0)), true), (Affine::new([1.0, 0.25, 0.0, 0.0, 10.0, 50.0]), false)] {
                let style = vectorcraft_doc::CharStyle { font_family: family.into(), size: 20.0, ..Default::default() };
                let mut t = TextObject::point(craft_geom::Point::ZERO, &COLOUR_CHAR.to_string(), style);
                t.xf = xf;
                let mut d = Document::new(100.0, 100.0);
                let id = d.alloc_id();
                d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Text(Box::new(t)))).unwrap();
                let set = crate::PdfSettings::default();
                let mut ex = Exporter::new(&d, &set);
                let page = Rect::new(0.0, 0.0, 100.0, 100.0);
                assert_eq!(ex.shows_transparency(page, vectorcraft_doc::MAX_SYMBOL_NODES), shows, "{family} placed by {xf:?}");
            }
        }
    }

    /// A stroke in a color glyph's art is scaled evenly into text space and stretched by the type's
    /// transform from there. Stretched type paints it from x = 74 to 106, where the even scale would
    /// paint from 86 to 94. A squeezed glyph paints it from x = 51 to 59, where the squeeze would paint
    /// from 53 to 57. Each page is 40 wide.
    #[test]
    fn a_color_glyphs_stroke_counts_where_uneven_scales_paint_it() {
        let mut line = Node::path(
            NodeId(0),
            shapes::line((500.0, 0.0).into(), (500.0, -500.0).into()),
            Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 400.0),
        );
        line.opacity = 0.5;
        let line = Arc::new(line);
        let d = Document::new(300.0, 100.0);
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        for (name, type_scale, glyph_xf, pages) in [
            (
                "stretched type",
                Affine::scale_non_uniform(4.0, 0.25),
                Affine::scale(0.02),
                [(30.0, false), (40.0, true), (100.0, true), (110.0, false)],
            ),
            ("a squeezed glyph", Affine::IDENTITY, Affine::scale_non_uniform(0.01, 0.04), [(10.0, false), (12.0, true), (58.0, true), (60.0, false)]),
        ] {
            let mut t = TextObject::point(craft_geom::Point::ZERO, "A", vectorcraft_doc::CharStyle::default());
            t.xf = Affine::translate((50.0, 50.0)) * type_scale;
            let mut text = TextArt::new(&d, &t);
            let glyph = &mut Arc::make_mut(&mut text.layout).glyphs[0];
            (glyph.colour, glyph.xf) = (Some(line.clone()), glyph_xf);
            for (x, shows) in pages {
                let mut search = Search::new(&ex, Sought::Transparency, vectorcraft_doc::MAX_SYMBOL_NODES);
                let page = Rect::new(x, 0.0, x + 40.0, 100.0);
                assert_eq!(search.color_glyphs(&text, Some(page), At::default()), shows, "{name}, page at {x}");
            }
        }
    }

    /// A use at the depth limit misses the Multiply square in the symbol's group. That answer
    /// stands for other uses as deep, but not for a use drawn less deep.
    #[test]
    fn a_symbol_cut_off_by_the_depth_limit_is_searched_again_where_it_is_drawn_less_deep() {
        let mut square =
            Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0));
        square.blend = BlendMode::Multiply;
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { dynamic: false, name: "Art".into(), art: Arc::new(Node::group(NodeId(0), vec![Arc::new(square)])) });
        let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        for (sought, name) in [(Sought::Transparency, "transparency"), (Sought::Blending, "blending")] {
            let mut search = Search::new(&ex, sought, vectorcraft_doc::MAX_SYMBOL_NODES);
            // The group is one level deeper than the instance, and the square two.
            let deep = At { depth: MAX_DRAWN_DEPTH - 2, ..At::default() };
            assert!(!search.node(&instance, None, deep), "{name}: the square is past the depth limit");
            let left = search.left;
            assert!(!search.node(&instance, None, deep), "{name}: another use as deep");
            assert_eq!(search.left, left, "{name}: another use as deep is not searched again");
            assert!(search.node(&instance, None, At::default()), "{name}: the square is within the depth limit");
        }
    }

    /// Every level of these symbols holds two instances of the next one with a color of their own.
    /// Their art is checked once per symbol, where checking it for each instance doubles the work at
    /// every level.
    #[test]
    fn nested_symbols_are_checked_against_their_boxes_once() {
        const LEVELS: usize = 8;
        let instance = |level: usize| {
            let mut n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: format!("Level {level}"), xf: Affine::IDENTITY });
            n.extras_mut().repeater_color = Some(Box::new(Paint::solid(Color::BLACK)));
            n
        };
        let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        let mut d = Document::new(200.0, 200.0);
        for level in 0..=LEVELS {
            let art = if level == LEVELS {
                square.clone()
            } else {
                Node::group(NodeId(0), vec![Arc::new(instance(level + 1)), Arc::new(instance(level + 1))])
            };
            d.symbols.push(Symbol { dynamic: false, name: format!("Level {level}"), art: Arc::new(art) });
        }
        let mut t = TextObject::point(craft_geom::Point::new(50.0, 50.0), "\u{FFFC}", vectorcraft_doc::CharStyle::default());
        t.runs[0].inline = Some(vectorcraft_doc::InlineArt::new("Level 0"));
        let text = Node::new(NodeId(0), NodeKind::Text(Box::new(t.clone())));
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        // The type is in the page's area, left of the part that shows.
        let (area, shown) = (Rect::new(0.0, 0.0, 200.0, 200.0), Rect::new(120.0, 0.0, 200.0, 200.0));
        let at = At { area: Some(area), ..At::default() };
        let checked = |check: &dyn Fn(&mut Search) -> bool| {
            let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
            search.cropped = true;
            BOX_CHECKS.with(|checks| checks.set(0));
            (check(&mut search), BOX_CHECKS.with(std::cell::Cell::get))
        };
        // A group and two instances at every level, and the square.
        let definitions = 3 * LEVELS + 1;
        assert_eq!(checked(&|search| search.outgrows_box(&instance(0))), (false, 1 + definitions), "an instance");
        assert_eq!(checked(&|search| search.text_reaches(&text, &t, shown, at)), (false, definitions), "an inline graphic");
    }

    /// An instance adds brush art to its symbol's only where it paints a brushed stroke outside a clip.
    #[test]
    fn an_instance_outgrows_its_box_where_it_paints_a_brushed_stroke() {
        use vectorcraft_doc::symbol_overrides::SymbolOverride;

        let black = || Paint::solid(Color::BLACK);
        let line = |brush: Option<&str>, visible: bool| {
            let mut look = Appearance::basic(Paint::None, Paint::None, 1.0);
            let stroke = look.stroke_mut().unwrap();
            (stroke.brush, stroke.visible) = (brush.map(Into::into), visible);
            Arc::new(Node::path(NodeId(0), shapes::line((0.0, 0.0).into(), (40.0, 0.0).into()), look))
        };
        let clip_group = |children| Arc::new(Node::new(NodeId(0), NodeKind::Group { children, clip: true }));
        let clipping = {
            let mut clip = line(Some("Brush"), true);
            Arc::make_mut(&mut clip).set_clipping_path(true);
            clip
        };
        let below = clip_group(vec![clipping.clone(), line(Some("Brush"), true)]);
        let on_top = clip_group(vec![line(Some("Brush"), true), clipping]);
        let art = Node::group(NodeId(0), vec![line(Some("Brush"), true), line(None, true), line(Some("Brush"), false), below, on_top]);
        let mut d = Document::new(100.0, 100.0);
        d.symbols.push(Symbol { dynamic: true, name: "Art".into(), art: Arc::new(art) });
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let instance = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Art".into(), xf: Affine::IDENTITY });
        let outgrows = |n: &Node| Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES).outgrows_box(n);
        for (name, path, fill, stroke, expected) in [
            ("a stroke paint on the brushed line", vec![0], None, Some(black()), true),
            ("no stroke paint on the brushed line", vec![0], None, Some(Paint::None), false),
            ("a fill on the brushed line", vec![0], Some(black()), None, false),
            ("a stroke paint on the line without a brush", vec![1], None, Some(black()), false),
            ("a stroke paint on the hidden brushed stroke", vec![2], None, Some(black()), false),
            ("a stroke paint on the clipping path", vec![3, 0], None, Some(black()), true),
            ("a stroke paint on the clipped line", vec![3, 1], None, Some(black()), false),
            ("a stroke paint on the clipping path on top", vec![4, 1], None, Some(black()), true),
            ("a stroke paint on the line it clips", vec![4, 0], None, Some(black()), false),
            ("a stroke paint on no object", vec![9], None, Some(black()), false),
        ] {
            let mut n = instance();
            n.extras_mut().symbol_overrides = vec![SymbolOverride { path, fill, stroke, ..Default::default() }];
            assert_eq!(outgrows(&n), expected, "{name}");
        }
        // A stain and a color of its own only change paints that the art has.
        let mut changed = instance();
        changed.appearance.set_fill(black());
        changed.extras_mut().repeater_color = Some(Box::new(black()));
        assert!(!outgrows(&changed), "a stain and a color");
    }

    /// The brush art of a clip group's clipping path can reach past the box, and that of the art it clips cannot,
    /// whichever is on top.
    #[test]
    fn a_clip_group_outgrows_its_box_by_its_clipping_path_alone() {
        let line = |paint: Paint, clipping: bool| {
            let mut look = Appearance::basic(Paint::None, paint, 1.0);
            look.stroke_mut().unwrap().brush = Some("Brush".into());
            let mut n = Node::path(NodeId(0), shapes::line((0.0, 0.0).into(), (40.0, 0.0).into()), look);
            n.set_clipping_path(clipping);
            Arc::new(n)
        };
        let d = Document::new(100.0, 100.0);
        let set = crate::PdfSettings::default();
        let ex = Exporter::new(&d, &set);
        let black = || Paint::solid(Color::BLACK);
        for (name, clip, art, expected) in [("the clipping path", black(), Paint::None, true), ("the clipped art", Paint::None, black(), false)] {
            let (clip, art) = (line(clip, true), line(art, false));
            for children in [vec![clip.clone(), art.clone()], vec![art, clip]] {
                let group = Node::new(NodeId(0), NodeKind::Group { children, clip: true });
                let mut search = Search::new(&ex, Sought::Blending, vectorcraft_doc::MAX_SYMBOL_NODES);
                let at = group.clipping_path_index();
                assert_eq!(search.outgrows_box(&group), expected, "brush art on {name}, at {at:?}");
            }
        }
    }

    #[test]
    fn a_symbol_that_holds_itself_is_searched_within_a_limit() {
        let square = Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), Appearance::basic(Paint::None, Paint::None, 0.0));
        for changed in [false, true] {
            let mut inside = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Loop".into(), xf: Affine::IDENTITY });
            inside.extras_mut().repeater_color = changed.then(|| Box::new(Paint::solid(Color::BLACK)));
            let art = Node::group(NodeId(0), vec![Arc::new(square.clone()), Arc::new(inside.clone())]);
            let mut d = Document::new(100.0, 100.0);
            d.symbols.push(Symbol { dynamic: false, name: "Loop".into(), art: Arc::new(art) });
            let set = crate::PdfSettings::default();
            let ex = Exporter::new(&d, &set);
            let mut search = Search::new(&ex, Sought::Transparency, vectorcraft_doc::MAX_SYMBOL_NODES);
            assert!(!search.node(&inside, None, At::default()), "changed {changed}: opaque art shows no transparency");
            // Changed art past the limit counts as found; a recursive source use is skipped.
            let mut search = Search::new(&ex, Sought::Transparency, vectorcraft_doc::MAX_SYMBOL_NODES);
            search.left = 7;
            assert_eq!(search.node(&inside, None, At::default()), changed, "changed {changed}: limit");
        }
    }
}
