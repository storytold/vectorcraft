//! What the dialogs and panels of this crate use of the app's `panels::symbols`.

use super::memo::Memo;
use craft::ui::contract::MemoProps;
use craft::ui::primitives::ContentPainterCx;
use craft::ui::primitives::textures::{Priority, Revision, ThumbPaint, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::style::DataColor;
use egui::{Color32, Rect};
use std::any::Any;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::{Arc, Weak};
use vectorcraft_doc::{Document, Node, NodeKind};
use vectorcraft_engine::cmd::clipboard::{ArtResources, art_resources};

/// The largest side of a symbol thumbnail, in pixels. A larger chip draws its thumbnail scaled up.
const MAX_THUMB_PX: f32 = 1024.0;

/// The pixels on a side of the thumbnail for a chip `size` points wide at `pixels_per_point`: 8
/// to [`MAX_THUMB_PX`].
fn thumb_px(size: f32, pixels_per_point: f32) -> u32 {
    let px = (size * pixels_per_point).round();
    if px.is_nan() { 8 } else { px.clamp(8.0, MAX_THUMB_PX) as u32 }
}

/// A symbol in the Symbols panel: the uid of the document it belongs to and its name. It keys the
/// panel's rows and is what a symbol dragged out of the panel carries (`ListDrag<SymbolKey>`), so a
/// drop knows the document the symbol came from.
#[derive(Clone, Debug, PartialEq, Eq, Hash, MemoProps)]
pub struct SymbolKey {
    /// The uid of the document whose Symbols panel showed the symbol.
    pub doc: u64,
    /// The document's revert count: a drag held across File › Revert names a symbol of contents that are gone.
    pub reverts: u64,
    /// The symbol's name.
    pub name: String,
}

/// Which picture of a symbol a thumbnail is, keyed by the symbol's [`Thumbs`] key, which changes
/// with anything the picture shows.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum SymbolThumb {
    /// An instance at its natural size ([`render_thumb`]).
    Symbol {
        /// The symbol's key (`Thumbs::key`).
        key: u64,
    },
    /// The art's bounds (`art`, as `f64` bits) stretched to `w` × `h` pixels ([`render_art`]).
    Art {
        /// The symbol's key (`Thumbs::key`).
        key: u64,
        /// The picture's width in pixels.
        w: u32,
        /// The picture's height in pixels.
        h: u32,
        /// The art's bounds, as `f64` bits.
        art: [u64; 4],
    },
}

/// Makes the pictures of symbol `name` of `doc`.
pub struct SymbolPictures<'a> {
    /// The document whose symbol is drawn.
    pub doc: &'a Document,
    /// The keys of the document's symbols.
    pub keys: &'a Thumbs,
    /// The symbol's name.
    pub name: &'a str,
}

impl ThumbSource<SymbolThumb> for SymbolPictures<'_> {
    /// Keeps the addresses that the symbol's key counts from being reused while the picture is stored.
    fn revision_guard(&self, _: &SymbolThumb, _: &ThumbRequest) -> Option<Arc<dyn Any + Send + Sync>> {
        let (_, counted) = self.keys.keys.get(self.name)?;
        Some(counted.clone())
    }

    /// The key names the symbol's content. Stroke trimming can change how it is drawn.
    fn revision(&self, key: &SymbolThumb, _: &ThumbRequest) -> Revision {
        Revision::of(&(key, vectorcraft_render::effects::stroke::trim_generation()))
    }

    /// Rendered on the UI thread, which the store limits to a few renders a pass. An art picture is
    /// `w` × `h`, which never exceeds the request's side: both come from the same cell, the side
    /// rounded up ([`paint_symbol_art`]).
    fn render(&self, key: &SymbolThumb, request: &ThumbRequest) -> ThumbRender {
        #[cfg(any(test, feature = "testing"))]
        counters::RENDERED.with(|c| c.set(c.get() + 1));
        let mut renderer = vectorcraft_render::Renderer::for_pictures();
        let img = match key {
            SymbolThumb::Symbol { .. } => render_thumb(&mut renderer, self.doc, self.name, request.side),
            SymbolThumb::Art { w, h, art, .. } => {
                let [x0, y0, x1, y1] = art.map(f64::from_bits);
                render_art(&mut renderer, self.doc, self.name, craft_geom::Rect::new(x0, y0, x1, y1), (*w, *h))
            }
        };
        img.map_or(ThumbRender::Blank, |img| ThumbRender::Ready(crate::canvas::color_image_owned(img)))
    }
}

