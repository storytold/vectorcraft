use std::collections::{HashMap, HashSet};

use vectorcraft_doc::{ColorMode, Symbol};
use vectorcraft_pdf::ArtPages;

use super::build::Frame;
use super::plan::{FlowedPathMatches, FlowedRegion, measure_thread};
use super::slots::{MAX_PAIRS, OUTLINE_REACH, drawn_box};
use super::{Affine, Arc, Document, Node, NodeId, NodeKind, Rect};

/// `doc` with its layers that don't print hidden, when it has any ([`without_undrawn`]).
fn as_printed(doc: &Document) -> Option<Box<Document>> {
    without_undrawn(doc, false)
}

/// Does the page draw `n` as far as its layer settings go? It draws no template layer, and the other
/// layers that don't print only where `non_printing` ([`Frame::non_printing`]), or in a group or a
/// symbol's art ([`non_printing_in`]).
pub(in crate::import) fn on_page(n: &Node, non_printing: bool) -> bool {
    match n.kind {
        NodeKind::Layer { template, printable, .. } => !template && (printable || non_printing),
        _ => true,
    }
}

/// `non_printing` as [`on_page`] takes it for the children of `n`: the page can hold a layer in a
/// group that only has its Print option off.
pub(in crate::import) fn non_printing_in(n: &Node, non_printing: bool) -> bool {
    non_printing || !n.is_layer()
}

/// `doc` with the layers its page doesn't draw ([`on_page`]) hidden, when it has any: the template
/// layers everywhere and, unless `non_printing`, the layers and sublayers that don't print. Only the
/// branches that hold a hidden one are copied. On the heap: drawing the layers can read the files
/// placed in them, which are drawn and compared in turn.
#[inline(never)]
pub(super) fn without_undrawn(doc: &Document, non_printing: bool) -> Option<Box<Document>> {
    fn hidden(n: &Arc<Node>, non_printing: bool) -> Option<Arc<Node>> {
        let (NodeKind::Layer { children, .. } | NodeKind::Group { children, .. }) = &n.kind else { return None };
        if !on_page(n, non_printing) {
            return n.visible.then(|| Arc::new(Node { visible: false, ..Node::clone(n) }));
        }
        let non_printing = non_printing_in(n, non_printing);
        // A template layer in a clipping object adds to the region it clips to.
        let clip = n.clipping_path_index();
        let mut changed: Option<Vec<Arc<Node>>> = None;
        for (i, c) in children.iter().enumerate().filter(|(i, _)| Some(*i) != clip) {
            if let Some(new) = hidden(c, non_printing)
                && let Some(slot) = changed.get_or_insert_with(|| children.clone()).get_mut(i)
            {
                *slot = new;
            }
        }
        let changed = changed?;
        let mut new = Node::clone(n);
        if let Some(held) = new.children_mut() {
            *held = changed;
        }
        Some(Arc::new(new))
    }
    let layers: Vec<Option<Arc<Node>>> = doc.layers.iter().map(|l| hidden(l, non_printing)).collect();
    // A symbol's art is drawn even when its root is hidden, so such a root is emptied.
    let emptied = |n: &Node| {
        let mut new = n.clone();
        if let Some(held) = new.children_mut() {
            held.clear();
        }
        Arc::new(new)
    };
    let symbols: Vec<Option<Arc<Node>>> =
        doc.symbols.iter().map(|s| if on_page(&s.art, true) { hidden(&s.art, true) } else { Some(emptied(&s.art)) }).collect();
    if layers.iter().chain(&symbols).all(Option::is_none) {
        return None;
    }
    let mut d = Box::new(doc.clone());
    let Document { layers: roots, symbols: held, .. } = &mut *d;
    let roots = roots.iter_mut().chain(held.iter_mut().map(|s| &mut s.art));
    for (root, new) in roots.zip(layers.into_iter().chain(symbols)) {
        if let Some(new) = new {
            *root = new;
        }
    }
    Some(d)
}

/// An object that reaches out of the area of the page that drew it: its id, the index of that page and the
/// object's box.
pub(super) type Overhang = (NodeId, usize, Rect);

/// The objects of `doc`, a file's pages in the areas `areas`, that show and reach out of the area of the page
/// that drew them, which `art_pages` gives. None for a single page, and no object whose page isn't known.
pub(super) fn overhangs(doc: &Document, areas: &[Rect], art_pages: Option<&ArtPages>) -> Vec<Overhang> {
    fn collect(nodes: &[Arc<Node>], areas: &[Rect], art_pages: &ArtPages, out: &mut Vec<Overhang>) {
        for n in nodes.iter().filter(|n| n.visible) {
            if n.is_layer() {
                collect(n.children().map_or(&[], Vec::as_slice), areas, art_pages, out);
            } else if let Some(page) = art_pages.page_of(n)
                && let Some(area) = areas.get(page)
                && let Some(bounds) = n.visual_bounds()
                && area.union(bounds) != *area
            {
                out.push((n.id, page, bounds));
            }
        }
    }
    let mut out = vec![];
    if let Some(art_pages) = art_pages.filter(|_| areas.len() > 1) {
        collect(&doc.layers, areas, art_pages, &mut out);
    }
    out
}

/// `doc`, a file's pages in a row, without the `overhangs` of the other pages on `area`, that of the page
/// `page`: the file's page doesn't have them. `None` when there are none.
#[inline(never)]
fn page_alone(doc: &Document, overhangs: &[Overhang], page: usize, area: Rect) -> Option<Box<Document>> {
    fn hide(n: &mut Arc<Node>, ids: &HashSet<NodeId>) {
        if n.is_layer() {
            Arc::make_mut(n).children_mut().into_iter().flatten().for_each(|child| hide(child, ids));
        } else if ids.contains(&n.id) {
            Arc::make_mut(n).visible = false;
        }
    }
    let on_it = overhangs.iter().filter(|(_, on, bounds)| *on != page && bounds.intersect(area).area() > 0.0);
    let ids: HashSet<NodeId> = on_it.map(|(id, ..)| *id).collect();
    if ids.is_empty() {
        return None;
    }
    let mut alone = Box::new(doc.clone());
    alone.layers.iter_mut().for_each(|layer| hide(layer, &ids));
    Some(alone)
}

/// Can the layers of `doc` print differently on a page in CMYK (`page_cmyk`) by the colors their
/// transparency was blended in? An RGB document saved as EPS can have its page in CMYK (the CMYK
/// PostScript option, https://helpx.adobe.com/illustrator/using/saving-artwork.html), with its
/// transparency already blended, in screen colors or in inks. The editing data doesn't say which, and
/// blend modes such as Color and Screen give other colors in each. Transparency in a symbol, a
/// pattern or a brush counts whether or not the layers use it: that only costs a drawing.
fn blends_in_either(page_cmyk: bool, doc: &Document) -> bool {
    if !page_cmyk || doc.color_mode != ColorMode::Rgb {
        return false;
    }
    let mut art = doc.layers.iter().chain(doc.symbols.iter().map(|s| &s.art)).chain(doc.patterns.iter().flat_map(|p| &p.art));
    art.any(|n| n.shows_transparency()) || vectorcraft_brush::library(doc).iter().any(|b| b.art().iter().any(|n| n.shows_transparency()))
}

/// `doc`, an RGB document, as one in CMYK, whose colors are drawn and blended as inks. On the heap,
/// as [`without_undrawn`]'s copy is.
#[inline(never)]
fn in_inks(doc: &Document) -> Box<Document> {
    let mut d = Box::new(doc.clone());
    d.color_mode = ColorMode::Cmyk;
    d
}

/// A new renderer for a comparison, on the heap, as [`without_undrawn`]'s copy is.
#[inline(never)]
fn new_renderer() -> Box<vectorcraft_render::Renderer> {
    Box::new(vectorcraft_render::Renderer::new())
}

/// A premultiplied pixel seen on white.
fn on_white(p: &[u8; 4]) -> [u32; 3] {
    let paper = 255 - u32::from(p[3]).min(255);
    [0, 1, 2].map(|i| (u32::from(p[i]) + paper).min(255))
}

/// The lightness (0 to 255, Rec. 601 weights) of a pixel seen on white.
fn lightness([r, g, b]: [u32; 3]) -> u32 {
    (r * 299 + g * 587 + b * 114) / 1000
}

/// How far (0 to 255) a pixel seen on white is from white: how much ink it has.
fn ink([r, g, b]: [u32; 3]) -> u32 {
    255 - r.min(g).min(b)
}

/// How far apart two pixels' lightness, or their ink where one is white, may be for them to look
/// alike.
const SAME_PIXEL: u32 = 48;

/// The most ink a pixel seen as white has.
const WHITE: u32 = 8;

/// Do two pixels look different: in lightness, or one inked (as a light yellow is) where the other
/// is white?
pub(in crate::import) fn differ(p: &[u8; 4], q: &[u8; 4]) -> bool {
    if p == q {
        return false;
    }
    let (p, q) = (on_white(p), on_white(q));
    let (a, b) = (ink(p), ink(q));
    lightness(p).abs_diff(lightness(q)) > SAME_PIXEL || (a.min(b) <= WHITE && a.abs_diff(b) > SAME_PIXEL)
}

/// Do two pixels look different seen on black: in lightness? An object drawn on its own and seen
/// only on white hides what it draws in white (white type over nothing looks like nothing): seen
/// on black too, that shows.
pub(in crate::import) fn differ_on_black(p: &[u8; 4], q: &[u8; 4]) -> bool {
    // Premultiplied, a pixel is what it shows on black.
    let on_black = |p: &[u8; 4]| [0, 1, 2].map(|i| u32::from(p[i]));
    p != q && lightness(on_black(p)).abs_diff(lightness(on_black(q))) > SAME_PIXEL
}

/// How far apart two pixels' red, green or blue may be for them to be the same colour (a colour
/// and its CMYK equivalent stay within it; a red and a dark red don't).
const SAME_COLOUR: u32 = 64;

/// Are two pixels different colours ([`differ`] also takes a red and a dark red of about the same
/// lightness to be alike)?
pub(in crate::import) fn differ_in_colour(p: &[u8; 4], q: &[u8; 4]) -> bool {
    if p == q {
        return false;
    }
    let (p, q) = (on_white(p), on_white(q));
    p.iter().zip(q).any(|(a, b)| a.abs_diff(b) > SAME_COLOUR)
}

/// How much two documents draw differently: the share (0 to 1) of the pixels that differ, of those
/// that differ away from type, and of those whose neighbors all differ too, away from type (where
/// one draws an object that the other doesn't, not the edges of one drawn a little differently, or
/// type laid out a little differently: a line the page sets in pieces is laid out afresh as one).
#[derive(Clone, Copy)]
pub(super) struct Difference {
    pub(super) any: f64,
    art: f64,
    pub(super) solid: f64,
    /// The share that differs in the type's areas (`any` less `art`), kept on its own when the
    /// shares of several regions are taken together ([`Self::max`]).
    typed: f64,
}

impl Difference {
    /// The share [`compare`] holds to [`MAX_DIFFERENCE`]: every pixel that differs, or with `reflow`
    /// (type laid out again from the file's text) those away from type.
    pub(super) fn weighed(&self, reflow: bool) -> f64 {
        if reflow { self.art } else { self.any }
    }

    /// Is it too much for the layers to be used? `reflow` as in [`Self::weighed`].
    pub(super) fn refused(&self, reflow: bool) -> bool {
        self.weighed(reflow) > MAX_DIFFERENCE || self.solid > MAX_SOLID_DIFFERENCE
    }

    /// The larger of each share of `self` and `other`: how two regions differ, the one that differs
    /// most for each.
    fn max(self, other: Self) -> Self {
        Self { any: self.any.max(other.any), art: self.art.max(other.art), solid: self.solid.max(other.solid), typed: self.typed.max(other.typed) }
    }

    /// Two drawings that can't be compared: every pixel differs.
    const ALL: Self = Self { any: 1.0, art: 1.0, solid: 1.0, typed: 0.0 };
}

/// The scale the comparisons draw a region at: about 400 pixels along its longer side.
pub(in crate::import) fn compare_scale(r: Rect) -> f64 {
    (400.0 / r.width().max(r.height()).max(1.0)).min(4.0)
}

/// A flattened print page made only of images. Sampling it directly at 400 pixels aliases
/// its fine edges while vector art receives coverage antialiasing. Compare both at a higher
/// resolution and apply the same reconstruction filter; keep the existing difference limits.
pub(super) fn comparison_samples(doc: &Document) -> u32 {
    let (mut images, mut vector) = (false, false);
    doc.walk(|n| match n.kind {
        NodeKind::Image(_) => images = true,
        NodeKind::Layer { .. } | NodeKind::Group { .. } | NodeKind::Path { clipping: true, .. } | NodeKind::RulerGuide { .. } => {}
        _ => vector = true,
    });
    if images && !vector { 4 } else { 1 }
}

/// Render for the page check. The comparison scale bounds the long side to 400 px, so the
/// extra samples stay bounded to 1600 px. Filter premultiplied channels, including alpha.
pub(super) fn comparison_render(
    renderer: &mut vectorcraft_render::Renderer,
    doc: &Document,
    rect: Rect,
    scale: f64,
    samples: u32,
) -> vectorcraft_render::Rendered {
    // A solid-painted PostScript mask is editable on both sides, but a flattened page or
    // drawn envelope can still represent it as an ordinary image. Compare both with smooth
    // sampling so differences at the original mask pixel edges do not reject live artwork.
    let opts = vectorcraft_render::RenderOptions { skip_templates: true, hard_image_masks: false, ..Default::default() };
    let rendered = renderer.render_region_with(doc, rect, scale * f64::from(samples), &opts);
    if samples == 1 {
        return rendered;
    }
    let (width, height) = match vectorcraft_render::raster_size(rect, scale) {
        Ok(size) => size,
        // A malformed region cannot provide a comparable raster.
        Err(_) => return rendered,
    };
    let Some(src) = image::RgbaImage::from_raw(rendered.width, rendered.height, rendered.pixels) else {
        return vectorcraft_render::Rendered { width: 0, height: 0, pixels: Vec::new() };
    };
    let pixels = image::imageops::resize(&src, width, height, image::imageops::FilterType::Triangle).into_raw();
    vectorcraft_render::Rendered { width, height, pixels }
}

/// The most pixels the pages of a frame are drawn in for a comparison, all of them together
/// ([`pixels_compared`]): the pages after those that reach it aren't compared. It holds about 67
/// letter-size pages drawn with one sample a pixel, and 4 drawn with 4 × 4 ([`comparison_samples`]).
pub(super) const MAX_PIXELS_COMPARED: u64 = 1 << 23;

/// The most pages of a frame compared, the first included, however few pixels they take.
pub(super) const MAX_PAGES_COMPARED: usize = 128;

/// How many pixels the comparisons draw the page `page` of the PDF part in, at [`compare_scale`]
/// with `samples` × `samples` samples a pixel ([`comparison_samples`]): `u64::MAX` for one that
/// can't be drawn.
pub(super) fn pixels_compared(page: Rect, samples: u32) -> u64 {
    let samples = u64::from(samples) * u64::from(samples);
    vectorcraft_render::raster_size(page, compare_scale(page)).map_or(u64::MAX, |(w, h)| (u64::from(w) * u64::from(h)).saturating_mul(samples))
}

/// The longest side (pixels) of a sheet ([`Sheet`]).
const MAX_SHEET_SIDE: f64 = 8192.0;

/// How many times its pages' pixels a sheet may have, the gaps between them included.
const SHEET_SPREAD: f64 = 2.0;

/// One page of the PDF part, drawn once.
struct Page {
    drawn: vectorcraft_render::Rendered,
    /// Where the page's own type is, in its pixels.
    page_type: Vec<Rect>,
    /// Where objects read with their art style lie, in its pixels: the page has Illustrator's
    /// rendering of the style there, the layers VectorCraft's live effects, and the two aren't
    /// held to look alike.
    restyled: Vec<Rect>,
    /// Where type of the page that the layers have as outlines lies, and those outlines, in its pixels
    /// ([`PageView::outlined`]).
    outlined: Vec<Rect>,
    /// The column and row of its pixels that its move ([`Self::region`]) took partly off its area,
    /// where the layers can draw a neighboring artboard's art and the page the space between pages:
    /// they count as alike.
    edges: Vec<Rect>,
    /// Where the page draws anything (its type, or its own outlines of type) or has its type, in its
    /// pixels row by row.
    page_marks: Vec<bool>,
    scale: f64,
    /// The page area's width and height ([`sized`]).
    size: (f64, f64),
    /// The area of the layers' document the page is compared with: its artboard ([`sized`]), moved
    /// by up to half a pixel to start on a pixel of its sheet, the page's area with it.
    region: Rect,
}

impl Page {
    /// The area `ra` of `page`, `drawn` at `scale` ([`compare_scale`]), to be compared with the layers
    /// on `region`, both moved by (`dx`, `dy`) pixels from where the artboard and page lie.
    fn on(page: &Document, drawn: vectorcraft_render::Rendered, ra: Rect, region: Rect, scale: f64, (dx, dy): (f64, f64)) -> Self {
        let mut page_type = vec![];
        type_areas(page, ra, scale, &mut page_type);
        let (w, h) = (drawn.width as usize, drawn.height as usize);
        let typed = in_areas(&page_type, w, h);
        // A pixel with nothing drawn on it is white.
        let page_marks: Vec<bool> =
            drawn.pixels.as_chunks::<4>().0.iter().zip(&typed).map(|(p, t)| *t || (p[3] != 0 && ink(on_white(p)) > WHITE)).collect();
        let (wf, hf) = (f64::from(drawn.width), f64::from(drawn.height));
        let mut edges = vec![];
        // Moved left (or up), the first column (or row) starts before the area; moved right (or
        // down), the last one ends past it.
        match dx {
            d if d > 1e-6 => edges.push(Rect::new(0.0, 0.0, 1.0, hf)),
            d if d < -1e-6 => edges.push(Rect::new(wf - 1.0, 0.0, wf, hf)),
            _ => {}
        }
        match dy {
            d if d > 1e-6 => edges.push(Rect::new(0.0, 0.0, wf, 1.0)),
            d if d < -1e-6 => edges.push(Rect::new(0.0, hf - 1.0, wf, hf)),
            _ => {}
        }
        Self { drawn, page_type, restyled: vec![], outlined: vec![], edges, page_marks, scale, size: (ra.width(), ra.height()), region }
    }

    /// The pixels that count as alike: the restyled looks' and the edges'.
    fn skipped(&self) -> Vec<Rect> {
        self.restyled.iter().chain(&self.edges).copied().collect()
    }

    /// Where [`PageView::difference_on_every_page`] counts `b`'s (on `rb`) and the page's pixels as
    /// type, in the page's pixels. With `reflow` (`b`'s type laid out again from the file's text),
    /// type counts as type only where both have something: `b`'s where the page has type or draws
    /// anything in at least [`MARKED`] of it, the page's where at least half of it lies where `b` has
    /// a text object, shown or not, or a placed file, including those in symbol instances, or has the
    /// type as outlines ([`Self::outlined`]). Elsewhere it is art the other lacks.
    fn counted_type(&self, b: &Document, rb: Rect, reflow: bool, flowed: &[Rect]) -> Vec<Rect> {
        let mut areas = vec![];
        type_areas(b, rb, self.scale, &mut areas);
        if reflow {
            let (w, h) = (self.drawn.width as usize, self.drawn.height as usize);
            let marked = shares(&self.page_marks, w, h, &areas);
            areas = areas.into_iter().zip(marked).filter(|(_, share)| *share >= MARKED).map(|(r, _)| r).collect();
            let mut texts = vec![];
            all_type_areas(b, rb, self.scale, &mut texts);
            // The document still stores the whole story in its first frame during the import.
            // Recognize page text in the visible path frame's actual flowed glyph area, without
            // expanding the visible layers' type boxes or including the gap between the boxes.
            texts.extend(flowed.iter().map(|r| {
                let r = r.inflate(OUTLINE_REACH, OUTLINE_REACH);
                Rect::new((r.x0 - rb.x0) * self.scale, (r.y0 - rb.y0) * self.scale, (r.x1 - rb.x0) * self.scale, (r.y1 - rb.y0) * self.scale)
            }));
            let on_layers = shares(&in_areas(&texts, w, h), w, h, &self.page_type);
            areas.extend(self.page_type.iter().zip(on_layers).filter(|(_, share)| *share >= 0.5).map(|(r, _)| *r));
            areas.extend(&self.outlined);
        } else {
            areas.extend(&self.page_type);
        }
        areas
    }
}

/// `r` in the pixels of `region` drawn at `scale`.
fn in_pixels(r: Rect, region: Rect, scale: f64) -> Rect {
    Rect::new((r.x0 - region.x0) * scale, (r.y0 - region.y0) * scale, (r.x1 - region.x0) * scale, (r.y1 - region.y0) * scale)
}

/// `rb`, or when its sides are within half a point of `size` (a page area's, as an artboard taken for
/// its page is), the area of that size at its top-left: the layers are drawn on it, so that both
/// drawings have the same number of pixels.
fn sized((w, h): (f64, f64), rb: Rect) -> Rect {
    if (rb.width() - w).abs() <= 0.5 && (rb.height() - h).abs() <= 0.5 { Rect::new(rb.x0, rb.y0, rb.x0 + w, rb.y0 + h) } else { rb }
}

/// An area of the layers' document that holds the areas of some of the pages drawn at one scale,
/// each starting on one of its pixels: the layers are drawn on it once for all of them, and cut
/// apart.
struct Sheet {
    rect: Rect,
    scale: f64,
    /// Its pages, as [`PageView::regions`] counts them.
    pages: Vec<usize>,
    /// How many pixels its pages take.
    pixels: f64,
}

impl Sheet {
    /// The move (less than half a pixel) that makes `region` start on one of the sheet's pixels, and
    /// the sheet's area with it: `None` when the sheet would then be too large ([`MAX_SHEET_SIDE`],
    /// [`SHEET_SPREAD`]).
    fn room(&self, region: Rect) -> Option<((f64, f64), Rect)> {
        let s = self.scale;
        let off = |v: f64, from: f64| {
            let px = (v - from) * s;
            (px - px.round()) / s
        };
        let (dx, dy) = (off(region.x0, self.rect.x0), off(region.y0, self.rect.y0));
        let moved = Rect::new(region.x0 - dx, region.y0 - dy, region.x1 - dx, region.y1 - dy);
        let all = self.rect.union(moved);
        let (w, h) = (all.width() * s, all.height() * s);
        let pixels = self.pixels + moved.width() * s * moved.height() * s;
        (w.is_finite() && h.is_finite() && w.max(h) <= MAX_SHEET_SIDE && w * h <= SHEET_SPREAD * pixels).then_some(((dx, dy), all))
    }
}

/// How many documents' drawings a [`PageView`] keeps.
const KEPT_DOCUMENTS: usize = 2;

/// The layers of one document as drawn on the pages' areas, kept between comparisons.
struct Drawn {
    /// The document's layers, held so that a document changed since never shares them. Only the
    /// layers are compared: the import changes the documents it compares in their layers, and two
    /// documents with the same layers and other symbols, patterns, swatches or color mode would
    /// share their drawings.
    layers: Vec<Arc<Node>>,
    /// Is this an RGB document whose layers are drawn in inks ([`in_inks`]), and not in its own
    /// screen colors ([`PageView::choose_colors`])?
    inks: bool,
    /// Each page's drawing, once drawn.
    pages: Vec<Option<Layered>>,
    /// Each page's drawing in the other colors than `pages`, once drawn, when the document can be
    /// blended in either ([`blends_in_either`]).
    other: Option<Vec<Option<Layered>>>,
}

impl Drawn {
    /// Are these the drawings of `b`, for `n` pages?
    fn of(&self, b: &Document, n: usize) -> bool {
        self.pages.len() == n && self.layers.len() == b.layers.len() && self.layers.iter().zip(&b.layers).all(|(x, y)| Arc::ptr_eq(x, y))
    }

    /// Take the drawings in the other colors: `false` when the document isn't blended in either.
    fn swap_colors(&mut self) -> bool {
        let Some(other) = &mut self.other else { return false };
        std::mem::swap(&mut self.pages, other);
        self.inks = !self.inks;
        true
    }
}

/// The layers drawn on one page's area, with how they differ from the page once weighed.
struct Layered {
    pixels: vectorcraft_render::Rendered,
    /// [`compared`] as [`PageView::difference_on_every_page`] weighs it, without and with `reflow`.
    laid: Option<Difference>,
    reflowed: Option<(Vec<Rect>, Difference)>,
    /// [`colour_share`].
    colour: Option<f64>,
}

impl Layered {
    /// The drawing `pixels`, not weighed yet.
    fn drawn(pixels: vectorcraft_render::Rendered) -> Self {
        Self { pixels, laid: None, reflowed: None, colour: None }
    }
}

/// Budgeted flowed glyph regions of already recognized path frames. The comparison may also weigh
/// alternate layer readings and removals, so a region is available only while its whole thread
/// still has the same ordered text objects and their geometry. Keep references and the recognized path shares;
/// each page can use their measured regions without flowing the story again.
#[derive(Default)]
pub(super) struct FlowedPaths {
    threads: std::collections::HashMap<NodeId, FlowedThread>,
}

struct FlowedThread {
    frames: Vec<Arc<Node>>,
    regions: Vec<(NodeId, FlowedRegion)>,
}

impl FlowedPaths {
    pub(super) fn new(doc: &Document, made: &[(u32, usize, NodeId)], matches: FlowedPathMatches) -> Self {
        let mut by_id: std::collections::HashMap<_, _> = matches
            .into_iter()
            .filter_map(|(frame, glyphs)| {
                let i = made.binary_search_by_key(&frame, |&(story, frame, _)| (story, frame)).ok()?;
                Some((made[i].2, glyphs))
            })
            .collect();
        let mut paths = Self::default();
        if by_id.is_empty() {
            return paths;
        }
        for thread in &doc.text_threads {
            let regions: Vec<_> = thread.iter().filter_map(|id| by_id.remove(id).map(|region| (*id, region))).collect();
            if regions.is_empty() {
                continue;
            }
            if let (Some(&head), Some(frames)) = (thread.first(), thread.iter().map(|id| doc.node_arc(*id).cloned()).collect::<Option<Vec<_>>>()) {
                paths.threads.insert(head, FlowedThread { frames, regions });
            }
        }
        paths
    }

    /// Wrapping changes the preceding area frames before the page is weighed. Measure affected threads again, keeping
    /// a recognized path only when the same share still reaches it. Later alternate readings still need an exact snapshot.
    pub(super) fn refresh_wrapped(&mut self, doc: &Document) {
        if self.threads.is_empty() {
            return;
        }
        let mut budget = MAX_PAIRS;
        for thread in &doc.text_threads {
            let Some(saved) = thread.first().and_then(|head| self.threads.get_mut(head)) else { continue };
            if !saved.matches(doc, thread) {
                saved.refresh(doc, thread, &mut budget);
            }
        }
    }

    fn regions(&self, doc: &Document, reflow: bool) -> Vec<Rect> {
        if !reflow || self.threads.is_empty() {
            return vec![];
        }
        let mut areas = vec![];
        for thread in &doc.text_threads {
            let Some(saved) = thread.first().and_then(|head| self.threads.get(head)) else { continue };
            if saved.matches(doc, thread) {
                areas.extend(saved.regions.iter().filter(|(id, _)| doc.is_visible(*id)).map(|(_, region)| region.glyphs));
            }
        }
        areas
    }
}

impl FlowedThread {
    fn matches(&self, doc: &Document, thread: &[NodeId]) -> bool {
        thread.len() == self.frames.len()
            && thread.iter().zip(&self.frames).all(|(&id, old)| id == old.id && doc.node_arc(id).is_some_and(|node| same_thread_frame(node, old)))
    }

    fn refresh(&mut self, doc: &Document, ids: &[NodeId], budget: &mut usize) {
        let old: std::collections::HashMap<_, _> = std::mem::take(&mut self.regions).into_iter().collect();
        let Some(frames) = ids.iter().map(|id| doc.node_arc(*id).cloned()).collect::<Option<Vec<_>>>() else { return };
        let Some(texts) = frames
            .iter()
            .map(|node| match &node.kind {
                NodeKind::Text(text) => Some(text.as_ref()),
                _ => None,
            })
            .collect::<Option<Vec<_>>>()
        else {
            return;
        };
        if frames.len() != self.frames.len() || frames.iter().zip(&self.frames).any(|(a, b)| a.id != b.id) {
            return;
        }
        let paths: Vec<_> = frames
            .iter()
            .zip(&texts)
            .map(|(node, text)| {
                (old.contains_key(&node.id) && matches!(text.kind, vectorcraft_doc::TextKind::OnPath { .. })).then_some(node.as_ref())
            })
            .collect();
        let Some(measured) = measure_thread(&texts, &paths, budget) else { return };
        self.regions = ids
            .iter()
            .zip(measured)
            .filter_map(|(&id, (text, glyphs))| {
                old.get(&id)?.text.split_whitespace().eq(text.split_whitespace()).then_some((id, FlowedRegion { text, glyphs: glyphs? }))
            })
            .collect();
        self.frames = frames;
    }
}