/// The one store of symbol thumbnails: the panel, library panels and dialogs share it.
fn symbol_thumbs(ctx: &egui::Context) -> Thumbnails<SymbolThumb> {
    Thumbnails::in_context(ctx, "symbols", ThumbnailOptions::new().max_side(MAX_THUMB_PX as u32))
}

thread_local! {
    /// The art for each painted [`Thumbs`] key, tracked until the art is gone even if its picture leaves the store.
    static PAINTED_ART: RefCell<HashMap<u64, Weak<Node>>> = RefCell::new(HashMap::new());
    /// The lists that showed symbol pictures since [`forget_dropped_symbols`] last dropped one ([`note_list`]).
    static PICTURE_LISTS: RefCell<HashSet<egui::Id>> = RefCell::new(HashSet::new());
}

impl SymbolThumb {
    /// The symbol's key (`Thumbs::key`).
    fn symbol(&self) -> u64 {
        let (Self::Symbol { key } | Self::Art { key, .. }) = self;
        *key
    }
}

/// Notes the art of symbol `name` of `doc` while its picture `thumb` is painted.
fn note_art(doc: &Document, name: &str, thumb: &SymbolThumb) {
    PAINTED_ART.with_borrow_mut(|painted| {
        if painted.contains_key(&thumb.symbol()) {
            return;
        }
        if let Some(symbol) = doc.symbols.iter().find(|s| s.name == name) {
            painted.insert(thumb.symbol(), Arc::downgrade(&symbol.art));
        }
    });
}

/// Notes that the list `list` shows symbol pictures, for [`forget_dropped_symbols`].
pub fn note_list(list: egui::Id) {
    PICTURE_LISTS.with_borrow_mut(|lists| lists.insert(list));
}

/// Drops notes and thumbnails whose art is gone. The lists' kept drawings can hold pictures after eviction, so removing
/// a note invalidates those drawings even if the thumbnail is already gone.
pub fn forget_dropped_symbols(ctx: &egui::Context) {
    let mut dropped = HashSet::new();
    PAINTED_ART.with_borrow_mut(|painted| {
        painted.retain(|&key, art| {
            let alive = art.strong_count() > 0;
            if !alive {
                dropped.insert(key);
            }
            alive
        });
    });
    if !dropped.is_empty() {
        symbol_thumbs(ctx).retain(ctx, |thumb| !dropped.contains(&thumb.symbol()));
        for list in PICTURE_LISTS.take() {
            craft::ui::runtime::invalidate_owner(ctx, list);
        }
    }
}

/// Paints the picture `key` of symbol `name` of `doc`, whose keys are `keys`, into `rect`, on white paper.
fn paint_picture(cx: &ContentPainterCx<'_>, rect: Rect, doc: &Document, keys: &Thumbs, name: &str, key: &SymbolThumb) {
    let ctx = cx.painter.ctx();
    let thumbs = symbol_thumbs(ctx);
    note_art(doc, name, key);
    let request = ThumbRequest::for_cell(rect.width().max(rect.height()), cx.pixels_per_point());
    let pictures = SymbolPictures { doc, keys, name };
    let state = thumbs.state(ctx, &crate::ink_retry::InkRetry::new(ctx, "symbols", &pictures), key, &request, Priority::VISIBLE);
    thumbs.paint(cx, rect, &state, &ThumbPaint::default().paper(DataColor::new(Color32::WHITE)));
}