/// Name-only changes during page verification do not change a thread's layout. Reject changed
/// text, frame geometry or appearance even when the replacement kept the same node ID.
fn same_thread_frame(node: &Arc<Node>, saved: &Arc<Node>) -> bool {
    Arc::ptr_eq(node, saved)
        || (matches!((&node.kind, &saved.kind), (NodeKind::Text(a), NodeKind::Text(b)) if a == b) && node.appearance == saved.appearance)
}

/// The pages drawn once, to weigh the layers' art against them, and the layers' drawings of the last
/// two documents weighed. The layers are drawn with a renderer of their own, which keeps their decoded
/// images between draws (the page's images can share their keys and not their pixels, so the two
/// don't share one).
pub(super) struct PageView {
    /// The frame's first page, then its other pages ([`Frame::more`]).
    pages: Vec<Page>,
    /// The areas in the layers' document that the pages are compared on, as the frame gives them.
    boards: Vec<Rect>,
    sheets: Vec<Sheet>,
    samples: u32,
    layers: Box<vectorcraft_render::Renderer>,
    flowed_paths: FlowedPaths,
    /// Outlined type areas in the layers' coordinates for comparison beyond the page.
    outlined: Vec<Rect>,
    /// As the frame's.
    non_printing: bool,
    /// Is the page in CMYK?
    cmyk: bool,
    /// Is the layers' type all laid out again ([`compare`]'s `type_reflow`)? Their colors are then
    /// chosen by the art away from it ([`Self::choose_colors`]).
    reflow: bool,
    /// The areas of the layers' document left out of the comparisons ([`Self::restyled`]).
    left_out: Vec<Rect>,
    /// The drawings of the last [`KEPT_DOCUMENTS`] documents weighed, the last one weighed last (the
    /// import weighs two readings of a file back and forth).
    drawn: Vec<Drawn>,
    /// The drawings of the last document [`Self::weigh_without`] weighed, with their shares.
    without: Vec<(usize, vectorcraft_render::Rendered, f64)>,
    /// How many times the layers were drawn.
    pub(super) draws: usize,
}

impl PageView {
    pub(super) fn new(frame: &Frame<'_>) -> Self {
        let samples = comparison_samples(frame.page);
        // Each page's area, the area of the layers' document it is compared with, and its scale.
        let (mut planned, mut boards, mut sheets) = (vec![], vec![], Vec::<Sheet>::new());
        for (ra, rb) in std::iter::once((frame.page_rect, frame.rect)).chain(frame.more.iter().copied()) {
            let (scale, i) = (compare_scale(ra), planned.len());
            let region = sized((ra.width(), ra.height()), rb);
            let pixels = region.width() * scale * region.height() * scale;
            // A page whose drawings are resampled ([`comparison_samples`]) is drawn on its own.
            // Pages of one size can have scales a rounding error apart: they take the sheet's.
            let room = sheets.last().filter(|s| samples == 1 && (s.scale - scale).abs() <= scale * 1e-9).and_then(|s| s.room(region));
            let (dx, dy, scale) = match (room, sheets.last_mut()) {
                (Some(((dx, dy), all)), Some(sheet)) => {
                    sheet.rect = all;
                    sheet.pixels += pixels;
                    sheet.pages.push(i);
                    (dx, dy, sheet.scale)
                }
                _ => {
                    sheets.push(Sheet { rect: region, scale, pages: vec![i], pixels });
                    (0.0, 0.0, scale)
                }
            };
            let moved = |r: Rect| Rect::new(r.x0 - dx, r.y0 - dy, r.x1 - dx, r.y1 - dy);
            planned.push((moved(ra), moved(region), scale, (dx * scale, dy * scale)));
            boards.push(rb);
        }
        // Drawn on nothing and then seen on white: blending modes have no page to blend with, as in
        // the app that wrote the file.
        let mut renderer = new_renderer();
        let areas: Vec<Rect> = frame.pages.iter().map(|(area, _)| *area).collect();
        let overhangs = overhangs(frame.page, &areas, frame.art_pages);
        let pages = planned
            .into_iter()
            .enumerate()
            .map(|(i, (ra, region, scale, moved))| {
                let alone = page_alone(frame.page, &overhangs, i, ra);
                let page = alone.as_deref().unwrap_or(frame.page);
                Page::on(page, comparison_render(&mut renderer, page, ra, scale, samples), ra, region, scale, moved)
            })
            .collect();
        Self {
            pages,
            boards,
            sheets,
            samples,
            layers: new_renderer(),
            flowed_paths: FlowedPaths::default(),
            outlined: vec![],
            non_printing: frame.non_printing,
            cmyk: frame.page.color_mode == ColorMode::Cmyk,
            reflow: false,
            left_out: vec![],
            drawn: vec![],
            without: vec![],
            draws: 0,
        }
    }

    pub(super) fn with_flowed_paths(mut self, paths: FlowedPaths) -> Self {
        self.flowed_paths = paths;
        self
    }

    /// The layers will be weighed with this `reflow`.
    pub(super) fn with_reflow(mut self, reflow: bool) -> Self {
        self.reflow = reflow;
        self
    }

    /// `doc` as it is drawn to be weighed, when that isn't as it is: with only the layers the page was
    /// written with showing, and in inks when the document last weighed (`doc`, or the one it was made
    /// from by taking an object out) is drawn in them ([`Drawn::inks`]).
    fn page_layers(&self, doc: &Document) -> Option<Box<Document>> {
        let printed = without_undrawn(doc, self.non_printing);
        if self.drawn.last().is_some_and(|d| d.inks) { Some(in_inks(printed.as_deref().unwrap_or(doc))) } else { printed }
    }

    /// The drawings of `b`, a document not drawn yet: none, unless its transparency can be blended
    /// both in screen colors and in inks on the pages ([`blends_in_either`]). Then it is drawn on every
    /// page in screen colors and, when those differ notably from the pages, in inks. Its drawings are
    /// the ones that [`compare`] doesn't refuse, else the ones closer to the pages, all of them together
    /// ([`Self::off_the_pages`]). The others are kept for [`compare`], which also weighs the art past
    /// the page and takes them when it refuses these.
    fn choose_colors(&mut self, b: &Document) -> Drawn {
        let none = |n: usize| (0..n).map(|_| None).collect::<Vec<Option<Layered>>>();
        let n = self.pages.len();
        let mut chosen = Drawn { layers: b.layers.clone(), inks: false, pages: none(n), other: None };
        let printed = without_undrawn(b, self.non_printing);
        let b = printed.as_deref().unwrap_or(b);
        if !blends_in_either(self.cmyk, b) {
            return chosen;
        }
        let every: Vec<usize> = (0..n).collect();
        let on_screen = self.draw(b, &every);
        let screen_off = self.off_the_pages(b, &on_screen);
        let in_ink = if screen_off > (false, NOTABLE_DIFFERENCE) { self.draw(&in_inks(b), &every) } else { vec![] };
        let inks_closer = !in_ink.is_empty() && self.off_the_pages(b, &in_ink) < screen_off;
        let mut other = none(n);
        for (drawings, slots) in [(on_screen, &mut chosen.pages), (in_ink, &mut other)] {
            for (i, pixels) in drawings {
                if let Some(slot) = slots.get_mut(i) {
                    *slot = Some(Layered::drawn(pixels));
                }
            }
        }
        chosen.other = Some(other);
        if inks_closer {
            chosen.swap_colors();
        }
        chosen
    }

    /// How far the drawings `drawn` of `b` (as printed) are from their pages: whether [`compare`]
    /// refuses one of them, and the shares that it can refuse them for, added up.
    fn off_the_pages(&self, b: &Document, drawn: &[(usize, vectorcraft_render::Rendered)]) -> (bool, f64) {
        let flowed = self.flowed_paths.regions(b, self.reflow);
        let (mut refused, mut off) = (false, 0.0);
        for (page, pixels) in drawn.iter().filter_map(|(i, d)| Some((self.pages.get(*i)?, d))) {
            let areas = page.counted_type(b, page.region, self.reflow, &flowed);
            let diff = compared(&page.drawn, pixels, &areas, &page.skipped());
            refused |= diff.refused(self.reflow);
            off += diff.weighed(self.reflow) + diff.solid;
        }
        (refused, off)
    }

    /// Weigh `b` in the other colors from now on: `false` when it can't be blended in either.
    fn swap_colors(&mut self, b: &Document) -> bool {
        self.layered(b, &[]);
        self.drawn.last_mut().is_some_and(Drawn::swap_colors)
    }

    /// The share (0 to 1) of the pixels that `b`, an RGB document whose layers are weighed drawn in
    /// inks, draws in another color in its own screen colors ([`colour_share`]), on the page where that
    /// is the most: 0 when they are weighed in the colors `b` draws in.
    fn screen_difference(&mut self, b: &Document) -> f64 {
        let all: Vec<usize> = (0..self.pages.len()).collect();
        self.layered(b, &all);
        if !self.drawn.last().is_some_and(|d| d.inks) {
            return 0.0;
        }
        self.swap_colors(b);
        self.layered(b, &all);
        self.swap_colors(b);
        let Some(Drawn { pages, other: Some(on_screen), .. }) = self.drawn.last() else { return 0.0 };
        let both = pages.iter().flatten().zip(on_screen.iter().flatten());
        both.map(|(inks, screen)| colour_share(&screen.pixels, &inks.pixels, &[])).fold(0.0, f64::max)
    }

    /// The areas in the layers' document that the pages are compared on: `rb` for the first page,
    /// then each other page's artboard.
    pub(super) fn regions(&self, rb: Rect) -> Vec<Rect> {
        std::iter::once(rb).chain(self.boards.iter().skip(1).copied()).collect()
    }

    /// Leave the drawn looks in `looks` (on `region`, the first page's area in the layers' document)
    /// out of the comparisons ([`Structure::restyled`](ai::Structure)), on the other pages' artboards
    /// and past the first page too.
    pub(super) fn restyled(&mut self, looks: &[Rect], region: Rect) {
        self.left_out = looks.iter().map(|r| r.inflate(OUTLINE_REACH, OUTLINE_REACH)).collect();
        for (i, page) in self.pages.iter_mut().enumerate() {
            let (s, region) = (page.scale, if i == 0 { region } else { page.region });
            page.restyled = self.left_out.iter().map(|r| in_pixels(*r, region, s)).collect();
        }
        self.drawn.clear();
    }

    /// Counts outlined type areas as type when comparing reflowed text. Each page gets the areas
    /// that touch its region, converted to its pixels.
    pub(super) fn outlined(&mut self, areas: &[Rect], region: Rect) {
        self.outlined.clear();
        self.outlined.extend_from_slice(areas);
        for (i, page) in self.pages.iter_mut().enumerate() {
            let region = if i == 0 { region } else { page.region };
            page.outlined = areas.iter().filter(|r| region.overlaps(**r)).map(|r| in_pixels(*r, region, page.scale)).collect();
        }
        self.drawn.clear();
    }

    /// `b`, as printed, drawn on the areas of the pages `wanted`: on their sheet when they are more
    /// than one and take at least half its pixels, else each on its own.
    fn draw(&mut self, b: &Document, wanted: &[usize]) -> Vec<(usize, vectorcraft_render::Rendered)> {
        let mut out = vec![];
        for sheet in &self.sheets {
            let on: Vec<usize> = sheet.pages.iter().copied().filter(|i| wanted.contains(i)).collect();
            let s = sheet.scale;
            let taken: f64 = on.iter().filter_map(|i| self.pages.get(*i)).map(|p| p.region.width() * s * p.region.height() * s).sum();
            // A pixel more on the right and at the bottom, for the pages' areas rounded up.
            let whole = (on.len() > 1 && taken * 2.0 >= sheet.rect.width() * s * sheet.rect.height() * s).then(|| {
                self.draws += 1;
                let r = sheet.rect;
                comparison_render(&mut self.layers, b, Rect::new(r.x0, r.y0, r.x1 + 1.0 / s, r.y1 + 1.0 / s), s, 1)
            });
            for i in on {
                let Some(page) = self.pages.get(i) else { continue };
                let r = page.region;
                let part = whole
                    .as_ref()
                    .zip(vectorcraft_render::raster_size(r, s).ok())
                    .and_then(|(whole, (w, h))| cut(whole, (r.x0 - sheet.rect.x0) * s, (r.y0 - sheet.rect.y0) * s, w, h));
                let drawn = match part {
                    Some(part) => part,
                    None => {
                        self.draws += 1;
                        comparison_render(&mut self.layers, b, r, page.scale, self.samples)
                    }
                };
                out.push((i, drawn));
            }
        }
        out
    }

    /// Have the layers of `b` drawn on the pages `wanted`, keeping those already drawn when `b` is the
    /// document last drawn.
    fn layered(&mut self, b: &Document, wanted: &[usize]) {
        let n = self.pages.len();
        match self.drawn.iter().position(|d| d.of(b, n)) {
            Some(at) => {
                let kept = self.drawn.remove(at);
                self.drawn.push(kept);
            }
            None => {
                let drawn = self.choose_colors(b);
                if self.drawn.len() >= KEPT_DOCUMENTS {
                    self.drawn.remove(0);
                }
                self.drawn.push(drawn);
            }
        }
        let missing: Vec<usize> =
            wanted.iter().copied().filter(|i| self.drawn.last().and_then(|d| d.pages.get(*i)).is_some_and(Option::is_none)).collect();
        if missing.is_empty() {
            return;
        }
        // Use the layers the page was written with.
        let printed = self.page_layers(b);
        for (i, pixels) in self.draw(printed.as_deref().unwrap_or(b), &missing) {
            if let Some(slot) = self.drawn.last_mut().and_then(|d| d.pages.get_mut(i)) {
                *slot = Some(Layered::drawn(pixels));
            }
        }
    }

    /// How `b` draws differently from each page ([`compared`]), the first on `rb` (its frame's area,
    /// or another rectangle its size), the others on their artboards.
    pub(super) fn differences(&mut self, b: &Document, rb: Rect, reflow: bool) -> Vec<Difference> {
        let all: Vec<usize> = (0..self.pages.len()).collect();
        self.layered(b, &all);
        let printed = self.page_layers(b);
        let printed = printed.as_deref().unwrap_or(b);
        let flowed = self.flowed_paths.regions(printed, reflow);
        let mut out = vec![];
        for i in all {
            let d = if i == 0 && self.boards.first() != Some(&rb) {
                self.elsewhere(printed, rb, reflow, &flowed)
            } else {
                self.weighed(i, printed, reflow, &flowed)
            };
            out.push(d);
        }
        out
    }

    /// The first page compared with `b` (as printed) on `rb`, drawn for it alone.
    fn elsewhere(&mut self, b: &Document, rb: Rect, reflow: bool, flowed: &[Rect]) -> Difference {
        let Some(page) = self.pages.first() else { return Difference::ALL };
        let rb = sized(page.size, rb);
        self.draws += 1;
        let y = comparison_render(&mut self.layers, b, rb, page.scale, self.samples);
        compared(&page.drawn, &y, &page.counted_type(b, rb, reflow, flowed), &page.skipped())
    }

    /// Page `i` compared with its drawing of `b` (as printed, already drawn), weighed once.
    fn weighed(&mut self, i: usize, b: &Document, reflow: bool, flowed: &[Rect]) -> Difference {
        let Some((page, Some(layered))) = self.pages.get(i).zip(self.drawn.last_mut().and_then(|d| d.pages.get_mut(i))) else {
            return Difference::ALL;
        };
        let measure = || compared(&page.drawn, &layered.pixels, &page.counted_type(b, page.region, reflow, flowed), &page.skipped());
        if reflow {
            if let Some((regions, diff)) = &layered.reflowed
                && regions.as_slice() == flowed
            {
                return *diff;
            }
            let diff = measure();
            layered.reflowed = Some((flowed.to_vec(), diff));
            diff
        } else {
            *layered.laid.get_or_insert_with(measure)
        }
    }

    /// [`Self::differences`] taken together: each share is that of the page that differs most.
    pub(super) fn difference_on_every_page(&mut self, b: &Document, rb: Rect, reflow: bool) -> Difference {
        self.differences(b, rb, reflow).into_iter().reduce(Difference::max).unwrap_or(Difference::ALL)
    }

    /// How `b` draws differently from the pages ([`Self::difference_on_every_page`]), and the boxes
    /// (in `b`'s terms) around each patch of the pixels counted in its `solid` share (they and all
    /// their neighbors differ, away from type), neighbors touching corner to corner counting as one
    /// patch. `None` when the two drawings of a page aren't the same size.
    pub(super) fn solid_regions_on_every_page(&mut self, b: &Document, reflow: bool) -> Option<(Difference, Vec<Rect>)> {
        let all: Vec<usize> = (0..self.pages.len()).collect();
        self.layered(b, &all);
        let printed = self.page_layers(b);
        let b = printed.as_deref().unwrap_or(b);
        let flowed = self.flowed_paths.regions(b, reflow);
        let (mut diff, mut regions) = (Difference { any: 0.0, art: 0.0, solid: 0.0, typed: 0.0 }, vec![]);
        for (page, layered) in self.pages.iter().zip(&self.drawn.last()?.pages) {
            let y = &layered.as_ref()?.pixels;
            let (d, solid) = compared_with_solid(&page.drawn, y, &page.counted_type(b, page.region, reflow, &flowed), &page.skipped());
            regions.extend(patches(solid, y.width as usize, y.height as usize, page.region, page.scale, self.samples)?);
            diff = diff.max(d);
        }
        Some((diff, regions))
    }

    /// The share (0 to 1) of the pixels where `b` on page `i`'s area draws another color than the
    /// page ([`colour_share`]).
    fn colour_difference(&mut self, i: usize, b: &Document) -> f64 {
        self.layered(b, &[i]);
        let Some((page, Some(layered))) = self.pages.get(i).zip(self.drawn.last_mut().and_then(|d| d.pages.get_mut(i))) else { return 1.0 };
        *layered.colour.get_or_insert_with(|| colour_share(&page.drawn, &layered.pixels, &page.edges))
    }

    /// `doc`'s and `without`'s shares ([`colour_share`]) on each of the pages `on`, `without` being
    /// `doc` with an object taken out that lies on those pages only. `without`'s drawings are kept
    /// for [`Self::adopt`].
    pub(super) fn weigh_without(&mut self, doc: &Document, without: &Document, on: &[usize]) -> Vec<(usize, f64, f64)> {
        self.layered(doc, on);
        let printed = self.page_layers(without);
        let drawn = self.draw(printed.as_deref().unwrap_or(without), on);
        let mut shares = vec![];
        self.without.clear();
        for (i, pixels) in drawn {
            let before = self.colour_difference(i, doc);
            let Some(page) = self.pages.get(i) else { continue };
            let after = colour_share(&page.drawn, &pixels, &page.edges);
            shares.push((i, before, after));
            self.without.push((i, pixels, after));
        }
        shares
    }

    /// `doc` now has the object [`Self::weigh_without`] last took out taken out: its drawings are the
    /// ones made without the object on the pages it lay on, and the ones kept on the others.
    pub(super) fn adopt(&mut self, doc: &Document) {
        let without = std::mem::take(&mut self.without);
        let Some(drawn) = self.drawn.last_mut() else { return };
        drawn.layers = doc.layers.clone();
        // The type areas on a page can reach past the object's box.
        for layered in drawn.pages.iter_mut().flatten() {
            (layered.laid, layered.reflowed) = (None, None);
        }
        for layered in drawn.other.iter_mut().flatten().flatten() {
            (layered.laid, layered.reflowed) = (None, None);
        }
        for (i, pixels, colour) in without {
            if let Some(slot) = drawn.other.as_mut().and_then(|other| other.get_mut(i)) {
                *slot = None;
            }
            if let Some(slot) = drawn.pages.get_mut(i) {
                *slot = Some(Layered { colour: Some(colour), ..Layered::drawn(pixels) });
            }
        }
    }

    /// Which pixels of each of the pages `on` `art` inks (draws over with an alpha above 8 of 255),
    /// drawn as the layers are drawn on them, row by row.
    pub(super) fn inked(&mut self, art: &Document, on: &[usize]) -> Vec<(usize, Vec<bool>)> {
        self.draw(art, on)
            .into_iter()
            .map(|(i, drawn)| (i, drawn.pixels.as_chunks::<4>().0.iter().map(|p| u32::from(p[3]) > WHITE).collect()))
            .collect()
    }

    /// Of the pixels of page `i` that `marks` marks (row by row), how many `b` draws differently from
    /// the page, as [`compared`] counts them: those that differ (with `reflow`, those away from type),
    /// and those that differ with all their neighbors, away from type. `None` when `marks` isn't the
    /// page's size.
    pub(super) fn differing_in(&mut self, b: &Document, i: usize, marks: &[bool], reflow: bool) -> Option<(usize, usize)> {
        self.layered(b, &[i]);
        let printed = self.page_layers(b);
        let b = printed.as_deref().unwrap_or(b);
        let flowed = self.flowed_paths.regions(b, reflow);
        let page = self.pages.get(i)?;
        let layered = self.drawn.last()?.pages.get(i)?.as_ref()?;
        let (differs, typed, solid) =
            differing_pixels(&page.drawn, &layered.pixels, &page.counted_type(b, page.region, reflow, &flowed), &page.skipped())?;
        if marks.len() != differs.len() {
            return None;
        }
        let any = marks.iter().zip(&differs).zip(&typed).filter(|((m, d), t)| **m && **d && !(reflow && **t)).count();
        let solid = marks.iter().zip(&solid).filter(|(m, s)| **m && **s).count();
        Some((any, solid))
    }
}

/// The `w` × `h` pixels of `from` from pixel (`x`, `y`): `None` unless they lie in it, from a pixel.
fn cut(from: &vectorcraft_render::Rendered, x: f64, y: f64, w: u32, h: u32) -> Option<vectorcraft_render::Rendered> {
    let (rx, ry) = (x.round(), y.round());
    if !((x - rx).abs() < 0.01 && (y - ry).abs() < 0.01 && rx >= 0.0 && ry >= 0.0) {
        return None;
    }
    let (x, y, wu, hu) = (rx as usize, ry as usize, w as usize, h as usize);
    let stride = from.width as usize * 4;
    if x + wu > from.width as usize || y + hu > from.height as usize {
        return None;
    }
    let mut pixels = Vec::with_capacity(wu * hu * 4);
    for row in y..y + hu {
        pixels.extend_from_slice(from.pixels.get(row * stride + x * 4..row * stride + (x + wu) * 4)?);
    }
    Some(vectorcraft_render::Rendered { width: w, height: h, pixels })
}

/// The boxes (in the terms of the document drawn on `rb` at `scale` with `samples` × `samples`
/// samples a pixel, [`comparison_render`]) around each patch of the `w` × `h` pixels `solid` marks,
/// neighbors touching corner to corner counting as one patch. `None` when `solid` doesn't have that
/// many pixels.
fn patches(mut solid: Vec<bool>, w: usize, h: usize, rb: Rect, scale: f64, samples: u32) -> Option<Vec<Rect>> {
    if solid.len() != w * h {
        return None;
    }
    // A pixel's size in points: [`comparison_render`] draws at `scale * samples`, rounds that
    // raster to whole pixels and resizes it to `w` × `h`, so the two sizes can round differently.
    let k = f64::from(samples);
    let drawn = vectorcraft_render::raster_size(rb, scale * k).map_or((w as f64, h as f64), |(dw, dh)| (f64::from(dw), f64::from(dh)));
    let pitch = (drawn.0 / (w as f64 * k * scale), drawn.1 / (h as f64 * k * scale));
    let mut regions = vec![];
    let mut stack = vec![];
    for start in 0..solid.len() {
        if !solid.get(start).copied().unwrap_or(false) {
            continue;
        }
        // The patch's pixels are cleared as they are taken, so each is taken once.
        if let Some(s) = solid.get_mut(start) {
            *s = false;
        }
        stack.push(start);
        let (mut i0, mut j0, mut i1, mut j1) = (start % w, start / w, start % w, start / w);
        while let Some(k) = stack.pop() {
            let (i, j) = (k % w, k / w);
            (i0, j0, i1, j1) = (i0.min(i), j0.min(j), i1.max(i), j1.max(j));
            for n in j.saturating_sub(1)..=(j + 1).min(h - 1) {
                for m in i.saturating_sub(1)..=(i + 1).min(w - 1) {
                    if let Some(s) = solid.get_mut(n * w + m).filter(|s| **s) {
                        *s = false;
                        stack.push(n * w + m);
                    }
                }
            }
        }
        let at = |i: usize, j: usize| (rb.x0 + i as f64 * pitch.0, rb.y0 + j as f64 * pitch.1);
        let ((x0, y0), (x1, y1)) = (at(i0, j0), at(i1 + 1, j1 + 1));
        regions.push(Rect::new(x0, y0, x1, y1));
    }
    Some(regions)
}

/// The share (0 to 1) of the pixels where `y` draws another color than the page `x`
/// ([`differ_in_colour`]), type included and pixels in `skip` counting as alike: what taking an
/// object out of the layers changes there, when it is covered by one of about the same lightness
/// (#1102).
fn colour_share(x: &vectorcraft_render::Rendered, y: &vectorcraft_render::Rendered, skip: &[Rect]) -> f64 {
    if (y.width, y.height) != (x.width, x.height) {
        return 1.0;
    }
    let skipped = in_areas(skip, x.width as usize, x.height as usize);
    let differing = x
        .pixels
        .as_chunks::<4>()
        .0
        .iter()
        .zip(y.pixels.as_chunks::<4>().0)
        .zip(&skipped)
        .filter(|((p, q), s)| !**s && differ_in_colour(p, q))
        .count();
    differing as f64 / (f64::from(y.width) * f64::from(y.height)).max(1.0)
}

/// How `a` on `ra` and `b` on `rb` (rectangles of the same size) draw differently ([`compared`]),
/// for a region other than the page's ([`PageView`] draws that one once), away from the areas
/// `left_out` of `b`. The areas `outlined` of `b` count as type.
#[inline(never)]
fn difference(a: &Document, ra: Rect, b: &Document, rb: Rect, left_out: &[Rect], outlined: &[Rect]) -> Difference {
    let scale = compare_scale(ra);
    // A renderer each: the two documents' images can share their keys and not their pixels.
    let samples = comparison_samples(a);
    let x = comparison_render(&mut new_renderer(), a, ra, scale, samples);
    let y = comparison_render(&mut new_renderer(), b, rb, scale, samples);
    let mut areas = vec![];
    type_areas(a, ra, scale, &mut areas);
    type_areas(b, rb, scale, &mut areas);
    areas.extend(outlined.iter().map(|r| in_pixels(*r, rb, scale)));
    let left_out: Vec<Rect> = left_out.iter().map(|r| in_pixels(*r, rb, scale)).collect();
    compared(&x, &y, &areas, &left_out)
}

/// The raster of one visible page, reused while weighing its candidate artboards.
pub(super) struct PageComparison<'a> {
    page: vectorcraft_render::Rendered,
    layers: &'a Document,
    /// `layers` as they print, when that isn't as they are ([`as_printed`]).
    printed: Option<Box<Document>>,
    layer_renderer: Box<vectorcraft_render::Renderer>,
    /// The layers in inks, with a renderer of their own, when the page's transparency can be blended
    /// in either colors ([`blends_in_either`]).
    in_inks: Option<(Box<Document>, Box<vectorcraft_render::Renderer>)>,
    scale: f64,
    samples: u32,
}

impl<'a> PageComparison<'a> {
    /// The page of `visible` with this index and area, drawn without the `overhangs` of the other pages on it
    /// ([`page_alone`]), to compare the artboards of `layers` with.
    pub(super) fn new(visible: &Document, (index, area): (usize, Rect), overhangs: &[Overhang], layers: &'a Document) -> Self {
        let alone = page_alone(visible, overhangs, index, area);
        let visible = alone.as_deref().unwrap_or(visible);
        let printed = as_printed(layers);
        let scale = compare_scale(area);
        let samples = comparison_samples(visible);
        #[cfg(test)]
        REFERENCE_PAGE_DRAWS.with(|draws| draws.set(draws.get() + 1));
        let rendered = comparison_render(&mut new_renderer(), visible, area, scale, samples);
        // The two documents' images can share their keys and have different pixels. Keep a
        // separate renderer for the same candidate layers across all the boards weighed.
        #[cfg(test)]
        CANDIDATE_LAYER_RENDERERS.with(|count| count.set(count.get() + 1));
        let drawn = printed.as_deref().unwrap_or(layers);
        let in_inks = blends_in_either(visible.color_mode == ColorMode::Cmyk, drawn).then(|| (in_inks(drawn), new_renderer()));
        Self { page: rendered, layers, printed, layer_renderer: new_renderer(), in_inks, scale, samples }
    }

    /// The share of differing pixels, in the colors that draw `board` closer to the page. Choosing an
    /// artboard uses the total alone.
    pub(super) fn difference(&mut self, board: Rect) -> f64 {
        let layers = self.printed.as_deref().unwrap_or(self.layers);
        let rendered = comparison_render(&mut self.layer_renderer, layers, board, self.scale, self.samples);
        let on_screen = self.share(&rendered);
        let Some((layers, renderer)) = &mut self.in_inks else { return on_screen };
        let rendered = comparison_render(renderer, layers, board, self.scale, self.samples);
        on_screen.min(self.share(&rendered))
    }