/// Symbol `name`'s thumbnail (keyed by `keys`, [`document_symbols`] or `library_symbols` of
/// `doc`) on white in `rect`: the panel's tiles and rows, a library panel's, and the 3D dialogs'
/// graphics.
// PLAN: ap.AS10 gives `doc: &Arc<Document>`, but a symbol library's document is a plain
// `Document` (`SymbolLibrary::doc`); `&Document` takes both, as an `&Arc<Document>` coerces.
pub fn paint_symbol(cx: &ContentPainterCx<'_>, rect: Rect, doc: &Document, keys: &Thumbs, name: &str) {
    let Some(&(key, _)) = keys.keys.get(name) else { return };
    paint_picture(cx, rect, doc, keys, name, &SymbolThumb::Symbol { key });
}

/// Symbol `name`'s art on white in `rect`, its bounds `art` (at its own size, as a mapped graphic
/// measures them) stretched to fill `rect`, as a box the art is scaled into shows it. The art is
/// rendered at most [`MAX_THUMB_PX`] pixels on a side, keyed by its key in `keys`.
pub(crate) fn paint_symbol_art(cx: &ContentPainterCx<'_>, rect: Rect, doc: &Document, keys: &Thumbs, name: &str, art: craft_geom::Rect) {
    let Some(&(key, _)) = keys.keys.get(name) else { return };
    let ppp = cx.pixels_per_point();
    let (w, h) = (thumb_px(rect.width(), ppp), thumb_px(rect.height(), ppp));
    let art = [art.x0, art.y0, art.x1, art.y1].map(f64::to_bits);
    paint_picture(cx, rect, doc, keys, name, &SymbolThumb::Art { key, w, h, art });
}

/// The thumbnail keys of a document version's or a library's symbols, worked out once for it
/// ([`document_symbols`], `library_symbols`): a symbol's key is its name, its art and every
/// resource the art uses ([`art_resources`]: the symbols it nests, patterns with their options,
/// swatches and colour groups, gradients, images, styles…), and whether the document is CMYK (drawn
/// through ink planes), plus the active color settings and profiles, so a thumbnail renders again when one of those changes and stays cached when
/// anything else does.
pub struct Thumbs {
    /// Each symbol's key and what it counts by address.
    keys: HashMap<String, (u64, Counted)>,
}

/// The art and the resources that a symbol's key counts by address. They are held weakly, so that no other value gets
/// one of those addresses.
type Counted = Arc<(Weak<Node>, ArtResources)>;

impl Thumbs {
    /// The keys of the symbols of `doc`.
    pub fn of(doc: &Document) -> Self {
        use std::hash::{Hash, Hasher};
        let mut keys = HashMap::new();
        // The variants too, which a 3D object's mapped graphic can draw.
        for s in &doc.symbols {
            #[cfg(any(test, feature = "testing"))]
            counters::KEYED.with(|c| c.set(c.get() + 1));
            let deps = art_resources(doc, [&*s.art]);
            let mut h = std::collections::hash_map::DefaultHasher::new();
            (&s.name, Arc::as_ptr(&s.art) as usize, deps.key, super::picture_key()).hash(&mut h);
            (doc.color_mode == vectorcraft_doc::ColorMode::Cmyk, doc.setup.dont_fill_open_paths).hash(&mut h);
            keys.entry(s.name.clone()).or_insert_with(|| (h.finish(), Arc::new((Arc::downgrade(&s.art), deps))));
        }
        Self { keys }
    }

    /// The thumbnail key of symbol `name` (none when there is no such symbol).
    #[cfg(any(test, feature = "testing"))]
    pub fn key(&self, name: &str) -> Option<u64> {
        self.keys.get(name).map(|(key, _)| *key)
    }
}

/// [`Thumbs`] of document `doc` at `revision`, with the current color context and plug-ins.
pub fn document_symbols(doc: &Arc<Document>, revision: u64) -> Rc<Thumbs> {
    thread_local! {
        static MEMO: RefCell<Memo<Document, Thumbs>> = RefCell::new(Memo::default());
    }
    MEMO.with(|m| m.borrow_mut().get(doc, revision.wrapping_add(super::picture_key()), || Thumbs::of(doc)))
}