    /// The share of the pixels where `rendered` differs from the page: 1 when the two can't be compared.
    fn share(&self, rendered: &vectorcraft_render::Rendered) -> f64 {
        let Some(pixels) = comparable_pixels(&self.page, rendered) else { return 1.0 };
        let area = self.page.width as usize * self.page.height as usize;
        let different = pixels.take(area).filter(|(a, b)| differ(a, b)).count();
        different as f64 / area as f64
    }
}

#[cfg(test)]
thread_local! {
    static REFERENCE_PAGE_DRAWS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static CANDIDATE_LAYER_RENDERERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn take_reference_page_draws() -> usize {
    REFERENCE_PAGE_DRAWS.with(|draws| draws.replace(0))
}

/// How two drawings of the same size differ, each drawn on nothing and seen on white, away from
/// the type in `areas` (pixels), pixels in `skip` counting as alike. Pixels are compared by lightness, and by whether they are inked
/// at all ([`differ`]): the page of an RGB document is written in the colours' CMYK equivalents,
/// and what the comparison looks for is art that is missing or out of place.
pub(super) fn compared(x: &vectorcraft_render::Rendered, y: &vectorcraft_render::Rendered, areas: &[Rect], skip: &[Rect]) -> Difference {
    compared_with_solid(x, y, areas, skip).0
}

/// [`compared`], and which of the pixels (row by row) are counted in its `solid` share: none when
/// the drawings can't be compared.
fn compared_with_solid(x: &vectorcraft_render::Rendered, y: &vectorcraft_render::Rendered, areas: &[Rect], skip: &[Rect]) -> (Difference, Vec<bool>) {
    let Some((differs, typed, solid)) = differing_pixels(x, y, areas, skip) else {
        return (Difference { any: 1.0, art: 1.0, solid: 1.0, typed: 0.0 }, vec![]);
    };
    let area = (f64::from(x.width) * f64::from(x.height)).max(1.0);
    let any = differs.iter().filter(|d| **d).count() as f64 / area;
    let art = differs.iter().zip(&typed).filter(|(d, t)| **d && !**t).count() as f64 / area;
    let shares = Difference { any, art, solid: solid.iter().filter(|s| **s).count() as f64 / area, typed: any - art };
    (shares, solid)
}

/// Which pixels (row by row) of two drawings of the same size differ ([`differ`], those in `skip`
/// counting as alike), which of those lie in the type's `areas`, and which differ with all their
/// neighbors away from type: [`compared`]'s pixels. `None` when the drawings can't be compared.
fn differing_pixels(
    x: &vectorcraft_render::Rendered,
    y: &vectorcraft_render::Rendered,
    areas: &[Rect],
    skip: &[Rect],
) -> Option<(Vec<bool>, Vec<bool>, Vec<bool>)> {
    let pixels = comparable_pixels(x, y)?;
    let (w, h) = (x.width as usize, x.height as usize);
    // Pixels in `skip` count as alike.
    let skipped = in_areas(skip, w, h);
    let differs: Vec<bool> = pixels.zip(&skipped).map(|((p, q), s)| !*s && differ(p, q)).collect();
    if !differs.contains(&true) {
        return Some((differs, vec![false; w * h], vec![false; w * h]));
    }
    let typed: Vec<bool> = in_areas(areas, w, h).into_iter().zip(&differs).map(|(t, d)| t && *d).collect();
    // Which pixels differ with their left and right neighbors.
    let mut across = vec![false; w * h];
    for (k, a) in across.iter_mut().enumerate() {
        let i = k % w;
        *a = i > 0 && i + 1 < w && differs.get(k - 1..=k + 1).is_some_and(|d| d.iter().all(|d| *d));
    }
    // A pixel on the region's edge has neighbours outside it, which don't count as differing.
    let mut solid = vec![false; w * h];
    for (k, s) in solid.iter_mut().enumerate().skip(w).take(w * h.saturating_sub(2)) {
        *s = !typed.get(k).copied().unwrap_or(true) && [k - w, k, k + w].iter().all(|n| across.get(*n).copied().unwrap_or(false));
    }
    Some((differs, typed, solid))
}

/// Corresponding pixels of two nonempty drawings of the same dimensions.
fn comparable_pixels<'a>(
    x: &'a vectorcraft_render::Rendered,
    y: &'a vectorcraft_render::Rendered,
) -> Option<impl Iterator<Item = (&'a [u8; 4], &'a [u8; 4])>> {
    if x.width == 0 || x.height == 0 || x.width != y.width || x.height != y.height {
        return None;
    }
    Some(x.pixels.as_chunks::<4>().0.iter().zip(y.pixels.as_chunks::<4>().0))
}

/// Where visible type draws on the layers and in their symbol instances, in pixels of `region`
/// drawn at `scale`, with a margin for strokes. A live envelope draws its type away from the text
/// object's box, so its drawing is weighed as art.
fn type_areas(doc: &Document, region: Rect, scale: f64, out: &mut Vec<Rect>) {
    TypeAreas::new(&doc.symbols, region, scale, true, out).collect(&doc.layers, Affine::IDENTITY, 0);
}

/// Where all text objects and placed files lie on the layers and in their symbol instances,
/// including hidden art. A placed file's preview draws the type it has.
fn all_type_areas(doc: &Document, region: Rect, scale: f64, out: &mut Vec<Rect>) {
    TypeAreas::new(&doc.symbols, region, scale, false, out).collect(&doc.layers, Affine::IDENTITY, 0);
}

/// The most nested symbol instances followed when collecting type areas, as in the import.
const MAX_SYMBOL_NESTING: usize = 16;

/// The most objects visited inside symbol instances when collecting type areas.
const MAX_SYMBOL_VISITS: usize = 100_000;

/// The walk of [`type_areas`] and [`all_type_areas`].
struct TypeAreas<'a> {
    symbols: HashMap<&'a str, &'a Arc<Node>>,
    /// The drawn bounds of objects in symbols' art, in the symbol's space.
    symbol_boxes: HashMap<NodeId, Option<Rect>>,
    region: Rect,
    scale: f64,
    visible_only: bool,
    /// The objects visited inside symbol instances.
    visits: usize,
    out: &'a mut Vec<Rect>,
}

impl<'a> TypeAreas<'a> {
    fn new(symbols: &'a [Symbol], region: Rect, scale: f64, visible_only: bool, out: &'a mut Vec<Rect>) -> Self {
        let symbols = symbols.iter().map(|s| (s.name.as_str(), &s.art)).collect();
        TypeAreas { symbols, symbol_boxes: HashMap::new(), region, scale, visible_only, visits: 0, out }
    }

    /// Collects areas from `nodes`, which `xf` takes to the document. `nesting` counts the
    /// instances already followed. Inside instances it visits at most [`MAX_SYMBOL_VISITS`] objects.
    fn collect(&mut self, nodes: &[Arc<Node>], xf: Affine, nesting: usize) {
        let (region, scale) = (self.region, self.scale);
        for n in nodes {
            // What is at 0% opacity draws nothing.
            if self.visible_only && !(n.visible && n.opacity > 0.0) {
                continue;
            }
            if nesting > 0 {
                if self.visits >= MAX_SYMBOL_VISITS {
                    return;
                }
                self.visits += 1;
            }
            let placed = !self.visible_only && matches!(&n.kind, NodeKind::Image(im) if im.link.is_some());
            let bounds = if placed || matches!(n.kind, NodeKind::Text(_)) {
                if nesting == 0 {
                    drawn_box(n)
                } else {
                    self.symbol_boxes.entry(n.id).or_insert_with(|| drawn_box(n)).map(|b| xf.transform_rect_bbox(b))
                }
            } else {
                None
            };
            if let Some(b) = bounds {
                let b = b.inflate(OUTLINE_REACH, OUTLINE_REACH);
                let px = Rect::new((b.x0 - region.x0) * scale, (b.y0 - region.y0) * scale, (b.x1 - region.x0) * scale, (b.y1 - region.y0) * scale);
                self.out.push(px);
            } else if let NodeKind::SymbolInstance { symbol, xf: own } = &n.kind {
                if nesting < MAX_SYMBOL_NESTING
                    && let Some(art) = self.symbols.get(symbol.as_str()).copied()
                {
                    self.collect(std::slice::from_ref(art), xf * *own, nesting + 1);
                }
            } else if (!self.visible_only || !matches!(n.kind, NodeKind::Envelope { .. }))
                && let Some(c) = n.children()
            {
                self.collect(c, xf, nesting);
            }
        }
    }
}

/// Which of `w` × `h` pixels are marked, counted so that the share of any rectangle's pixels that
/// are is read at once.
pub(super) struct Shares {
    /// How many of the marked pixels lie above and left of each pixel corner.
    sums: Vec<u32>,
    w: usize,
    h: usize,
}

impl Shares {
    /// The pixels `marks` marks (row by row).
    pub(super) fn of(marks: &[bool], w: usize, h: usize) -> Self {
        let stride = w + 1;
        let mut sums = vec![0u32; stride * (h + 1)];
        // Row by row: the marked pixels left of each corner in its row, added to the row above's.
        let mut above = vec![0u32; stride];
        for (j, out) in sums.chunks_exact_mut(stride).skip(1).enumerate() {
            let row = marks.get(j * w..).unwrap_or(&[]).iter().copied().chain(std::iter::repeat(false)).take(w);
            let mut run = 0u32;
            for ((marked, s), up) in row.zip(out.iter_mut().skip(1)).zip(above.iter().skip(1)) {
                run += u32::from(marked);
                *s = up + run;
            }
            above.copy_from_slice(out);
        }
        Self { sums, w, h }
    }

    /// The share (0 to 1) of `r`'s pixels that are marked: 0 for one with none of the pixels.
    pub(super) fn share(&self, r: &Rect) -> f64 {
        let (w, h, stride) = (self.w, self.h, self.w + 1);
        let (x0, y0, x1, y1) = pixel_box(r, w, h);
        if !r.is_finite() || x1 <= x0 || y1 <= y0 {
            return 0.0;
        }
        let at = |x: usize, y: usize| self.sums.get(y * stride + x).copied().unwrap_or(0);
        let inside = (at(x1, y1) + at(x0, y0)).saturating_sub(at(x0, y1) + at(x1, y0));
        f64::from(inside) / ((x1 - x0) as f64 * (y1 - y0) as f64)
    }
}

/// The pixels `r` touches of `w` × `h` (first and last column and row, the last ones excluded).
fn pixel_box(r: &Rect, w: usize, h: usize) -> (usize, usize, usize, usize) {
    let clamp = |v: f64, max: usize| if v.is_finite() { v.clamp(0.0, max as f64) as usize } else { 0 };
    (clamp(r.x0.floor(), w), clamp(r.y0.floor(), h), clamp(r.x1.ceil(), w), clamp(r.y1.ceil(), h))
}

/// [`Shares::share`] of each of `rects` for the `w` × `h` pixels `marks` marks: counted one by one
/// when the rectangles hold fewer pixels in all than there are, else with [`Shares`].
fn shares(marks: &[bool], w: usize, h: usize, rects: &[Rect]) -> Vec<f64> {
    let few = rects
        .iter()
        .map(|r| pixel_box(r, w, h))
        .try_fold(0usize, |n, (x0, y0, x1, y1)| n.checked_add(x1.saturating_sub(x0).checked_mul(y1.saturating_sub(y0))?));
    if !few.is_some_and(|n| n <= w * h) {
        let counted = Shares::of(marks, w, h);
        return rects.iter().map(|r| counted.share(r)).collect();
    }
    let share = |r: &Rect| {
        let (x0, y0, x1, y1) = pixel_box(r, w, h);
        if !r.is_finite() || x1 <= x0 || y1 <= y0 {
            return 0.0;
        }
        let inside: usize = (y0..y1).map(|y| marks.get(y * w + x0..y * w + x1).map_or(0, |row| row.iter().filter(|m| **m).count())).sum();
        inside as f64 / ((x1 - x0) as f64 * (y1 - y0) as f64)
    };
    rects.iter().map(share).collect()
}

/// Which of `w` × `h` pixels (row by row) lie in one of `areas`.
fn in_areas(areas: &[Rect], w: usize, h: usize) -> Vec<bool> {
    if areas.is_empty() {
        return vec![false; w * h];
    }
    let pixels: Vec<(usize, usize, usize, usize)> = areas.iter().map(|r| pixel_box(r, w, h)).collect();
    // Areas that cover fewer pixels in all than there are are marked one by one.
    let covered =
        pixels.iter().try_fold(0usize, |n, &(x0, y0, x1, y1)| if x1 < x0 || y1 < y0 { None } else { n.checked_add((x1 - x0).checked_mul(y1 - y0)?) });
    if covered.is_some_and(|n| n <= w * h) {
        let mut inside = vec![false; w * h];
        for (x0, y0, x1, y1) in pixels {
            for y in y0..y1 {
                if let Some(row) = inside.get_mut(y * w + x0..y * w + x1) {
                    row.fill(true);
                }
            }
        }
        return inside;
    }
    // Each area adds one inside it: corners marked, then summed along the rows and down the columns.
    let stride = w + 1;
    let mut count = vec![0i64; stride * (h + 1)];
    for (x0, y0, x1, y1) in pixels {
        for (x, y, d) in [(x0, y0, 1), (x1, y0, -1), (x0, y1, -1), (x1, y1, 1)] {
            if let Some(c) = count.get_mut(y * stride + x) {
                *c += d;
            }
        }
    }
    let mut inside = vec![false; w * h];
    if w == 0 {
        return inside;
    }
    let mut column = vec![0i64; stride];
    for (row, out) in count.chunks_exact(stride).zip(inside.chunks_exact_mut(w)) {
        let mut run = 0;
        for ((c, sum), o) in row.iter().zip(column.iter_mut()).zip(out) {
            run += *c;
            *sum += run;
            *o = *sum > 0;
        }
    }
    inside
}

/// The least share of a text object's area (with the margin round it) where the page draws anything
/// or has type, for its type laid out again to count as type.
const MARKED: f64 = 0.05;

/// More of the page than this differing between the layers' art and the page's own, and the
/// layers aren't used.
pub(in crate::import) const MAX_DIFFERENCE: f64 = 0.05;

/// More than this and the import says so.
const NOTABLE_DIFFERENCE: f64 = 0.002;

/// More of the page than this where one draws an object that the other doesn't (see
/// [`Difference`]), and the layers aren't used: about a centimetre square on a letter page.
pub(in crate::import) const MAX_SOLID_DIFFERENCE: f64 = 0.001;

/// How far (points) the art the layers print may reach past a page that holds it all.
pub(super) const PAST_THE_PAGE: f64 = 1.0;

/// How the layers' art differs from the frame's pages, on the page that differs most, in the colors
/// [`PageView`] weighs it in: where the page holds all the art that prints, also round it.
fn difference_from_page(frame: &Frame<'_>, view: &mut PageView, layered: &Document, type_reflow: bool) -> Difference {
    let diff = view.difference_on_every_page(layered, frame.rect, type_reflow);
    if !frame.whole {
        return diff;
    }
    let page_layers = view.page_layers(layered);
    let page_layers = page_layers.as_deref().unwrap_or(layered);
    let past = |art: &Rect| !frame.rect.inflate(PAST_THE_PAGE, PAST_THE_PAGE).contains_rect(*art);
    let Some(art) = vectorcraft_render::encode::art_bounds(page_layers).filter(past) else { return diff };
    // The page and the art the layers print beyond it, each in its own document's place.
    let all = frame.rect.union(art);
    let (dx, dy) = (frame.page_rect.x0 - frame.rect.x0, frame.page_rect.y0 - frame.rect.y0);
    let page = Rect::new(all.x0 + dx, all.y0 + dy, all.x1 + dx, all.y1 + dy);
    diff.max(difference(frame.page, page, page_layers, all, &view.left_out, &view.outlined))
}

/// Do the layers' art and the page's own look alike (where the page holds all the art that prints,
/// also round it), on every page the frame has ([`Frame::more`])? An error says they don't; `Ok` has
/// the notes to give when they differ a little: with the share of the pixels that differ away from
/// type when that is notable, otherwise with the share of those that differ in the type's areas, on
/// the page that differs most. With `type_reflow` (all the type laid out again from the file's text,
/// which may show in another font), type that differs doesn't make them differ: only art away from
/// type does, and the type's share is a note of its own. Layers whose transparency can be blended in
/// screen colors or in inks are weighed in the ones that draw closer to the page, and in the others
/// when they are refused in those. RGB layers accepted in inks open in screen colors, and a last note
/// gives the share of the pixels that look different for it when that is notable.
pub(super) fn compare(frame: &Frame<'_>, view: &mut PageView, layered: &Document, type_reflow: bool) -> Result<Vec<String>, String> {
    let mut diff = difference_from_page(frame, view, layered, type_reflow);
    if diff.refused(type_reflow) && view.swap_colors(layered) {
        let other = difference_from_page(frame, view, layered, type_reflow);
        if other.refused(type_reflow) {
            view.swap_colors(layered);
        } else {
            diff = other;
        }
    }
    if diff.refused(type_reflow) {
        return Err(format!("the art on them differs from the page's in {:.1}% of it", diff.weighed(type_reflow) * 100.0));
    }
    let screen = view.screen_difference(layered);
    let screen = (screen > NOTABLE_DIFFERENCE).then(|| {
        format!(
            "the file's own page is in CMYK, and the document opens in RGB: its transparency and colors draw in screen colors, which look different from the page's inks in about {:.1}% of it",
            screen * 100.0
        )
    });
    if diff.any <= NOTABLE_DIFFERENCE {
        return Ok(screen.into_iter().collect());
    }
    let art = format!(
        "the art on the layers differs from the file's own page in about {:.1}% of it (brush strokes, live effects and the like that the layers' data doesn't describe)",
        diff.art * 100.0
    );
    let typed = format!(
        "the type on the layers differs from the file's own page in about {:.1}% of it (type laid out again from the file's text, or drawn in another font)",
        diff.typed * 100.0
    );
    let art_notable = diff.art > NOTABLE_DIFFERENCE;
    let mut notes = match (art_notable, type_reflow && diff.typed > NOTABLE_DIFFERENCE) {
        (true, true) => vec![art, typed],
        (true, false) => vec![art],
        (false, _) => vec![typed],
    };
    notes.extend(screen);
    Ok(notes)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Template layers are hidden on the layers, in groups and in the symbols' art, and the art around
    /// them stays shared. Other layers that don't print, dimmed ones included, are hidden on the
    /// layers only.
    #[test]
    fn template_layers_are_hidden_in_groups_and_symbols() {
        #[derive(PartialEq)]
        enum Is {
            Printed,
            Template,
            /// An ordinary layer, dimmed and with its Print option off.
            Unprinted,
        }
        let layer = |doc: &mut Document, name: &str, is: Is, children: Vec<Arc<Node>>| {
            let mut n = Node::layer(doc.alloc_id(), name, vectorcraft_doc::LayerColor::Preset(0));
            if let NodeKind::Layer { template, printable, dim_images, children: held, .. } = &mut n.kind {
                (*template, *printable, *held) = (is == Is::Template, is == Is::Printed, children);
                *dim_images = (is != Is::Printed).then_some(50);
            }
            Arc::new(n)
        };
        let (mut doc, _, ids) = squares(1, 0.0, None);
        let art = Arc::new(doc.node(ids[0]).unwrap().clone());
        assert!(as_printed(&doc).is_none(), "every layer prints");
        let dressed = |doc: &mut Document| {
            let notes = layer(doc, "Notes", Is::Template, vec![art.clone()]);
            Arc::new(Node::group(doc.alloc_id(), vec![art.clone(), notes]))
        };
        let group = dressed(&mut doc);
        let holder = layer(&mut doc, "Holder", Is::Printed, vec![group]);
        doc.layers.push(holder);
        let in_group = dressed(&mut doc);
        let root = layer(&mut doc, "Root", Is::Template, vec![art.clone()]);
        for (name, art) in [("Group", in_group), ("Root", root), ("Printed", art.clone())] {
            doc.symbols.push(Symbol { name: name.into(), art, dynamic: false });
        }

        let printed = as_printed(&doc).unwrap();
        let hides_notes = |group: &Node| {
            let [shown, notes] = group.children().unwrap().as_slice() else { panic!("the square and the layer") };
            Arc::ptr_eq(shown, &art) && !notes.visible
        };
        assert!(Arc::ptr_eq(&printed.layers[0], &doc.layers[0]));
        assert!(hides_notes(&printed.layers[1].children().unwrap()[0]), "in a group");
        assert!(hides_notes(&printed.symbols[0].art), "in a symbol's art");
        assert!(printed.symbols[1].art.children().unwrap().is_empty(), "a symbol's art that is such a layer draws nothing");
        assert!(Arc::ptr_eq(&printed.symbols[2].art, &doc.symbols[2].art));
        let exported = without_undrawn(&doc, true).unwrap();
        assert!(hides_notes(&exported.layers[1].children().unwrap()[0]), "in a group, on a page with the layers that don't print");
        assert!(hides_notes(&exported.symbols[0].art), "in a symbol's art, on a page with the layers that don't print");
        let mut hidden = printed.clone();
        hidden.symbols.clear();
        assert!(as_printed(&hidden).is_none(), "hidden already");

        let plain = layer(&mut doc, "No print", Is::Unprinted, vec![art.clone()]);
        let group = Arc::new(Node::group(doc.alloc_id(), vec![plain.clone()]));
        doc.symbols = vec![Symbol { name: "Plain".into(), art: plain.clone(), dynamic: false }];
        doc.layers = vec![layer(&mut doc, "Holder", Is::Printed, vec![group])];
        assert!(as_printed(&doc).is_none(), "in a group and as a symbol's art");
        doc.layers = vec![layer(&mut doc, "Holder", Is::Printed, vec![plain])];
        assert!(!as_printed(&doc).unwrap().layers[0].children().unwrap()[0].visible, "a sublayer");
        assert!(without_undrawn(&doc, true).is_none(), "a sublayer, on a page with the layers that don't print");
    }

    #[test]
    fn candidate_artboards_share_one_layer_renderer() {
        let (visible, page, _) = squares(1, 0.0, None);
        let (layers, boards, _) = squares(4, 20.3, None);
        CANDIDATE_LAYER_RENDERERS.with(|count| count.set(0));
        let mut comparison = PageComparison::new(&visible, (0, page[0]), &[], &layers);
        for board in boards {
            assert!(comparison.difference(board) < 0.01);
        }
        assert_eq!(CANDIDATE_LAYER_RENDERERS.with(|count| count.replace(0)), 1, "the same layer document keeps one renderer");
    }

    #[test]
    fn candidate_artboards_reuse_the_layers_render_work() {
        let (visible, page, _) = squares(1, 0.0, None);
        let (mut layers, boards, ids) = squares(2, 20.3, None);
        layers.node_mut(ids[0]).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "threeD.extrude".into(),
            params: serde_json::json!({"depth": 20.0, "position": "isometricTop"}),
            visible: true,
        });
        let mut comparison = PageComparison::new(&visible, (0, page[0]), &[], &layers);
        let first = comparison.difference(boards[0]);
        assert!(comparison.layer_renderer.stats.drawn > 0, "the retained renderer drew the candidate");
        assert!(comparison.layer_renderer.stats.three_d_built > 0, "the first comparison built the solid");
        comparison.difference(boards[1]);
        assert_eq!(comparison.difference(boards[0]), first);
        assert!(comparison.layer_renderer.stats.drawn > 0, "the retained renderer drew the candidate again");
        assert_eq!(comparison.layer_renderer.stats.three_d_built, 0, "the solid's geometry was kept between candidates");
    }

    #[test]
    fn candidate_differences_match_fresh_renderers() {
        let (visible, page, _) = squares(1, 0.0, None);
        let (layers, boards, _) = squares(3, 20.3, Some(1));
        let mut comparison = PageComparison::new(&visible, (0, page[0]), &[], &layers);
        for board in [boards[0], boards[1], boards[2], boards[0]] {
            let printed = as_printed(&layers);
            let fresh = difference(&visible, page[0], printed.as_deref().unwrap_or(&layers), board, &[], &[]).any;
            let reused = comparison.difference(board);
            assert_eq!(reused, fresh, "candidate at {board:?} ranks as with a fresh renderer");
        }
        assert!(comparison.difference(boards[0]) < comparison.difference(boards[1]));
    }

    /// One page that differs only in its type and another that differs only in its art keep both
    /// shares when they are taken together.
    #[test]
    fn the_type_share_of_one_page_stays_beside_the_art_share_of_another() {
        let typed = Difference { any: 0.03, art: 0.0, solid: 0.0, typed: 0.03 };
        let art = Difference { any: 0.04, art: 0.04, solid: 0.0, typed: 0.0 };
        let both = typed.max(art);
        assert_eq!((both.any, both.art, both.typed), (0.04, 0.04, 0.03));
    }

    #[test]
    fn flowed_path_regions_follow_the_unchanged_thread_only() {
        use vectorcraft_doc::{CharStyle, TextKind, TextObject};
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let first = doc.alloc_id();
        let path = doc.alloc_id();
        let first_text = TextObject::point(craft_geom::Point::ZERO, "ONE\nTOP", CharStyle::default());
        let mut path_text = TextObject::point(craft_geom::Point::ZERO, "", CharStyle::default());
        let points = [craft_geom::Point::new(10.0, 50.0), craft_geom::Point::new(90.0, 50.0)];
        path_text.kind =
            TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0.0, end: None };
        doc.insert(Some(layer), 0, Node::new(first, NodeKind::Text(Box::new(first_text)))).unwrap();
        doc.insert(Some(layer), 1, Node::new(path, NodeKind::Text(Box::new(path_text)))).unwrap();
        doc.text_threads = vec![vec![first, path]];
        let glyphs = Rect::new(10.0, 30.0, 35.0, 40.0);
        let paths = FlowedPaths::new(&doc, &[(0, 0, first), (0, 1, path)], vec![((0, 1), FlowedRegion { text: "TOP".into(), glyphs })]);
        assert_eq!(paths.regions(&doc, true), [glyphs]);
        assert!(paths.regions(&doc, false).is_empty());
        let mut unmarked = doc.clone();
        unmarked.node_mut(first).unwrap().name = Some("renamed".into());
        assert_eq!(paths.regions(&unmarked, true), [glyphs]);
        let mut changed = doc.clone();
        let NodeKind::Text(t) = &mut changed.node_mut(first).unwrap().kind else { panic!("text") };
        t.runs[0].text.push_str(" EXTRA");
        assert!(paths.regions(&changed, true).is_empty());
        let mut reordered = doc.clone();
        reordered.text_threads[0].reverse();
        assert!(paths.regions(&reordered, true).is_empty());
        let mut hidden = doc.clone();
        hidden.node_mut(path).unwrap().visible = false;
        assert!(paths.regions(&hidden, true).is_empty());
    }

    #[test]
    fn resolving_wrap_remeasures_only_the_recognized_path_share() {
        use vectorcraft_doc::{CharStyle, TextKind, TextObject, TextWrap, WrapShape};
        let mut doc = Document::new(250.0, 250.0);
        let layer = doc.layers[0].id;
        let (first, path) = (doc.alloc_id(), doc.alloc_id());
        let style = CharStyle { font_family: "Source Sans 3".into(), font_style: "Regular".into(), size: 30.0, ..CharStyle::default() };
        let mut area = TextObject::point(craft_geom::Point::ZERO, "ONE\nTOP", style.clone());
        area.kind = TextKind::Area { frame: craft_geom::shapes::rectangle(Rect::new(0.0, 0.0, 200.0, 40.0)) };
        let mut on_path = TextObject::point(craft_geom::Point::ZERO, "", style);
        let points = [craft_geom::Point::new(5.0, 200.0), craft_geom::Point::new(195.0, 200.0)];
        on_path.kind = TextKind::OnPath { path: craft_geom::PathData::single(craft_geom::SubPath::polyline(&points, false)), start: 0., end: None };
        let node = Node::new(path, NodeKind::Text(Box::new(on_path.clone())));
        let mut budget = MAX_PAIRS;
        let measured = measure_thread(&[&area, &on_path], &[None, Some(&node)], &mut budget).unwrap();
        let region = FlowedRegion { text: measured[1].0.clone(), glyphs: measured[1].1.unwrap() };
        assert_eq!(region.text, "TOP");
        doc.insert(Some(layer), 0, Node::new(first, NodeKind::Text(Box::new(area)))).unwrap();
        doc.insert(Some(layer), 1, node).unwrap();
        doc.text_threads = vec![vec![first, path]];
        let mut paths = FlowedPaths::new(&doc, &[(0, 0, first), (0, 1, path)], vec![((0, 1), region.clone())]);
        let wrap = |doc: &mut Document, bounds| {
            let NodeKind::Text(text) = &mut doc.node_mut(first).unwrap().kind else { panic!("text") };
            text.wrap = vec![WrapShape { path: craft_geom::shapes::rectangle(bounds), member_ends: vec![], wrap: TextWrap::default() }];
        };
        wrap(&mut doc, Rect::new(180.0, 0.0, 200.0, 40.0));
        assert!(paths.regions(&doc, true).is_empty(), "the previous snapshot no longer describes the area frame");
        paths.refresh_wrapped(&doc);
        assert_eq!(paths.regions(&doc, true), [region.glyphs]);
        wrap(&mut doc, Rect::new(-10.0, -10.0, 210.0, 50.0));
        paths.refresh_wrapped(&doc);
        assert!(paths.regions(&doc, true).is_empty(), "a different visible share cannot reuse the previous match");
    }

    /// Shares and areas counted pixel by pixel match those read from sums.
    #[test]
    fn pixels_counted_one_by_one_match_the_sums() {
        let (w, h) = (37, 23);
        let marks: Vec<bool> = (0..w * h).map(|k| (k * 7 + k / 5) % 3 == 0).collect();
        let rects =
            [Rect::new(-2.0, 3.5, 10.2, 9.0), Rect::new(5.0, 5.0, 12.0, 12.0), Rect::new(3.0, 3.0, 3.0, 8.0), Rect::new(10.5, 2.2, 20.7, 22.9)];
        // 66 + 49 + 0 + 231 pixels, fewer than the 851 there are: counted one by one.
        let held: usize = rects.iter().map(|r| pixel_box(r, w, h)).map(|(x0, y0, x1, y1)| x1.saturating_sub(x0) * y1.saturating_sub(y0)).sum();
        assert_eq!(held, 346);
        let summed = Shares::of(&marks, w, h);
        let one_by_one = shares(&marks, w, h, &rects);
        assert_eq!(one_by_one, rects.iter().map(|r| summed.share(r)).collect::<Vec<_>>());
        // So many rectangles that they hold more pixels than there are: read from sums.
        let many: Vec<Rect> = rects.iter().cycle().take(40).copied().collect();
        assert_eq!(shares(&marks, w, h, &many)[..4], one_by_one[..]);
        assert_eq!(in_areas(&many, w, h), in_areas(&rects, w, h));
        assert!(in_areas(&rects, w, h).contains(&true));
    }

    /// A document with a 40-point gray square in each of `n` 100-point areas side by side, `gap`
    /// apart (the one in area `nudged` 20 points to the right), the areas, and the squares' ids.
    fn squares(n: usize, gap: f64, nudged: Option<usize>) -> (Document, Vec<Rect>, Vec<vectorcraft_doc::NodeId>) {
        let mut doc = Document::new(100.0, 100.0);
        let layer = doc.layers[0].id;
        let (mut areas, mut ids) = (vec![], vec![]);
        for i in 0..n {
            let x = i as f64 * (100.0 + gap);
            areas.push(Rect::new(x, 0.0, x + 100.0, 100.0));
            let x = if nudged == Some(i) { x + 20.0 } else { x };
            ids.push(square(&mut doc, layer, Rect::new(x + 30.0, 30.0, x + 70.0, 70.0)));
        }
        (doc, areas, ids)
    }

    /// A gray square on `rect` added to `layer` of `doc`: its id.
    fn square(doc: &mut Document, layer: vectorcraft_doc::NodeId, rect: Rect) -> vectorcraft_doc::NodeId {
        filled(doc, layer, rect, 0.5)
    }

    /// A rectangle on `rect` filled with `k` black added to `layer` of `doc`: its id.
    fn filled(doc: &mut Document, layer: vectorcraft_doc::NodeId, rect: Rect, k: f32) -> vectorcraft_doc::NodeId {
        let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, k));
        let appearance = vectorcraft_doc::Appearance {
            items: vec![vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint))],
            ..Default::default()
        };
        let node = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(rect), appearance);
        let id = node.id;
        doc.insert(Some(layer), 0, node).unwrap();
        id
    }

    /// An area left out of the comparisons is left out past a page that holds all the art too, and
    /// art that the page doesn't draw elsewhere past it still counts.
    #[test]
    fn an_area_left_out_of_the_comparisons_is_left_out_past_the_page() {
        let (page, areas, _) = squares(1, 0.0, None);
        let past = Rect::new(120.0, 20.0, 180.0, 80.0);
        for other in [None, Some(Rect::new(20.0, 120.0, 80.0, 180.0))] {
            let mut layers = page.clone();
            let layer = layers.layers[0].id;
            for r in std::iter::once(past).chain(other) {
                square(&mut layers, layer, r);
            }
            let frame = Frame { whole: true, ..frame_of(&page, &areas) };
            let mut view = PageView::new(&frame);
            assert!(compare(&frame, &mut view, &layers, false).is_err());
            view.restyled(&[past], frame.rect);
            assert_eq!(compare(&frame, &mut view, &layers, false).is_ok(), other.is_none(), "{other:?}");
        }
    }

    /// A frame of `page`'s `areas`, each its own artboard.
    fn frame_of<'a>(page: &'a Document, areas: &[Rect]) -> Frame<'a> {
        let first = areas[0];
        let more = areas[1..].iter().map(|r| (*r, *r)).collect();
        Frame {
            page,
            page_rect: first,
            rect: first,
            whole: false,
            pages: vec![],
            art_pages: None,
            more,
            non_printing: false,
            says_hidden: true,
            lines: HashMap::new(),
        }
    }

    /// A page is compared without what the other pages draw over it, also what they have on a sublayer. Its own
    /// art stays, and so does an object whose page isn't known.
    #[test]
    fn a_page_is_compared_without_what_the_others_draw_over_it() {
        let areas = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(120.0, 0.0, 220.0, 100.0)];
        let mut page = Document::new(100.0, 100.0);
        let layer = page.layers[0].id;
        let sublayer = Node::layer(page.alloc_id(), "Sublayer", vectorcraft_doc::LayerColor::Preset(0));
        let sublayer = page.insert(Some(layer), 0, sublayer).unwrap();
        let first = square(&mut page, sublayer, Rect::new(80.0, 10.0, 160.0, 20.0));
        let second = square(&mut page, layer, Rect::new(60.0, 40.0, 140.0, 50.0));
        let unknown = square(&mut page, layer, Rect::new(10.0, 70.0, 210.0, 80.0));
        let art_pages = ArtPages::new(vec![first, second], unknown);
        let found = overhangs(&page, &areas, Some(&art_pages));
        for (i, hidden) in [second, first].into_iter().enumerate() {
            let alone = page_alone(&page, &found, i, areas[i]).unwrap();
            let shown = [first, second, unknown].map(|id| alone.node(id).unwrap().visible);
            assert_eq!(shown, [first, second, unknown].map(|id| id != hidden), "page {i}");
        }
        let clear = Rect::new(0.0, 0.0, 50.0, 100.0);
        assert!(page_alone(&page, &found, 0, clear).is_none(), "the second page draws nothing there");
    }

    #[test]
    fn whole_page_comparison_counts_outline_areas_as_type() {
        let page = Document::new(100.0, 100.0);
        let mut layers = page.clone();
        let layer = layers.layers[0].id;
        let outline = Rect::new(-20.0, 30.0, -10.0, 40.0);
        square(&mut layers, layer, outline);
        let mut frame = Frame::alone(&page, page.artboards[0].rect);
        frame.whole = true;
        let mut view = PageView::new(&frame).with_reflow(true);
        let before = difference_from_page(&frame, &mut view, &layers, true);
        assert!(before.art > 0.0);

        view.outlined(&[outline.inflate(1.0, 1.0)], frame.rect);
        let after = difference_from_page(&frame, &mut view, &layers, true);
        assert_eq!(after.any, before.any);
        assert!(after.art < before.art && after.typed > before.typed);
    }

    /// Type on a template layer, or at 0% opacity by the layer around it, isn't on the page: a
    /// difference in its box is one of the art's.
    #[test]
    fn type_the_page_never_draws_hides_no_difference() {
        let page = Document::new(100.0, 100.0);
        let mut layers = Document::new(100.0, 100.0);
        let first = layers.layers[0].id;
        let square = Rect::new(30.0, 35.0, 40.0, 45.0);
        filled(&mut layers, first, square, 0.5);
        let typed = Node::layer(layers.alloc_id(), "Typed", vectorcraft_doc::LayerColor::Preset(0));
        let typed = layers.insert(None, usize::MAX, typed).unwrap();
        let style = vectorcraft_doc::CharStyle { size: 60.0, ..Default::default() };
        let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 60.0), "MM", style);
        let text = Node::new(layers.alloc_id(), NodeKind::Text(Box::new(text)));
        let text = layers.insert(Some(typed), 0, text).unwrap();
        assert!(layers.node(text).unwrap().visual_bounds().unwrap().contains_rect(square), "the type's box holds the square");
        let mut as_template = layers.clone();
        let NodeKind::Layer { template, .. } = &mut as_template.node_mut(typed).unwrap().kind else { panic!("the fixture must be a layer") };
        *template = true;
        let mut clear = layers;
        clear.node_mut(typed).unwrap().opacity = 0.0;

        let area = Rect::new(0.0, 0.0, 100.0, 100.0);
        for (layers, what) in [(&as_template, "template"), (&clear, "clear")] {
            for non_printing in [false, true] {
                let frame = Frame { non_printing, ..frame_of(&page, &[area]) };
                let mut view = PageView::new(&frame);
                let diff = view.difference_on_every_page(layers, area, false);
                assert!(diff.solid > MAX_SOLID_DIFFERENCE, "{what} layer: the square isn't on the page: {}", diff.solid);
            }
        }
    }

    /// The layers are drawn once for all the pages of a sheet, a fraction of a pixel apart as they
    /// are, and the drawings are kept until the document changes.
    #[test]
    fn the_layers_are_drawn_once_for_the_pages_and_kept() {
        let (doc, areas, _) = squares(4, 20.3, None);
        let frame = frame_of(&doc, &areas);
        let mut view = PageView::new(&frame);
        assert_eq!(view.sheets.len(), 1);
        let each = view.differences(&doc, areas[0], false);
        assert_eq!(each.len(), 4);
        assert!(each.iter().all(|d| d.any == 0.0), "{:?}", each.iter().map(|d| d.any).collect::<Vec<_>>());
        assert_eq!(view.draws, 1, "one drawing for the four pages");
        assert!(compare(&frame, &mut view, &doc, false).is_ok());
        assert_eq!(view.difference_on_every_page(&doc, areas[0], true).any, 0.0);
        assert_eq!(view.draws, 1, "the same document isn't drawn again");
        let (nudged, _, _) = squares(4, 20.3, Some(3));
        let each = view.differences(&nudged, areas[0], false);
        assert_eq!(view.draws, 2);
        assert!(each[3].solid > MAX_SOLID_DIFFERENCE && each[..3].iter().all(|d| d.any == 0.0));
    }

    /// Taking an object out of the layers has only the pages it lies on drawn again; the other
    /// pages' drawings are kept for the document without it.
    #[test]
    fn a_removal_draws_again_only_the_pages_it_lies_on() {
        let (page, areas, _) = squares(4, 20.3, None);
        let (mut layers, _, _) = squares(4, 20.3, None);
        let layer = layers.layers[0].id;
        let extra = square(&mut layers, layer, Rect::new(2.0 * 120.3 + 5.0, 5.0, 2.0 * 120.3 + 25.0, 25.0));
        let frame = frame_of(&page, &areas);
        let mut view = PageView::new(&frame);
        let before = view.differences(&layers, areas[0], false);
        assert!(before[2].any > 0.0);
        let mut without = layers.clone();
        without.node_mut(extra).unwrap().visible = false;
        let shares = view.weigh_without(&layers, &without, &[2]);
        assert_eq!(view.draws, 2, "only the third page is drawn without it");
        assert!(shares.len() == 1 && shares[0].2 < shares[0].1, "{shares:?}");
        view.adopt(&without);
        let after = view.differences(&without, areas[0], false);
        assert_eq!(view.draws, 2, "the other pages' drawings are kept");
        let again = PageView::new(&frame).differences(&without, areas[0], false);
        for (a, b) in after.iter().zip(&again) {
            assert!((a.any - b.any).abs() < 1e-3 && (a.solid - b.solid).abs() < 1e-3);
        }
        assert_eq!(after[2].any, 0.0);
    }

    /// Pages far apart are drawn on sheets of their own, and a long row of them on sheets no longer
    /// than the limit.
    #[test]
    fn sheets_stay_within_their_limits() {
        let (doc, areas, _) = squares(3, 5000.0, None);
        assert_eq!(PageView::new(&frame_of(&doc, &areas)).sheets.len(), 3);
        let (doc, areas, _) = squares(40, 0.0, None);
        let frame = frame_of(&doc, &areas);
        let mut view = PageView::new(&frame);
        assert!(view.sheets.len() > 1);
        assert!(view.sheets.iter().all(|s| s.rect.width() * s.scale <= MAX_SHEET_SIDE));
        assert!(view.differences(&doc, areas[0], false).iter().all(|d| d.any == 0.0));
        assert_eq!(view.draws, view.sheets.len());
        let before = view.draws;
        assert_eq!(view.draw(&doc, &[0, 1]).len(), 2);
        assert_eq!(view.draws, before + 2, "two pages of a long sheet are drawn on their own");
    }

    /// A page moved by a fraction of a pixel onto its sheet doesn't count the column its move took
    /// off its artboard, where the layers have art past the artboard before it and the page has none.
    #[test]
    fn the_column_a_page_moved_onto_doesnt_count() {
        // The second area starts 400.4 pixels from the first at 4 pixels a point: it moves 0.4 pixels
        // to the left, and its first column starts at 100 points.
        let areas = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.1, 0.0, 200.1, 100.0)];
        let mut page = Document::new(100.0, 100.0);
        let layer = page.layers[0].id;
        filled(&mut page, layer, areas[0], 1.0);
        let mut layers = page.clone();
        let layer = layers.layers[0].id;
        // Black reaching past the first artboard, into the space between the two.
        filled(&mut layers, layer, Rect::new(99.0, 0.0, 100.1, 100.0), 1.0);
        let frame = frame_of(&page, &areas);
        let mut view = PageView::new(&frame);
        assert_eq!(view.sheets.len(), 1);
        let each = view.differences(&layers, areas[0], false);
        assert!(each.iter().all(|d| d.any == 0.0), "{:?}", each.iter().map(|d| d.any).collect::<Vec<_>>());
        assert_eq!(compare(&frame, &mut view, &layers, false), Ok(vec![]));
        assert_eq!(view.colour_difference(1, &layers), 0.0);
    }

    /// The drawings of two documents weighed in turn are both kept.
    #[test]
    fn the_drawings_of_two_documents_are_kept() {
        let (doc, areas, _) = squares(4, 20.3, None);
        let (other, _, _) = squares(4, 20.3, Some(1));
        let frame = frame_of(&doc, &areas);
        let mut view = PageView::new(&frame);
        for _ in 0..3 {
            view.differences(&doc, areas[0], false);
            view.differences(&other, areas[0], false);
        }
        assert_eq!(view.draws, 2, "each document is drawn once");
    }

    /// A rectangle on `rect` filled with `color`, blended by `blend`, added to `layer` of `doc` on top.
    fn blended(doc: &mut Document, layer: NodeId, rect: Rect, color: vectorcraft_color::Color, blend: vectorcraft_color::BlendMode) {
        let paint = vectorcraft_color::Paint::solid(color);
        let appearance = vectorcraft_doc::Appearance::basic(paint, vectorcraft_color::Paint::None, 0.0);
        let mut node = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(rect), appearance);
        node.blend = blend;
        doc.insert(Some(layer), usize::MAX, node).unwrap();
    }

    const GREEN: vectorcraft_color::Color = vectorcraft_color::Color::Cmyk { c: 1.0, m: 0.0, y: 1.0, k: 0.0 };

    /// A page of 100 points in CMYK: a gray of black ink with `color` blended over its middle.
    fn gray_page(color: vectorcraft_color::Color, blend: vectorcraft_color::BlendMode) -> (Document, Rect) {
        let area = Rect::new(0.0, 0.0, 100.0, 100.0);
        let mut page = Document::new_with_mode(100.0, 100.0, ColorMode::Cmyk);
        let layer = page.layers[0].id;
        filled(&mut page, layer, area, 0.6);
        blended(&mut page, layer, Rect::new(20.0, 20.0, 80.0, 80.0), color, blend);
        (page, area)
    }

    fn as_rgb(doc: &Document) -> Document {
        let mut rgb = doc.clone();
        rgb.color_mode = ColorMode::Rgb;
        rgb
    }

    /// Was the document last weighed drawn in inks?
    fn drawn_in_inks(view: &PageView) -> bool {
        view.drawn.last().is_some_and(|d| d.inks)
    }

    /// The note that the page is in CMYK and the layers open in RGB.
    fn is_screen_note(note: &str) -> bool {
        note.starts_with("the file's own page is in CMYK, and the document opens in RGB")
    }

    /// The page of an RGB document printed in CMYK has its transparency blended in either colors: a
    /// green screened over a gray of black ink leaves no ink when blended in inks, and shows a light
    /// green when blended in screen colors. The layers are weighed in the colors that draw them closer
    /// to the page, so they match either page, and where those are inks a note says that they open in
    /// screen colors.
    #[test]
    fn an_rgb_documents_blending_matches_its_page_printed_in_cmyk() {
        use vectorcraft_color::BlendMode;
        let (screened, area) = gray_page(GREEN, BlendMode::Screen);
        let layers = as_rgb(&screened);
        let shown = |d: &Document| comparison_render(&mut vectorcraft_render::Renderer::new(), d, area, compare_scale(area), 1);
        let rgb = shown(&layers);
        let at = (rgb.height as usize / 2 * rgb.width as usize + rgb.width as usize / 2) * 4;
        let [r, g, b] = [0, 1, 2].map(|k| f32::from(rgb.pixels[at + k]) / 255.0);
        assert!(compared(&shown(&screened), &rgb, &[], &[]).any > MAX_DIFFERENCE, "the two ways of blending look different");
        // A page blended in inks, and one blended in screen colors (its middle painted that green).
        let (on_screen, _) = gray_page(vectorcraft_color::Color::rgb(r, g, b), BlendMode::Normal);
        for (page, inks) in [(&screened, true), (&on_screen, false)] {
            let frame = frame_of(page, &[area]);
            let mut view = PageView::new(&frame);
            let notes = compare(&frame, &mut view, &layers, false).unwrap();
            assert_eq!(drawn_in_inks(&view), inks);
            assert_eq!(view.draws, 1 + usize::from(inks), "drawn in inks only when it differs in screen colors");
            assert_eq!((notes.len(), notes.iter().all(|n| is_screen_note(n))), (usize::from(inks), true), "{notes:?}");
        }
    }

    /// Two pages in a document of `mode`, a gray on each; the second has a green over its gray,
    /// blended by Screen when `screened`, else by Normal. Their areas are returned too.
    fn two_pages(mode: ColorMode, screened: bool) -> (Document, [Rect; 2]) {
        let (a, b) = (Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(200.0, 0.0, 300.0, 100.0));
        let mut page = Document::new_with_mode(300.0, 100.0, mode);
        let layer = page.layers[0].id;
        filled(&mut page, layer, a, 0.6);
        filled(&mut page, layer, b, 0.6);
        let blend = if screened { vectorcraft_color::BlendMode::Screen } else { vectorcraft_color::BlendMode::Normal };
        blended(&mut page, layer, Rect::new(220.0, 20.0, 280.0, 80.0), GREEN, blend);
        (page, [a, b])
    }

    /// The colors are chosen from every page, also when only some of them are asked for:
    /// here the first page has no transparency, and the second is blended in inks. The layers then
    /// match the pages.
    #[test]
    fn the_blending_space_is_chosen_from_every_page() {
        let (page, [a, b]) = two_pages(ColorMode::Cmyk, true);
        let layers = as_rgb(&page);
        let frame = frame_of(&page, &[a, b]);
        let mut view = PageView::new(&frame);
        view.layered(&layers, &[0]);
        assert!(drawn_in_inks(&view));
        assert!(view.drawn.last().is_some_and(|d| d.pages.iter().all(Option::is_some)), "both pages' drawings are kept");
        let draws = view.draws;
        assert!(compare(&frame, &mut view, &layers, false).is_ok());
        assert_eq!(view.draws, draws, "what the note needs was drawn for the choice");
    }

    /// Only an RGB document with transparency, weighed against a CMYK page that it doesn't draw as, is
    /// drawn both ways. An RGB document without transparency (on a page that it doesn't draw as
    /// either), a CMYK document, and an RGB page are drawn once, as they are. One draw is for both pages.
    #[test]
    fn only_an_rgb_document_with_transparency_on_a_cmyk_page_is_drawn_both_ways() {
        let (cmyk_page, areas) = two_pages(ColorMode::Cmyk, true);
        let (plain_page, _) = two_pages(ColorMode::Cmyk, false);
        let (rgb_page, _) = two_pages(ColorMode::Rgb, true);
        for (what, page, layers, draws, inks) in [
            ("an RGB document with transparency", &cmyk_page, &as_rgb(&cmyk_page), 2, true),
            ("an RGB document without transparency", &cmyk_page, &as_rgb(&plain_page), 1, false),
            ("a CMYK document", &cmyk_page, &cmyk_page, 1, false),
            ("an RGB page", &rgb_page, &as_rgb(&cmyk_page), 1, false),
        ] {
            let frame = frame_of(page, &areas);
            let mut view = PageView::new(&frame);
            view.layered(layers, &[0, 1]);
            assert_eq!((view.draws, drawn_in_inks(&view)), (draws, inks), "{what}");
            view.layered(layers, &[0, 1]);
            assert_eq!(view.draws, draws, "{what} isn't drawn again");
        }
    }

    /// Each document is drawn in colors of its own, whichever was weighed first: one without
    /// transparency stays in screen colors after another was drawn in inks, and its kept drawing is
    /// still its own.
    #[test]
    fn the_colors_of_one_document_are_not_those_of_the_next() {
        use vectorcraft_color::BlendMode;
        let (page, area) = gray_page(GREEN, BlendMode::Screen);
        let blended = as_rgb(&page);
        let opaque = as_rgb(&gray_page(vectorcraft_color::Color::rgb(0.0, 1.0, 1.0), BlendMode::Normal).0);
        let on_screen = comparison_render(&mut vectorcraft_render::Renderer::new(), &opaque, area, compare_scale(area), 1).pixels;
        let in_ink = comparison_render(&mut vectorcraft_render::Renderer::new(), &in_inks(&opaque), area, compare_scale(area), 1).pixels;
        assert!(on_screen != in_ink, "the two ways of drawing it look different");
        let frame = frame_of(&page, &[area]);
        for blended_first in [true, false] {
            let mut view = PageView::new(&frame);
            let order = if blended_first { [&blended, &opaque] } else { [&opaque, &blended] };
            for doc in order.into_iter().chain(order) {
                let inks = std::ptr::eq(doc, &blended);
                view.layered(doc, &[0]);
                assert_eq!(drawn_in_inks(&view), inks);
                let kept = view.drawn.last().unwrap().pages[0].as_ref().unwrap();
                assert!(inks || kept.pixels.pixels == on_screen);
            }
            assert_eq!(view.draws, 3, "one both ways, one once");
        }
    }

    /// Layers refused in inks, which draw closer to the page, are used when screen colors pass the
    /// page check: the type, laid out again from the file's text, is not held against them, but a
    /// square that only screen colors draw as the page is. A view that is told so chooses screen
    /// colors at once. Layers refused in both stay in the ones that were chosen.
    #[test]
    fn layers_refused_in_the_closer_colors_are_weighed_in_the_others() {
        use vectorcraft_color::{BlendMode, Color};
        let area = Rect::new(0.0, 0.0, 100.0, 100.0);
        let square = Rect::new(83.0, 87.0, 91.0, 95.0);
        let made = |mode: ColorMode, type_color: Color, square_color: Color, blend: BlendMode| {
            let mut doc = Document::new_with_mode(100.0, 100.0, mode);
            let layer = doc.layers[0].id;
            filled(&mut doc, layer, area, 0.6);
            blended(&mut doc, layer, square, square_color, blend);
            let style = vectorcraft_doc::CharStyle { size: 50.0, fill: vectorcraft_color::Paint::solid(type_color), ..Default::default() };
            let text = vectorcraft_doc::TextObject::point(craft_geom::Point::new(10.0, 50.0), "MM", style);
            let mut text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
            text.blend = blend;
            doc.insert(Some(layer), usize::MAX, text).unwrap();
            doc
        };
        let layers = made(ColorMode::Rgb, GREEN, GREEN, BlendMode::Screen);
        let shown = comparison_render(&mut vectorcraft_render::Renderer::new(), &layers, area, 1.0, 1);
        let at = (91 * shown.width as usize + 87) * 4;
        let [r, g, b] = [0, 1, 2].map(|k| f32::from(shown.pixels[at + k]) / 255.0);
        // The type as inks blend it, and the square as screen colors do.
        let page = made(ColorMode::Cmyk, Color::cmyk(0.0, 0.0, 0.0, 0.0), Color::rgb(r, g, b), BlendMode::Normal);
        let frame = frame_of(&page, &[area]);
        let mut view = PageView::new(&frame);
        view.layered(&layers, &[0]);
        assert!(drawn_in_inks(&view), "inks draw closer to the page");
        assert!(compare(&frame, &mut view, &layers, true).is_ok());
        assert_eq!((view.draws, drawn_in_inks(&view)), (2, false), "both drawings are kept");
        let mut told = PageView::new(&frame).with_reflow(true);
        assert!(compare(&frame, &mut told, &layers, true).is_ok());
        assert_eq!((told.draws, drawn_in_inks(&told)), (1, false));
        // With a square that the page doesn't draw, neither passes.
        let mut refused = layers.clone();
        let layer = refused.layers[0].id;
        blended(&mut refused, layer, Rect::new(4.0, 84.0, 16.0, 96.0), Color::BLACK, BlendMode::Normal);
        for (view, inks) in [(&mut view, true), (&mut told, false)] {
            assert!(compare(&frame, view, &refused, true).is_err());
            assert_eq!(drawn_in_inks(view), inks);
        }
    }

    /// The note counts a color that the inks draw duller and about as light: a strip of bright magenta,
    /// beside the art that has the layers weighed in inks.
    #[test]
    fn the_note_counts_colors_of_about_the_same_lightness() {
        let (mut page, area) = gray_page(GREEN, vectorcraft_color::BlendMode::Screen);
        let layer = page.layers[0].id;
        let share = |notes: &[String]| notes[0].rsplit_once("about ").unwrap().1.split_once('%').unwrap().0.parse::<f64>().unwrap();
        let shown = |doc: &Document| {
            let frame = frame_of(doc, &[area]);
            let mut view = PageView::new(&frame);
            share(&compare(&frame, &mut view, &as_rgb(doc), false).unwrap())
        };
        let before = shown(&page);
        blended(
            &mut page,
            layer,
            Rect::new(0.0, 0.0, 100.0, 15.0),
            vectorcraft_color::Color::rgb(1.0, 0.0, 1.0),
            vectorcraft_color::BlendMode::Normal,
        );
        assert!(shown(&page) > before + 10.0);
    }

    /// Taking an object out of layers drawn in inks draws what is left in inks too, and the note then
    /// draws the screen colors of the pages that changed, once.
    #[test]
    fn layers_with_an_object_taken_out_stay_in_inks() {
        let (page, area) = gray_page(GREEN, vectorcraft_color::BlendMode::Screen);
        let mut layers = as_rgb(&page);
        let layer = layers.layers[0].id;
        // Under the gray, where the page doesn't show it.
        let hidden = filled(&mut layers, layer, Rect::new(4.0, 4.0, 12.0, 12.0), 1.0);
        let without = as_rgb(&page);
        assert!(layers.node(hidden).is_some() && without.node(hidden).is_none());
        let frame = frame_of(&page, &[area]);
        let mut view = PageView::new(&frame);
        let shares = view.weigh_without(&layers, &without, &[0]);
        assert_eq!(shares, [(0, 0.0, 0.0)]);
        view.adopt(&without);
        assert!(drawn_in_inks(&view));
        let draws = view.draws;
        for _ in 0..2 {
            let notes = compare(&frame, &mut view, &without, false).unwrap();
            assert!(notes.len() == 1 && is_screen_note(&notes[0]), "{notes:?}");
            assert_eq!(view.draws, draws + 1, "the screen colors alone are drawn, once");
        }
    }

    /// Transparency in the art of a symbol, a pattern or a brush can be blended in either colors, as
    /// that on the layers can.
    #[test]
    fn transparency_in_symbols_patterns_and_brushes_can_be_blended_in_either_colors() {
        let art = gray_page(GREEN, vectorcraft_color::BlendMode::Screen).0.layers[0].children().unwrap()[1].clone();
        let plain = Document::new(100.0, 100.0);
        assert!(!blends_in_either(true, &plain));
        let mut symbol = plain.clone();
        symbol.symbols.push(Symbol { name: "Glow".into(), art: art.clone(), dynamic: false });
        let mut pattern = plain.clone();
        pattern.patterns.push(vectorcraft_doc::PatternDef::new("Glow", vec![art.clone()]));
        let mut brush = plain;
        let kind = vectorcraft_brush::BrushKind::Art(vectorcraft_brush::ArtBrush { art: art.as_ref().clone(), ..Default::default() });
        vectorcraft_brush::store(&mut brush, &[vectorcraft_brush::Brush { name: "Glow".into(), kind }]);
        for doc in [symbol, pattern, brush] {
            assert!(blends_in_either(true, &doc));
            assert!(!blends_in_either(false, &doc), "on an RGB page");
        }
    }
}