/// Symbol `name` of `doc` rendered `px` pixels wide: an instance at its natural size, alone on a
/// copy of `doc` that keeps its resources (the symbols it nests, patterns, images, swatches,
/// brushes, graphic styles) but none of its art. White paper goes beneath each ink plane.
fn render_thumb(r: &mut vectorcraft_render::Renderer, doc: &Document, name: &str, px: u32) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
    let (w, h) = symbol_size(doc, name);
    let mut d = doc.clone();
    let layer = d.alloc_id();
    d.layers = vec![Arc::new(Node::layer(layer, "Preview", vectorcraft_doc::LayerColor::Preset(0)))];
    let id = d.alloc_id();
    let xf = craft_geom::Affine::scale_non_uniform(w / 20.0, h / 20.0);
    d.insert(Some(layer), 0, Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf })).ok()?;
    r.render_node_thumbnail_words(&d, d.node(id)?, px, Some([255; 4]))
}

/// Symbol `name` of `doc` (an instance at its natural size, as [`render_thumb`] places it) drawn
/// into `w` × `h` pixels with its bounds `art` stretched to fill them. `None` for bounds with no
/// area. White paper goes beneath each ink plane, as in [`render_thumb`].
fn render_art(
    r: &mut vectorcraft_render::Renderer,
    doc: &Document,
    name: &str,
    art: craft_geom::Rect,
    (w, h): (u32, u32),
) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
    let (aw, ah) = (art.width(), art.height());
    if !(aw.is_finite() && ah.is_finite() && aw > 0.0 && ah > 0.0) {
        return None;
    }
    let (sw, sh) = symbol_size(doc, name);
    let mut d = doc.clone();
    let layer = d.alloc_id();
    d.layers = vec![Arc::new(Node::layer(layer, "Preview", vectorcraft_doc::LayerColor::Preset(0)))];
    let id = d.alloc_id();
    let xf = craft_geom::Affine::scale_non_uniform(sw / 20.0, sh / 20.0);
    let n = Node::new(id, NodeKind::SymbolInstance { symbol: name.into(), xf });
    let view = craft_geom::Affine::scale_non_uniform(f64::from(w) / aw, f64::from(h) / ah) * craft_geom::Affine::translate((-art.x0, -art.y0));
    let (w, h) = (u16::try_from(w).ok()?, u16::try_from(h).ok()?);
    d.insert(Some(layer), 0, n).ok()?;
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
    Some(r.render_words(&d, u32::from(w), u32::from(h), view, &opts))
}

/// Symbol `name`'s natural size in `doc`.
pub fn symbol_size(doc: &Document, name: &str) -> (f64, f64) {
    let size = doc.unknown.get(vectorcraft_doc::SYMBOL_SIZES).and_then(|m| m.get(name));
    size.and_then(|v| Some((v.get(0)?.as_f64()?, v.get(1)?.as_f64()?)))
        .unwrap_or((2.0 * vectorcraft_doc::SYMBOL_HALF, 2.0 * vectorcraft_doc::SYMBOL_HALF))
}

/// Symbol thumbnails' keys worked out and thumbnails rendered on this test thread.
#[cfg(any(test, feature = "testing"))]
pub mod counters {
    thread_local! {
        /// Keys worked out.
        pub static KEYED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
        /// Thumbnails rendered.
        pub static RENDERED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::Document;

    /// Evicts the stored pictures while leaving kept drawings alone.
    pub fn evict_pictures(ctx: &egui::Context) {
        super::symbol_thumbs(ctx).cache().retain(ctx, |_| false);
    }

    /// `render_art` of this module.
    pub fn render_art(
        r: &mut vectorcraft_render::Renderer,
        doc: &Document,
        name: &str,
        art: craft_geom::Rect,
        a4: (u32, u32),
    ) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
        super::render_art(r, doc, name, art, a4)
    }

    /// `render_thumb` of this module.
    pub fn render_thumb(r: &mut vectorcraft_render::Renderer, doc: &Document, name: &str, px: u32) -> Option<vectorcraft_render::Rendered<Vec<u32>>> {
        super::render_thumb(r, doc, name, px)
    }

    /// `thumb_px` of this module.
    pub fn thumb_px(size: f32, pixels_per_point: f32) -> u32 {
        super::thumb_px(size, pixels_per_point)
    }
}
