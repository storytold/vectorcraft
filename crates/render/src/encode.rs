//! Raster export: render a document region with [`RasterExportOptions`] (resolution, background,
//! anti-aliasing) and encode it as PNG ([`png`]: resolution in `pHYs`, Adam7 interlacing), JPEG
//! ([`jpeg`]: RGB, CMYK or grey, progressive, resolution and colour profile), lossless or lossy WebP,
//! lossless JPEG XL, or a palette image ([`quantize`]) as PNG-8 or [`gif`], [`tiff`] (RGB, CMYK or grey, LZW, either byte
//! order, the profile), [`bmp`] (1–32 bits, RLE) or [`tga`]; [`web`] adds what Save for Web optimises
//! further (web snap, colour table edits, lossy GIF, comments); [`psd`] writes layered bitmaps.

pub mod bmp;
pub mod gif;
pub mod jpeg;
pub mod png;
pub mod psd;
mod psd_type;
pub mod quantize;
pub mod tga;
pub mod tiff;
pub mod web;

use std::borrow::Cow;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::Arc;

use craft_geom::Rect;
use vectorcraft_doc::{Boxes, Document, Node, NodeKind, SliceArea, SymbolBoxes};

use crate::addons::halftone::{restore_uncut_strokes, uncut_strokes};
use crate::effects::stroke::without_lobe_fallback;
use crate::{AntiAlias, RenderOptions, Rendered, Renderer, fx};

/// A raster file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RasterFormat {
    Png,
    Jpeg,
    WebP,
    /// Lossless JPEG XL.
    Jxl,
    /// Indexed PNG: a palette of up to 256 colours.
    Png8,
    Gif,
    Tiff,
    Bmp,
    Tga,
    /// Layered bitmap (.psd).
    Psd,
}

/// How a raster export renders and encodes.
#[derive(Clone, Debug, PartialEq)]
pub struct RasterExportOptions {
    /// Resolution in pixels per inch: 72 renders one pixel per point. Stored in the file.
    pub ppi: f64,
    /// Opaque background colour (RGB); `None` = transparent (JPEG has no alpha: white).
    pub background: Option<[u8; 3]>,
    pub anti_alias: AntiAlias,
    /// PNG, PNG-8: Adam7 interlacing; GIF: interlaced rows.
    pub interlaced: bool,
    /// JPEG quality 0–100, and lossy WebP's.
    pub quality: u8,
    /// WebP: lossless (`true`), or lossy at [`Self::quality`].
    pub webp_lossless: bool,
    /// WebP: the sRGB profile in an `ICCP` chunk.
    pub webp_embed_icc: bool,
    /// JPEG colour model, coding and profile.
    pub jpeg: jpeg::JpegOptions,
    /// PNG-8 and GIF: the colour reduction (also BMP's at 1, 4 and 8 bits).
    pub palette: quantize::PaletteOptions,
    /// TIFF colour model, compression, byte order and profile.
    pub tiff: tiff::TiffOptions,
    /// BMP layout, depth, compression and row order.
    pub bmp: bmp::BmpOptions,
    /// Targa depth.
    pub tga: tga::TgaOptions,
    /// PSD colour model, layers and profile.
    pub psd: psd::PsdOptions,
    /// Appearance of Black › Printing / Exporting › Output All Blacks as Rich Black: pure CMYK
    /// black (K alone at 100%) becomes RGB black in RGB raster exports (document values unchanged).
    pub rich_black: bool,
    /// JPEG, TIFF, WebP and PSD: an XMP packet to store in the file, at most [`jpeg::MAX_XMP`] bytes
    /// in a JPEG. The other formats leave it out.
    pub xmp: Option<String>,
}

impl Default for RasterExportOptions {
    fn default() -> Self {
        Self {
            ppi: 72.0,
            background: None,
            anti_alias: AntiAlias::Art,
            interlaced: false,
            quality: 90,
            webp_lossless: true,
            webp_embed_icc: true,
            jpeg: jpeg::JpegOptions::default(),
            palette: quantize::PaletteOptions::default(),
            tiff: tiff::TiffOptions::default(),
            bmp: bmp::BmpOptions::default(),
            tga: tga::TgaOptions::default(),
            psd: psd::PsdOptions::default(),
            rich_black: false,
            xmp: None,
        }
    }
}

impl RasterExportOptions {
    /// Pixels per point.
    pub fn scale(&self) -> f64 {
        self.ppi / 72.0
    }

    /// Pixel size of `region` exported as `format`, or an error when it is larger than this
    /// computer can export: more than [`crate::raster_size`] allows, or, for a grayscale TIFF, which
    /// is drawn in tiles past that size, more than the file or the memory beside `held` bytes of
    /// other files of the same export holds.
    pub fn pixel_size(&self, region: Rect, format: RasterFormat, held: u64) -> Result<(u32, u32), String> {
        let scale = self.scale();
        let (w, h) = crate::region_pixels(region, scale);
        if scale.is_finite() && self.tiled(format, w, h) {
            crate::options::check_tiled_size(w, h, held)?;
            tiff::check_gray_size(w, h, &self.tiff)?;
            return Ok((w, h));
        }
        crate::raster_size(region, scale)
    }

    /// Is an image of `w` × `h` pixels drawn in tiles and written as they come
    /// ([`tiff::export_gray`])?
    pub fn tiled(&self, format: RasterFormat, w: u32, h: u32) -> bool {
        format == RasterFormat::Tiff && self.tiff.color_model == jpeg::ColorModel::Gray && crate::options::needs_tiles(w, h)
    }

    /// What the renderer draws for `format`: template layers and guides left out, over the background
    /// (white for a JPEG or a flat PSD without one), composited in floating point.
    pub fn render_options(&self, format: RasterFormat) -> RenderOptions {
        let flat = format == RasterFormat::Jpeg || (format == RasterFormat::Psd && !self.psd.layers);
        let background = self.background.or(flat.then_some([255; 3]));
        RenderOptions {
            background: background.map(|[r, g, b]| [r, g, b, 255]),
            skip_templates: true,
            anti_alias: self.anti_alias,
            // Opaque art stays exactly opaque where translucent edges cross it (#787).
            precise: true,
            // Shapes meeting edge to edge leave no seam (#983).
            supersample: true,
            rasterize_bands: true,
            rich_black: self.rich_black,
            ..Default::default()
        }
    }

    /// Encode a rendered image as `format`. A CMYK JPEG separates the screen colours, and a PSD is
    /// flat; [`Renderer::export_region`] draws the inks and the layers instead.
    pub fn encode(&self, img: &Rendered, format: RasterFormat) -> Result<Vec<u8>, String> {
        match format {
            RasterFormat::Png => {
                png::encode(&img.to_straight(), img.width, img.height, &png::PngOptions { ppi: Some(self.ppi), interlaced: self.interlaced })
            }
            RasterFormat::Jpeg => {
                let px = match self.jpeg.color_model {
                    jpeg::ColorModel::Cmyk => jpeg::separated(img),
                    model => jpeg::screen_pixels(img, model == jpeg::ColorModel::Gray),
                };
                self.encode_jpeg(&px, img.width, img.height)
            }
            RasterFormat::WebP => webp(img, (!self.webp_lossless).then_some(self.quality), self.webp_embed_icc, self.xmp.as_deref()),
            RasterFormat::Jxl => jxl(img),
            RasterFormat::Png8 | RasterFormat::Gif => {
                let ix = quantize::quantize(&img.to_straight(), img.width, img.height, &self.palette);
                match format {
                    RasterFormat::Gif => gif::encode(&ix, self.interlaced),
                    _ => png::encode_indexed(&ix, &png::PngOptions { ppi: Some(self.ppi), interlaced: self.interlaced }),
                }
            }
            RasterFormat::Tiff => tiff::encode(img, self.ppi, self.xmp.as_deref(), &self.tiff),
            RasterFormat::Bmp => bmp::encode(&img.to_straight(), img.width, img.height, self.ppi, &self.bmp, &self.palette),
            RasterFormat::Tga => tga::encode(&img.to_straight(), img.width, img.height, &self.tga),
            RasterFormat::Psd => psd::encode(img, self.ppi, self.xmp.as_deref(), &self.psd),
        }
    }

    /// The samples `px` (see [`jpeg::encode`]) as a JPEG with these settings and [`Self::xmp`].
    fn encode_jpeg(&self, px: &[u8], width: u32, height: u32) -> Result<Vec<u8>, String> {
        let file = jpeg::encode(px, width, height, self.quality, Some(self.ppi), &self.jpeg)?;
        match &self.xmp {
            Some(xmp) => jpeg::with_xmp(file, xmp),
            None => Ok(file),
        }
    }

    /// Does `format` write ink amounts (a CMYK JPEG or TIFF)?
    fn cmyk(&self, format: RasterFormat) -> bool {
        match format {
            RasterFormat::Jpeg => self.jpeg.color_model == jpeg::ColorModel::Cmyk,
            RasterFormat::Tiff => self.tiff.color_model == jpeg::ColorModel::Cmyk,
            _ => false,
        }
    }
}

impl Renderer {
    /// [`Self::export_region`] as PSD, with the art its layers hold and the objects whose blending
    /// with the layers below them the PSD layers don't keep.
    pub fn export_psd(&mut self, doc: &Document, region: Rect, opts: &RasterExportOptions) -> Result<(Vec<u8>, psd::LayerReport), String> {
        psd::export(self, doc, region, opts)
    }

    /// Render `region` of `doc` (an artboard or any rect) as exported and encode it as `format`.
    /// Callers check the size first ([`RasterExportOptions::pixel_size`]). A CMYK JPEG or TIFF is
    /// drawn as ink amounts ([`Renderer::render_region_inks`]); a PSD with its layers
    /// ([`Self::export_psd`]); a large grayscale TIFF in tiles.
    pub fn export_region(&mut self, doc: &Document, region: Rect, format: RasterFormat, opts: &RasterExportOptions) -> Result<Vec<u8>, String> {
        if format == RasterFormat::Psd {
            return self.export_psd(doc, region, opts).map(|(file, _)| file);
        }
        let (w, h) = crate::region_pixels(region, opts.scale());
        if opts.tiled(format, w, h) {
            return tiff::export_gray(self, doc, region, opts);
        }
        if opts.cmyk(format) {
            let inks = self.render_region_inks(doc, region, opts.scale(), &opts.render_options(format));
            return match format {
                RasterFormat::Tiff => tiff::encode_samples(&inks, w, h, opts.ppi, opts.xmp.as_deref(), &opts.tiff),
                _ => opts.encode_jpeg(&inks, w, h),
            };
        }
        let img = self.render_region_with(doc, region, opts.scale(), &opts.render_options(format));
        opts.encode(&img, format)
    }
}

/// Baseline RGB JPEG at `quality` 1–100, partly transparent pixels flattened on white, with the
/// resolution `ppi` (if any) in the JFIF header and no colour profile.
pub(crate) fn jpeg(img: &Rendered, quality: u8, ppi: Option<f64>) -> Result<Vec<u8>, String> {
    let o = jpeg::JpegOptions { embed_icc: false, ..Default::default() };
    jpeg::encode(&jpeg::screen_pixels(img, false), img.width, img.height, quality, ppi, &o)
}

/// A straight-alpha pixel composited over white.
pub fn on_white(p: &[u8; 4]) -> [u8; 3] {
    let a = u32::from(p[3]);
    [0, 1, 2].map(|i| ((u32::from(p[i]) * a + 255 * (255 - a) + 127) / 255) as u8)
}

/// WebP: lossless (`VP8L`) when `lossy_quality` is `None`, else lossy (`VP8 `, with an `ALPH`
/// chunk when some pixels are not opaque) at that quality 0–100. With `embed_icc` the file is
/// extended (`VP8X`) and holds the sRGB profile in an `ICCP` chunk; with `xmp` it is extended too
/// and holds that packet in an `XMP ` chunk.
pub(crate) fn webp(img: &Rendered, lossy_quality: Option<u8>, embed_icc: bool, xmp: Option<&str>) -> Result<Vec<u8>, String> {
    let icc = if embed_icc {
        Some(vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).map_err(|e| format!("WebP colour profile: {e}"))?.to_vec())
    } else {
        None
    };
    let mut src = craft_image_codecs::Image::from_raw(
        img.width,
        img.height,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        img.to_straight(),
    )
    .map_err(|e| format!("WebP encoding failed: {e}"))?
    .with_icc(icc);
    src.meta.xmp = xmp.map(str::to_string);
    let opts = craft_image_codecs::EncodeOptions {
        webp_lossless: lossy_quality.is_none(),
        webp_quality: lossy_quality.unwrap_or(100).min(100),
        embed_icc,
        ..craft_image_codecs::EncodeOptions::default()
    };
    let file = craft_image_codecs::encode(&src, craft_image_codecs::Format::WebP, &opts).map_err(|e| format!("WebP encoding failed: {e}"))?;
    if lossy_quality.is_some() && vp8_partition_at_limit(&file) {
        return Err("WebP encoding failed: the image is too large for lossy WebP: lower the resolution or choose Lossless".into());
    }
    Ok(file)
}

/// JPEG XL: lossless, 8 bits a channel with straight alpha. A file without a colour profile is sRGB,
/// which the pixels are.
fn jxl(img: &Rendered) -> Result<Vec<u8>, String> {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType, encode};
    if img.width.min(img.height) < 2 {
        return Err(format!("JPEG XL encoding failed: {} × {} pixels is too small", img.width, img.height));
    }
    Image::from_raw(img.width, img.height, ChannelLayout::Rgba, SampleType::U8, img.to_straight())
        .and_then(|src| encode(&src, Format::Jxl, &EncodeOptions::default()))
        .map_err(|e| format!("JPEG XL encoding failed: {e}"))
}

/// The largest first-partition size a VP8 key frame's 19-bit size field holds (RFC 6386 §9.1).
const VP8_FIRST_PARTITION_LIMIT: u32 = (1 << 19) - 1;

/// Does the `VP8 ` chunk of RIFF WebP `file` give its first partition the size limit? The encoder
/// writes the limit for a larger partition too, and a decoder then reads the token partition from
/// the wrong offset, so a frame at the limit is not written.
fn vp8_partition_at_limit(file: &[u8]) -> bool {
    let mut at = 12usize;
    while let Some(head) = file.get(at..).and_then(|rest| rest.get(..8)) {
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]);
        if &head[..4] == b"VP8 " {
            return file.get(at + 8..).and_then(|rest| rest.get(..3)).is_some_and(|tag| {
                let tag = u32::from(tag[0]) | (u32::from(tag[1]) << 8) | (u32::from(tag[2]) << 16);
                tag >> 5 >= VP8_FIRST_PARTITION_LIMIT
            });
        }
        let Some(next) = usize::try_from(u64::from(len) + u64::from(len % 2) + 8).ok().and_then(|n| at.checked_add(n)) else {
            break;
        };
        at = next;
    }
    false
}

/// Bounds of the art an export draws: visible objects off template layers (guides left out),
/// each measured by [`crate::effect_bounds`]: with its strokes and its effects (the effects of
/// groups, layers, type and images included), symbol instances by their art, and a Shaper group
/// without effects of its own by the art it shows. Type, in groups, symbols and live objects too, is
/// measured by the outlines of its letters and their strokes instead of its layout box, so blank
/// type adds nothing. A layer's own fills, strokes and effects are measured without its template
/// sublayers ([`Document::without_template_sublayers`]). A brushed stroke is measured by its width,
/// and in a blend, envelope or repeat by its brush art too: [`output_bounds`] holds all brush art.
/// `None` when nothing would be drawn.
pub fn art_bounds(doc: &Document) -> Option<Rect> {
    art_bounds_as_held(&doc.without_template_sublayers())
}

/// [`art_bounds`] of `doc` with the art of its template sublayers, which the effects of the layers
/// that hold them read: for a caller that has emptied them, or that draws `doc` as it is.
pub fn art_bounds_as_held(doc: &Document) -> Option<Rect> {
    shown_art_bounds(&sized_document(doc))
}

/// `doc` as the size of its output is measured: as it is drawn ([`Document::with_open_fills_hidden`]), and
/// as [`opened_for_size`] gives it when its clipping paths make too many copies.
pub fn sized_document(doc: &Document) -> Cow<'_, Document> {
    let drawn = doc.with_open_fills_hidden();
    match opened_for_size(&drawn, &drawn.layers, &|_| false) {
        Some(opened) => Cow::Owned(opened),
        None => drawn,
    }
}

/// `doc` with `layers` in place of its own, to measure the size of a file of them in, when the copies that
/// its clipping paths make do not fit in the limit on generated objects
/// ([`crate::effects::sized_clip_copies_pass_limit`]). Measuring the clip groups would make them again for
/// each one. The clip groups and clipping layers with such a path are open there, so that the size holds all
/// that an output draws with the copies or without them. The path itself is hidden, but one that paints, or
/// whose shape its holder or a group or layer around that paints, keeps its place and its copies. Below an
/// effect that places art by its box they keep clipping ([`crate::effects::open_copied_clips`]). A picked
/// path without paint or a retained path that clips by overlap is measured by its clipping outline. The
/// outlines of the picked paths without paint share that limit: after the first, one whose copies do not fit
/// in it is measured without them, unless a group or layer paints its shape. `None` when the copies fit.
/// [`opened_sizes`] counts the documents in which `layers` show such a clip.
pub fn opened_for_size(doc: &Document, layers: &[Arc<Node>], picked: &dyn Fn(&Node) -> bool) -> Option<Document> {
    if !crate::effects::sized_clip_copies_pass_limit(doc, layers) {
        return None;
    }
    let mut before = doc.clone();
    before.layers = layers.to_vec();
    let before = before.with_placed_art().into_owned();
    let shown = layers.iter().filter(|layer| layer.visible && !layer.is_template()).cloned().collect();
    if shows_copied_clip(&before, shown) {
        OPENED_SIZES.set(OPENED_SIZES.get() + 1);
    }
    Some(with_clips_opened(&before, layers, picked, vectorcraft_doc::live::max_generated()))
}

/// Whether a clipping path that makes copies clips something that `art` shows, in the symbols and placed
/// files of `doc` that it shows too, those of its opacity masks aside. Hidden objects, guides and template
/// layers count only where they are measured ([`fx::keeps_undrawn`]), and hidden objects in a blend, whose
/// steps can show them. The original shapes that a Shaper group keeps are not measured.
pub fn shows_copied_clip(doc: &Document, art: Vec<Arc<Node>>) -> bool {
    if art.is_empty() {
        return false;
    }
    // Each symbol and file is taken out when it is first shown, so it is looked into once.
    let mut symbols: HashMap<&str, &Arc<Node>> = doc.symbols.iter().rev().map(|s| (s.name.as_str(), &s.art)).collect();
    let mut files: HashMap<String, Arc<Node>> = doc.placed_art().into_iter().collect();
    // Each object with whether it is in a blend.
    let mut pending: Vec<(Arc<Node>, bool)> = art.into_iter().map(|n| (n, false)).collect();
    while let Some((n, blended)) = pending.pop() {
        if crate::effects::clips_by_copies(&n) {
            return true;
        }
        if let NodeKind::Repeat(r) = &n.kind {
            // Only what its placements draw is measured.
            if r.instances(Some(doc)) == 0 {
                continue;
            }
            match r.selected_source_counts(Some(doc)) {
                Some(placed) => pending.extend(placed.into_iter().map(|(source, _)| (source.clone(), blended))),
                None => pending.extend(r.drawn_art(Some(doc)).iter().map(|source| (source.clone(), blended))),
            }
            continue;
        }
        let blended = blended || matches!(n.kind, NodeKind::Blend { .. });
        let all = !matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. }) || fx::keeps_undrawn(&n);
        let members = n.children().into_iter().flatten().skip(usize::from(n.extras().shaper.is_some()));
        let measured = members.filter(|c| all || (c.visible || blended) && !c.is_guide() && !c.is_template());
        pending.extend(measured.map(|c| (c.clone(), blended)));
        match &n.kind {
            NodeKind::SymbolInstance { symbol, .. } => pending.extend(symbols.remove(symbol.as_str()).map(|art| (art.clone(), false))),
            NodeKind::Text(t) => {
                let inline = t.runs.iter().filter_map(|r| r.inline.as_ref());
                pending.extend(inline.filter_map(|art| symbols.remove(art.symbol.as_str())).map(|art| (art.clone(), false)));
            }
            NodeKind::PlacedDocument(p) => pending.extend(files.remove(&p.key).map(|art| (art, false))),
            _ => {}
        }
    }
    false
}

thread_local! {
    static OPENED_SIZES: Cell<u64> = const { Cell::new(0) };
}

/// How often [`opened_for_size`] has opened a clipping path of shown art on this thread, once for each
/// document that it gave. A caller that reads it before and after it measures art knows whether the bounds
/// are approximate.
pub fn opened_sizes() -> u64 {
    OPENED_SIZES.get()
}

/// Sets [`opened_sizes`] on this thread, for [`crate::carry`].
pub(crate) fn set_opened_sizes(count: u64) {
    OPENED_SIZES.set(count);
}

/// What `measure` returns, without adding to [`opened_sizes`]: for bounds that only limit the work.
fn without_opened_sizes<T>(measure: impl FnOnce() -> T) -> T {
    let before = OPENED_SIZES.get();
    let measured = measure();
    OPENED_SIZES.set(before);
    measured
}

/// [`opened_for_size`] of a document whose copies do not fit. The outlines of the picked paths without paint,
/// and of those below an effect that places art by its box, hold the copies that fit in `room` objects
/// together. The first one holds them however many it makes, so the crop of a clipping path alone is that of
/// its copies.
fn with_clips_opened(doc: &Document, layers: &[Arc<Node>], picked: &dyn Fn(&Node) -> bool, room: usize) -> Document {
    use crate::effects::{ClipRoom, clip_paints, clip_region, clip_without_copies, drawn_clip};

    let room = ClipRoom::new(room);
    crate::effects::layers_with_open_clips(doc, layers, &room, &|painted, clip| {
        let region = picked(clip) && !(clip.visible && clip_paints(clip));
        if region && let Some(outline) = room.region(clip) {
            return outline;
        }
        // An output draws what the path or a group around it paints with the copies, so the size holds them.
        if let Some(drawn) = drawn_clip(painted, clip) {
            return drawn;
        }
        let plain = clip_without_copies(clip);
        if region { clip_region(&plain) } else { Node { visible: false, ..plain } }
    })
}

/// [`art_bounds_as_held`] of `drawn`, which [`sized_document`] gives.
fn shown_art_bounds(drawn: &Document) -> Option<Rect> {
    let symbols = drawn.symbol_boxes();
    let layers = || drawn.layers.iter().fold(None, |acc, l| craft_geom::union_opt(acc, drawn_bounds(&symbols, l)));
    crate::brush_fx::without_points(|| fx::sharing_live_brushes(layers))
}

/// [`art_bounds_as_held`] without the brush art of the objects in live objects and symbols either:
/// each brushed stroke is measured by its width, as [`crate::effect_bounds_without_brush_art`]
/// measures it. The page of a file that writes plain paths.
pub fn plain_art_bounds_as_held(doc: &Document) -> Option<Rect> {
    crate::brush_fx::without_brush_art(|| art_bounds_as_held(doc))
}

/// [`art_bounds`] grown to the brush art that brushed strokes draw: the page of an export that is
/// the size of its art. `None` when nothing would be drawn.
pub fn output_bounds(doc: &Document) -> Option<Rect> {
    output_bounds_as_held(&doc.without_template_sublayers())
}

/// [`output_bounds`] of `doc` with the art of its template sublayers, as [`art_bounds_as_held`]
/// measures it. The layers count as one measurement ([`fx::brush_art_bounds_each`]), which makes the brush
/// art of a live object once ([`fx::keeping_live_brush_art`]).
pub fn output_bounds_as_held(doc: &Document) -> Option<Rect> {
    let drawn = sized_document(doc);
    let symbols = drawn.symbol_boxes();
    fx::brush_art_bounds_each(&symbols, |brush_art| {
        fx::keeping_live_brush_art(drawn.layers.iter().map(Arc::as_ref), || {
            drawn.layers.iter().fold(shown_art_bounds(&drawn), |acc, l| craft_geom::union_opt(acc, brush_art(l)))
        })
    })
}

/// [`output_bounds`] of `doc` with the placed files its art shows read first
/// ([`crate::placed_document::read_drawn_files`]), as drawing the output reads them: the page of an
/// export is then the same before and after the document is drawn. They stay read until it is measured,
/// within the limit of [`KeptReads`](vectorcraft_doc::placed_document::KeptReads).
pub fn read_output_bounds(doc: &Document) -> Option<Rect> {
    let _kept = vectorcraft_doc::placed_document::KeptReads::begin();
    let doc = &*doc.without_template_sublayers();
    crate::placed_document::read_drawn_files(doc);
    output_bounds_as_held(doc)
}

/// [`read_output_bounds`] of `doc` with the art of its template sublayers ([`output_bounds_as_held`]),
/// whose files are read too: the effects of the layers around them take in that art.
pub fn read_output_bounds_as_held(doc: &Document) -> Option<Rect> {
    let _kept = vectorcraft_doc::placed_document::KeptReads::begin();
    crate::placed_document::read_drawn_files(&template_sublayers_drawn(doc));
    output_bounds_as_held(doc)
}

/// The keys of the placed documents that count when [`read_output_bounds`] and
/// [`read_output_bounds_as_held`] measure `doc`, without those placed in their files: the drawn ones,
/// and the hidden ones in visible objects that are measured with all their members, as a group with
/// a Transform effect is, and in the art of the brushes drawn with. No file is opened.
pub fn measured_placed_keys(doc: &Document) -> HashSet<String> {
    /// The outermost visible objects in `n` that are measured with the hidden objects in them.
    fn whole<'a>(n: &'a Node, out: &mut Vec<&'a Node>) {
        let Some(children) = n.children().filter(|_| n.visible) else { return };
        if keeps_undrawn(n) {
            out.push(n);
        } else {
            children.iter().for_each(|c| whole(c, out));
        }
    }
    let doc = &*template_sublayers_drawn(doc);
    let mut kept = vec![];
    doc.layers.iter().for_each(|l| whole(l, &mut kept));
    placed_keys(doc, &kept)
}

/// The keys of all the placed documents that the objects of `doc` hold, the hidden ones and those in
/// the art of their brushes included, as an export's crop counts them
/// ([`crate::output_bounds`]). No file is opened.
pub fn held_placed_keys(doc: &Document) -> HashSet<String> {
    placed_keys(doc, &doc.layers.iter().map(Arc::as_ref).collect::<Vec<_>>())
}

/// The keys of the placed documents that `doc` draws and of all those in the objects `whole` of it.
fn placed_keys(doc: &Document, whole: &[&Node]) -> HashSet<String> {
    let mut placed = crate::placed_document::drawn_placements(doc, None, true);
    placed.extend(vectorcraft_brush::brush_dependencies(doc, whole));
    let mut keys: HashSet<String> = placed.into_iter().map(|p| p.key).collect();
    for n in whole {
        vectorcraft_doc::swatches::walk_with_masks(n, &mut |c| {
            if let NodeKind::PlacedDocument(p) = &c.kind {
                keys.insert(p.key.clone());
            }
        });
    }
    keys
}

/// `doc` with its template sublayers as layers that are drawn.
fn template_sublayers_drawn(doc: &Document) -> Cow<'_, Document> {
    let template_sublayer = |n: &Node| n.is_template() && !doc.layers.iter().any(|l| l.id == n.id);
    if !doc.any_node(template_sublayer) {
        return Cow::Borrowed(doc);
    }
    let mut shown = doc.clone();
    shown.edit_nodes_where(template_sublayer, |n| {
        if let NodeKind::Layer { template, .. } = &mut n.kind {
            *template = false;
        }
    });
    Cow::Owned(shown)
}

/// The slices of `doc` as laid out and numbered ([`Document::slice_layout`]). With Clip to Artboard
/// off, the auto slices cover what web output draws ([`slice_reach`]). A placed file counts with its
/// brush art once it is read: [`output_slice_layout`] reads the files first.
pub fn slice_layout(doc: &Document) -> Vec<SliceArea> {
    doc.slice_layout(slice_reach)
}

/// The art of `doc` that the auto slices of [`slice_layout`] cover with Clip to Artboard off:
/// [`output_bounds`] of the document without its opacity-mask or symbol editing layer.
pub fn slice_reach(doc: &Document) -> Option<Rect> {
    measured_for_slices(doc, output_bounds)
}

/// [`slice_layout`] as web output cuts it, without the temporary opacity-mask or symbol editing
/// layer. The placed files its art shows are read before measurement so the slices match the output.
pub fn output_slice_layout(doc: &Document) -> Vec<SliceArea> {
    doc.without_edit_modes().slice_layout(|d| measured_for_slices(d, read_output_bounds))
}

/// `measure` of `doc` without its opacity-mask or symbol editing layer. Strokes met while measuring
/// count for no export warning: what is written may not show them.
fn measured_for_slices(doc: &Document, measure: impl FnOnce(&Document) -> Option<Rect>) -> Option<Rect> {
    let (uncut, cut) = (uncut_strokes(), vectorcraft_brush::strokes_cut());
    let bounds = without_lobe_fallback(|| measure(&doc.without_edit_modes()));
    restore_uncut_strokes(uncut);
    vectorcraft_brush::restore_strokes_cut(cut);
    bounds
}

/// The bounds of `objects` together, each measured on its own as [`output_bounds`] measures a layer:
/// what an export draws of it ([`drawn_bounds`]) and its brush art. Symbol instances are measured by
/// their art in `symbols`. `None` when nothing would be drawn.
pub fn output_bounds_of(symbols: &SymbolBoxes, objects: &[Arc<Node>]) -> Option<Rect> {
    fx::brush_art_bounds_each(symbols, |brush_art| {
        let measured = |n: &Arc<Node>| craft_geom::union_opt(drawn_bounds(symbols, n), brush_art(n));
        let all = || objects.iter().fold(None, |acc, n| craft_geom::union_opt(acc, measured(n)));
        fx::keeping_live_brush_art(objects.iter().map(Arc::as_ref), || fx::sharing_live_brushes(all))
    })
}

/// The first artboard (else the art, [`read_output_bounds`]) rendered with a transparent background, its
/// longer side `max_side` pixels: the picture of a native file's embedded preview, and of the
/// thumbnail `vectorcraft-cli thumbnail` writes for file managers. It shows at most
/// [`crate::PICTURE_ART`] of the art that live objects and effects make, and pure CMYK black as the
/// canvas shows it ([`RenderOptions::for_region_preview`]). `None` when the document has
/// no artboard and no art, or the region can't be rendered at that size ([`crate::raster_size`]).
pub fn first_artboard(doc: &Document, max_side: u32) -> Option<Rendered> {
    first_artboard_with(doc, max_side, RenderOptions::for_region_preview(false))
}

/// [`first_artboard`] with `opts` and the same limit on made art, for a picture that does not follow the
/// canvas, such as the thumbnail kept with a library item.
pub fn first_artboard_with(doc: &Document, max_side: u32, opts: RenderOptions) -> Option<Rendered> {
    let _kept = vectorcraft_doc::placed_document::KeptReads::begin();
    let r = doc.artboards.first().map(|a| a.rect).or_else(|| read_output_bounds(doc))?;
    let scale = f64::from(max_side) / r.width().max(r.height());
    crate::raster_size(r, scale).ok()?;
    let opts = RenderOptions { made_art: Some(crate::PICTURE_ART), ..opts };
    Some(Renderer::new().render_region_with(&doc.without_template_sublayers(), r, scale, &opts))
}

/// [`first_artboard`] as a PNG.
pub fn first_artboard_png(doc: &Document, max_side: u32) -> Result<Option<Vec<u8>>, String> {
    first_artboard(doc, max_side).map(|img| img.to_png()).transpose()
}

/// Bounds of the art an export draws ([`art_bounds`]) that is on artboard rectangle `rect`: each
/// object of a layer or sublayer whose drawn bounds overlap `rect`, with all of its bounds. A group
/// counts as one object, and so does a clipping layer without a Pathfinder effect. Each piece a
/// layer's Pathfinder effect makes counts as one object, each contour on its own when the piece is a
/// path or compound path without effects. Each contour of a clipping layer's clip is tested
/// separately too.
/// A layer with both a Pathfinder effect and a geometry effect, and a clipping layer with a Pathfinder
/// effect and any other effect or with Trap, is tested by the objects of its evaluated art, where it
/// draws them, each with the shadow, glow or blur of the layer around it. Trap leaves the layer
/// clipping, so the contours of its clip are tested. Retained objects stay whole. Such a
/// layer or a copy that carries its own effects counts as one object when an effect draws across or
/// around its whole art: Crop Marks, Radial Blur, an SVG filter with a filter to draw, or Rasterize
/// with a white background and Create Clipping Mask off. A clipping layer and each of its copies
/// also count as one object with any other Rasterize or pixel filter of their own. For a layer that
/// does not clip, those effects reach past each object. The geometry effects of a layer without a
/// Pathfinder effect are not measured, nor are the other effects of a layer that does not clip and
/// has no Pathfinder effect with a geometry effect. `None` when no object overlaps `rect`.
/// Fit to Artwork Bounds measures the full swept stroke, including inner lobes.
/// The bounds of an object, piece or contour hold the brush art its brushed strokes draw, as
/// [`output_bounds`] measures it, and it is on `rect` when that art alone overlaps it. A member that
/// a Pathfinder effect takes draws none: the pieces do. A clip with effects that draws brush art is
/// not split into its contours. A repeat, group or symbol instance that drawing culls off `rect`
/// takes nothing from the limit on brush art ([`fx::brush_room_holds`]).
pub fn art_bounds_on(doc: &Document, rect: Rect) -> Option<Rect> {
    art_bounds_on_with(doc, rect, None)
}

/// Is there art on one of the artboard rectangles `rects` ([`art_bounds_on`])? Brush art is no longer
/// made once an object on a rectangle is found.
pub fn has_art_on_any(doc: &Document, rects: impl IntoIterator<Item = Rect>) -> bool {
    let mut rects = rects.into_iter();
    let first_two = [rects.next(), rects.next()];
    let mut renderer = Renderer::new();
    renderer.pass_layers = first_two[1].map(|_| crate::PtrMap::default());
    let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
    let drawn = doc.with_open_fills_hidden();
    first_two.into_iter().flatten().chain(rects).any(|rect| {
        renderer.check_outside(doc);
        crate::brush_fx::without_points(|| art_on(&drawn, rect, Some(&mut renderer), true)).is_some()
    })
}

#[cfg(test)]
thread_local! {
    /// How many times an object was measured, or its kept bounds were read, for one artboard
    /// (`Measures::drawn_on_board`).
    static OBJECTS_LOOKED_AT: Cell<usize> = const { Cell::new(0) };
}

/// The bounds of the objects in a layer, for a pass over artboards (`Renderer::pass_layers`).
pub(crate) struct LayerBoxes {
    /// The layer the objects are in, kept alive: entries are found by its address.
    layer: Arc<Node>,
    /// Whether the objects were measured with brush art, and with the frames of art that draws nothing.
    brushes: bool,
    frames: bool,
    boxes: Boxes<()>,
    /// The places in the layer of what is looked at again for each artboard: sublayers, which keep boxes of
    /// their own, objects whose bounds follow the artboard ([`fx::brush_room_holds`]), objects that took from
    /// a limit on live or brush art, and objects whose bounds are not finite.
    others: Vec<usize>,
}

/// The brush art bounds of the objects a renderer measured, by address (`Renderer::pass_brushes`), with
/// what each measure took from the limit on brush art.
pub(crate) type KeptBrushArt = crate::PtrMap<usize, (Arc<Node>, Option<Rect>, BrushesTaken)>;

/// What a measure took from the limit on brush art that a pass over an artboard has, to keep with its
/// result: what was left of the limit before it and after it.
#[derive(Clone, Copy)]
pub(crate) struct BrushesTaken {
    before: usize,
    after: usize,
}

impl BrushesTaken {
    /// Did the measure take nothing while some was left? It then made no brush art, and stands for any limit.
    fn took_nothing(self) -> bool {
        self.before == self.after && self.before > 0
    }

    /// Does the kept result stand for a measure made with `left` of the limit? The rest of the brush art
    /// is estimated once the limit is used up, so as much has to be left as before the kept measure, unless
    /// that measure [took nothing](Self::took_nothing).
    fn stands(self, left: usize) -> bool {
        left == self.before || self.took_nothing()
    }

    /// Takes from `left` what the kept measure took.
    fn take_again(self, left: &Cell<usize>) {
        if self.before != self.after {
            left.set(self.after);
        }
    }
}

/// Measures brush art for a pass over one artboard, each object once for all artboards of a renderer.
struct BrushArt<'a> {
    measure: &'a dyn Fn(&Node) -> Option<Rect>,
    /// Starts and ends measuring the contours of a path ([`fx::with_brush_art_bounds`]).
    contours: &'a dyn Fn(Option<&Node>),
    kept: &'a RefCell<KeptBrushArt>,
    /// How many more objects this artboard's measure makes brush art of before it estimates the rest.
    left: &'a Cell<usize>,
    /// Set once no more brush art is needed.
    done: &'a Cell<bool>,
}

impl BrushArt<'_> {
    fn of(&self, n: &Node) -> Option<Rect> {
        if self.done.get() { None } else { (self.measure)(n) }
    }

    /// [`Self::of`] `a`, kept by its address with the object, which holds that address.
    fn held(&self, a: &Arc<Node>) -> Option<Rect> {
        if self.done.get() {
            return None;
        }
        let key = Arc::as_ptr(a) as usize;
        let before = self.left.get();
        if let Some((node, b, taken)) = self.kept.borrow().get(&key)
            && Arc::ptr_eq(node, a)
            && taken.stands(before)
        {
            taken.take_again(self.left);
            return *b;
        }
        let b = (self.measure)(a);
        self.kept.borrow_mut().insert(key, (a.clone(), b, BrushesTaken { before, after: self.left.get() }));
        b
    }
}

/// What [`art_bounds_on`] measures objects with. Without `brushes`, a brushed stroke is measured by
/// its width. `board` is the artboard that the bounds are for, and `None` while they are measured to be
/// kept for every artboard. With `frames`, clips and symbol instances that draw nothing
/// count by their frames ([`draws_by_frames`]).
#[derive(Clone, Copy)]
struct Measures<'a, 'd> {
    symbols: &'a SymbolBoxes<'d>,
    brushes: Option<&'a BrushArt<'a>>,
    board: Option<Rect>,
    frames: bool,
}

impl Measures<'_, '_> {
    /// Is `n` an object with brushed strokes that draws nothing on the artboard, by the box drawing culls
    /// it by ([`fx::brush_room_holds`])? Its brush art is then not made, and takes nothing from the limit
    /// on brush art that the layers share.
    fn draws_off_board(self, n: &Arc<Node>, renderer: Option<&mut crate::Renderer>) -> bool {
        let Some(board) = self.board.filter(|_| fx::brush_room_holds(self.symbols, n)) else { return false };
        let room = crate::brush_fx::with_points(|| match renderer {
            Some(r) => r.bounds_of(self.symbols, n),
            None => crate::brush_fx::cull_bounds(self.symbols, n),
        });
        room.is_some_and(|b| !overlaps(b, board))
    }

    /// The result of `measure`, and what it took from the counts of brush art, to keep both.
    fn taken<T>(self, measure: impl FnOnce() -> T) -> (T, (fx::LiveBrushes, Option<BrushesTaken>)) {
        let before = self.brushes.map(|b| b.left.get());
        let (out, live) = fx::LiveBrushes::taken(measure);
        let brushes = self.brushes.zip(before).map(|(b, before)| BrushesTaken { before, after: b.left.get() });
        (out, (live, brushes))
    }

    /// Does the result kept with `live` and `brushes` stand for a measure made now ([`Self::taken`])? If
    /// so, this takes from the counts what that measure would.
    fn take_again(self, (live, brushes): (fx::LiveBrushes, Option<BrushesTaken>)) -> bool {
        let counted = self.brushes.zip(brushes);
        if counted.is_some_and(|(b, taken)| !taken.stands(b.left.get())) || !live.take_again() {
            return false;
        }
        if let Some((b, taken)) = counted {
            taken.take_again(b.left);
        }
        true
    }

    fn brush_art(self, n: &Node) -> Option<Rect> {
        self.brushes.and_then(|b| b.of(n))
    }

    /// [`drawn_bounds_as`] of `n` in an export, and its brush art.
    fn drawn(self, n: &Node, held: Option<&Arc<Node>>, renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
        let brush_art = match held {
            Some(a) if renderer.is_some() => self.brushes.and_then(|b| b.held(a)),
            _ => self.brush_art(n),
        };
        craft_geom::union_opt(drawn_bounds_as(self.symbols, n, held, renderer, true, self.frames), brush_art)
    }

    /// [`Self::drawn`] of `n`, or `None` when it [draws nothing on the artboard](Self::draws_off_board).
    fn drawn_on_board(self, n: &Arc<Node>, mut renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
        #[cfg(test)]
        OBJECTS_LOOKED_AT.set(OBJECTS_LOOKED_AT.get() + 1);
        if self.draws_off_board(n, renderer.as_deref_mut()) { None } else { self.drawn(n, Some(n), renderer) }
    }

    /// `b`, the bounds of `n` without its brush art, grown to it.
    fn grown(self, b: Option<Rect>, n: &Node) -> Option<Rect> {
        craft_geom::union_opt(b, self.brush_art(n))
    }

    /// The brush art that `clip` paints as a clipping object.
    fn clip_brush_art(self, clip: &Node) -> Option<Rect> {
        self.brushes.and_then(|b| fx::clip_brush_art_bounds(clip, |part| b.of(part)))
    }

    /// [`piece_bounds`] of `c`, whose contours' brush art has the random values it has in the whole
    /// path. `measure` measures the brush art of each part once.
    fn piece_bounds(self, c: &Node, keep: &mut dyn FnMut(Rect) -> Option<Rect>, measure: &mut dyn FnMut(&Node) -> Option<Rect>) -> Option<Rect> {
        let parts = contour_parts(c);
        let brushes = self.brushes.filter(|_| parts.len() > 1);
        if let Some(brushes) = brushes {
            (brushes.contours)(Some(c));
        }
        let b = part_bounds(c, &parts, keep, measure);
        if let Some(brushes) = brushes {
            (brushes.contours)(None);
        }
        b
    }
}

/// Do `a` and `b` share any area? Boxes that only touch do not.
fn overlaps(a: Rect, b: Rect) -> bool {
    a.x0 < b.x1 && a.x1 > b.x0 && a.y0 < b.y1 && a.y1 > b.y0
}

impl crate::Renderer {
    /// [`art_bounds_on`], its 3D art measured as this renderer draws and keeps it
    /// (`Renderer::bounds_of`): a pass over each artboard builds each solid once. The painted
    /// objects' bounds in a layer's evaluated Pathfinder and geometry art, and the objects' brush art
    /// bounds, are also kept for the pass. What it keeps is measured with the document's symbol boxes
    /// and brushes as it first measured them, and found by the objects' addresses: give each document
    /// its own renderer. Kept bounds are measured again when placed files are read or let go, fonts
    /// change, plug-ins change, or stroke trimming changes.
    pub fn art_bounds_on(&mut self, doc: &Document, rect: Rect) -> Option<Rect> {
        self.check_outside(doc);
        art_bounds_on_with(doc, rect, Some(self))
    }

    /// [`Self::art_bounds_on`] of each of `rects`. The objects in a layer are measured once for all of them.
    pub fn art_bounds_on_each(&mut self, doc: &Document, rects: &[Rect]) -> Vec<Option<Rect>> {
        self.pass_layers = (rects.len() > 1).then(crate::PtrMap::default);
        let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
        let drawn = doc.with_open_fills_hidden();
        let on = |rect: &Rect| {
            self.check_outside(doc);
            crate::brush_fx::without_points(|| art_on(&drawn, *rect, Some(&mut *self), false))
        };
        let found = rects.iter().map(on).collect();
        self.pass_layers = None;
        found
    }

    /// Drops the kept bounds that a change outside `doc` makes stale.
    fn check_outside(&mut self, doc: &Document) {
        self.check_reads_and_fonts();
        self.check_trim_lobes();
        if crate::effects::plugin_revision() != self.plugin_revision {
            self.check_plugins(doc);
        }
    }
}

/// [`art_bounds_on`] through `renderer`.
fn art_bounds_on_with(doc: &Document, rect: Rect, renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
    let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
    let drawn = doc.with_open_fills_hidden();
    crate::brush_fx::without_points(|| art_on(&drawn, rect, renderer, false))
}

/// The bounds of the art on `rect` in `doc`, whose open fills are hidden ([`Document::with_open_fills_hidden`]).
/// With `first`, brush art is made only until an object on `rect` is found, so only whether the result is
/// `None` counts, and the renderer keeps bounds that may lack brush art.
fn art_on(doc: &Document, rect: Rect, mut renderer: Option<&mut crate::Renderer>, first: bool) -> Option<Rect> {
    // Art flush with an edge from outside can overlap it by a rounding error (#1295).
    let rect = rect.inflate(-1e-6, -1e-6);
    /// The bounds of a piece whole when `keep` keeps any of its painted `boxes`.
    fn keep_piece(boxes: &[Rect], keep: &mut dyn FnMut(Rect) -> Option<Rect>) -> Option<Rect> {
        if boxes.iter().any(|&b| keep(b).is_some()) { boxes.iter().copied().reduce(|a, b| a.union(b)) } else { None }
    }
    fn is_placement(n: &Node, parent: vectorcraft_doc::NodeId) -> bool {
        // Generated placement groups carry their container's or copied object's ID and paint only their children.
        matches!(n.kind, NodeKind::Group { clip: false, .. })
            && n.id == parent
            && !n.appearance.effects.iter().any(|e| e.visible)
            && !n.appearance.items.iter().any(crate::effects::draws)
    }
    /// Is layer `n` tested by the objects of its evaluated art: does it have a Pathfinder effect, and
    /// with it a geometry effect or, when it clips, any other effect? A clipping layer that clips what
    /// its Pathfinder effect leaves ([`crate::effects::clips_result`]) needs no other effect.
    fn tests_evaluated_art(n: &Node) -> bool {
        let clips = n.clips();
        let tests = |id: &str| if clips { !crate::effects::is_pathfinder(id) } else { crate::effects::is_geometry(id) };
        crate::effects::clips_result(n) || crate::effects::has_pathfinder(n) && n.appearance.effects.iter().any(|e| e.visible && tests(&e.id))
    }
    /// Does an effect around the whole art of `n`, a layer or a copy of one, draw across or around
    /// that art: Crop Marks, Radial Blur, an SVG filter with a filter to draw, or an unclipped white
    /// Rasterize image? For a clipping layer and its copies, any other Rasterize or pixel filter
    /// counts too.
    fn draws_around_whole(n: &Node, clips: bool) -> bool {
        use crate::effects::{CROP_MARKS, PixelFx, RasterFx, SVG_FILTER};

        let whole = |fx: &RasterFx| match fx {
            RasterFx::Rasterize(r) => r.white && !r.clipping_mask,
            RasterFx::Pixel(filter) => matches!(filter, PixelFx::Svg(_) | PixelFx::RadialBlur { .. }),
            _ => false,
        };
        // The drawn raster stack tells whether an SVG filter effect draws.
        let other = |id: &str| {
            id != SVG_FILTER
                && !crate::effects::is_pathfinder(id)
                && !crate::effects::is_geometry(id)
                && !crate::effects::is_adjustment(id)
                && !fx::paints_near_each_object(id)
        };
        let around = crate::effects::outer_effects(n);
        fx::drawn_raster_effects(around, n.id.0).iter().any(whole)
            || around.iter().any(|e| e.visible && (e.id == CROP_MARKS || (clips && other(&e.id))))
    }
    /// Is `n` a copy that the Transform effect of layer `layer` made, in the layer's evaluated art,
    /// with the raster effects listed before that effect (`carried`)? The copies of a clipping layer
    /// that its Pathfinder effect leaves clipping clip too.
    fn is_carrying_copy(n: &Node, layer: vectorcraft_doc::NodeId, carried: bool) -> bool {
        carried && matches!(n.kind, NodeKind::Group { .. }) && n.id == layer && !n.appearance.items.iter().any(crate::effects::draws)
    }
    /// Bounds of an evaluated object's painting contents: containers with paint of their own are
    /// measured whole, and unpainted result pieces are left out.
    fn painting_bounds(m: Measures, c: &Arc<Node>) -> Option<Rect> {
        if !c.visible || c.is_guide() || !crate::bounds::result_piece_paints(c) {
            return None;
        }
        match &c.kind {
            NodeKind::Layer { template: true, .. } => None,
            NodeKind::Group { .. } | NodeKind::Layer { .. } if c.appearance.items.iter().any(crate::effects::draws) => m.drawn(c, Some(c), None),
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } if !fx::has_object_fx(c) => {
                children.iter().skip(usize::from(c.extras().shaper.is_some())).fold(None, |acc, c| craft_geom::union_opt(acc, painting_bounds(m, c)))
            }
            _ => m.drawn(c, Some(c), None),
        }
    }
    #[derive(Default)]
    struct MemberLookup {
        members: Arc<[Arc<Node>]>,
        retained: std::collections::HashSet<*const Node>,
        copies: bool,
        /// Each copy carries the raster effects listed before the Transform effect of the source, the
        /// layer being measured. The copies of a layer in it are measured with their effects.
        carried: bool,
        /// Shared by the layer being measured and the copies in it.
        budget: fx::SideBudget,
    }
    type Members = std::collections::HashMap<*const Node, Rc<MemberLookup>>;
    // Clipping art needs no member lookup; other art shares one lookup across all placements of each source.
    // `measured`: `source` is the layer being measured, not a layer in it.
    fn evaluated_members(symbols: &SymbolBoxes, art: &Node, source: &Node, measured: bool, cache: &mut Members) -> Rc<MemberLookup> {
        if art.clips() {
            return Rc::new(MemberLookup::default());
        }
        cache
            .entry(std::ptr::from_ref(source))
            .or_insert_with(|| {
                let members = crate::bounds::container_result_members(symbols.document(), source)
                    .unwrap_or_else(|| source.children().cloned().unwrap_or_default())
                    .into();
                let retained = source.children().into_iter().flatten().map(Arc::as_ptr).collect();
                let copies = crate::effects::geometry_makes_copies(&source.appearance.effects);
                let carried = measured && crate::effects::outer_effects(source).len() < source.appearance.effects.len();
                Rc::new(MemberLookup { members, retained, copies, carried, budget: fx::SideBudget::default() })
            })
            .clone()
    }
    fn is_clip_placement(clip: &Node) -> bool {
        is_placement(clip, clip.id)
            && clip.children().is_some_and(|children| {
                children
                    .iter()
                    .filter(|c| c.visible)
                    .all(|c| c.id == clip.id && (matches!(c.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) || is_clip_placement(c)))
            })
    }
    fn clip_placement_bounds(m: Measures, clip: &Node, paints_strokes: bool, keep: &mut dyn FnMut(Rect) -> Option<Rect>) -> Option<Rect> {
        if let NodeKind::Group { children, clip: false } = &clip.kind
            && is_placement(clip, clip.id)
        {
            return children
                .iter()
                .filter(|c| c.visible)
                .fold(None, |acc, c| craft_geom::union_opt(acc, clip_placement_bounds(m, c, paints_strokes, keep)));
        }
        // The evaluated clipping object determines whether its placements paint strokes.
        let pieces = if paints_strokes { m } else { Measures { brushes: None, ..m } };
        pieces.piece_bounds(clip, keep, &mut |p| {
            if paints_strokes { m.grown(fx::plain_cull_bounds(m.symbols, p), p) } else { p.geometric_bounds_with(m.symbols) }
        })
    }
    fn on_members(
        m: Measures,
        art: &Node,
        source: &Node,
        members: &[Arc<Node>],
        lookup: &MemberLookup,
        cache: &mut Members,
        keep_boxes: &mut dyn FnMut(&[Rect]) -> Option<Rect>,
    ) -> Option<Rect> {
        let symbols = m.symbols;
        if art.clips() {
            let keep = &mut |b| keep_boxes(&[b]);
            let clip = art.clipping_path();
            // The clipping object's stroke, a type frame's paint and their effects paint outside the
            // clip; a path's stroke without effects is already in each contour's bounds, and type's
            // contours are its glyphs.
            fn has_effects(c: &Node) -> bool {
                c.appearance.effects.iter().any(|e| e.visible)
                    || c.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible))
                    || c.children().into_iter().flatten().any(|c| c.visible && has_effects(c))
            }
            let paint = clip.map(|c| c.clip_paint()).unwrap_or_default();
            let stroke = paint.stroke.filter(|c| has_effects(c) || crate::node_checks::holds_type(c));
            let painted = [paint.background, stroke]
                .iter()
                .flatten()
                .fold(None, |acc, c| craft_geom::union_opt(acc, fx::export_cull_bounds(symbols, c).and_then(&mut *keep)));
            // Art that clips draws only inside its clipping path: each contour of that path is tested on its own.
            let contours = match clip {
                Some(clip) if matches!(clip.kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) && !crate::effects::needs_bake(clip) => {
                    m.piece_bounds(clip, keep, &mut |p| m.grown(fx::plain_cull_bounds(symbols, p), p))
                }
                // A copied result path's placement group keeps the evaluated clip's ID; an authored group keeps its clip-aware measure.
                Some(clip) if is_clip_placement(clip) && !crate::effects::needs_bake(clip) => {
                    clip_placement_bounds(m, clip, clip.clip_paint().stroke.is_some(), keep)
                }
                Some(clip) => {
                    let mask = crate::effects::clip_outline(clip).map(|(outline, rule)| {
                        let mut mask = Node::path(clip.id, craft_geom::PathData::from_bezpath(&outline), Default::default());
                        if let NodeKind::Path { rule: fill_rule, .. } = &mut mask.kind {
                            *fill_rule = rule;
                        }
                        mask
                    });
                    match m.clip_brush_art(clip) {
                        // The brush art is measured for the whole clip, so the region is too.
                        Some(art) => keep(mask.and_then(|mask| mask.geometric_bounds_with(symbols)).map_or(art, |region| region.union(art))),
                        None => mask.and_then(|mask| piece_bounds(&mask, keep, &mut |p| p.geometric_bounds_with(symbols))),
                    }
                }
                None => None,
            };
            return craft_geom::union_opt(contours, painted);
        }
        let mut remaining = members;
        art.children().into_iter().flatten().fold(None, |acc, c| {
            // Geometry keeps result members in order, including pieces that share a source ID.
            // Each placement starts that sequence again. A member and its traps share an ID, so
            // pointer identity before geometry tells which objects stayed whole.
            let carrying = is_carrying_copy(c, source.id, lookup.carried);
            if carrying || is_placement(c, art.id) {
                let bounds = if !lookup.copies || (carrying && draws_around_whole(c, source.clips())) {
                    m.drawn(c, None, None).and_then(|b| keep_boxes(&[b]))
                } else {
                    // Effects near each piece reach past that piece within its copy.
                    let reach = fx::reach_on_sides(symbols, c);
                    let budget = &lookup.budget;
                    let bounds = on_members(m, c, source, members, lookup, cache, &mut |boxes| keep_boxes(&reach.of(boxes, budget)));
                    reach.filled(budget).fold(bounds, |acc, boxes| craft_geom::union_opt(acc, keep_boxes(&boxes)))
                };
                return craft_geom::union_opt(acc, bounds);
            }
            let member =
                if members.len() == 1 && art.id == members[0].id && matches!(members[0].kind, NodeKind::Path { .. } | NodeKind::Compound { .. }) {
                    members.first()
                } else if c.id == source.id && matches!(source.kind, NodeKind::Layer { .. }) {
                    // A layer's generated paint carries the layer's ID, never a member's ID.
                    None
                } else {
                    remaining.iter().position(|m| m.id == c.id).map(|i| {
                        let member = &remaining[i];
                        remaining = &remaining[i + 1..];
                        member
                    })
                };
            if !crate::bounds::result_piece_paints(c) {
                return acc;
            }
            let keep = &mut |b| keep_boxes(&[b]);
            // Only a copying layer splits a path's same-ID group into placements. Without copies,
            // the group holds one object's appearance rows and is measured whole.
            if let Some(member) = member
                && matches!(member.kind, NodeKind::Path { .. } | NodeKind::Compound { .. })
                && is_placement(c, member.id)
            {
                let bounds = if lookup.copies {
                    on_members(m, c, source, std::slice::from_ref(member), lookup, cache, keep_boxes)
                } else {
                    m.drawn(c, None, None).and_then(&mut *keep)
                };
                return craft_geom::union_opt(acc, bounds);
            }
            let bounds = match &c.kind {
                NodeKind::Layer { template: true, .. } => None,
                NodeKind::Layer { .. } if !c.visible => None,
                NodeKind::Layer { .. }
                    if c.appearance.items.iter().any(crate::effects::draws)
                        || c.appearance.effects.iter().any(|e| e.visible && !crate::effects::is_geometry_only(&e.id)) =>
                {
                    m.drawn(c, Some(c), None).and_then(&mut *keep)
                }
                NodeKind::Layer { clip: false, .. } => {
                    let source = member.map_or(c.as_ref(), |m| m.as_ref());
                    let members = evaluated_members(symbols, c, source, false, cache);
                    on_members(m, c, source, &members.members, &members, cache, keep_boxes)
                }
                NodeKind::Group { .. } if c.appearance.items.iter().any(crate::effects::draws) => m.drawn(c, Some(c), None).and_then(&mut *keep),
                NodeKind::Path { .. } | NodeKind::Compound { .. } if member.is_some_and(|m| lookup.retained.contains(&Arc::as_ptr(m))) => {
                    m.drawn(c, None, None).and_then(&mut *keep)
                }
                NodeKind::Path { .. } | NodeKind::Compound { .. } => m.piece_bounds(c, keep, &mut |p| m.drawn(p, None, None)),
                NodeKind::Group { clip: false, .. } if !fx::has_object_fx(c) => painting_bounds(m, c).and_then(&mut *keep),
                _ => on(m, c, keep, None),
            };
            craft_geom::union_opt(acc, bounds)
        })
    }
    /// The painted boxes of each piece in `art`, the evaluated art of layer `n`.
    fn evaluated_pieces(m: Measures, art: &Node, n: &Node) -> Arc<[Vec<Rect>]> {
        // The pieces are kept for the next artboards too.
        let m = Measures { board: None, ..m };
        let symbols = m.symbols;
        let mut pieces = Vec::new();
        let mut cache = Members::new();
        let members = evaluated_members(symbols, art, n, true, &mut cache);
        // The raster effects that no copy carries stay on the art and paint around all of it.
        let reach = fx::reach_on_sides(symbols, art);
        // Each painted object keeps its own bounds, inside placement groups and non-clipping layers too.
        let _ = on_members(m, art, n, &members.members, &members, &mut cache, &mut |boxes| {
            let boxes = reach.of(boxes, &members.budget);
            if !boxes.is_empty() {
                pieces.push(members.budget.keep(boxes));
            }
            None
        });
        pieces.extend(reach.filled(&members.budget).map(|boxes| members.budget.keep(boxes)));
        pieces.into()
    }
    fn on(mut m: Measures, n: &Arc<Node>, keep: &mut dyn FnMut(Rect) -> Option<Rect>, mut renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
        let symbols = m.symbols;
        // The objects of a fully transparent layer are measured without the brush art, as they are in `output_bounds`.
        if n.opacity <= 0.0 {
            m.brushes = None;
        }
        m.frames |= draws_by_frames(n);
        match &n.kind {
            NodeKind::Layer { template: false, clip, children, .. } if n.visible && (!*clip || tests_evaluated_art(n)) => {
                // Each painted object in the layer's evaluated art is tested where the layer draws it.
                if tests_evaluated_art(n) {
                    let key = Arc::as_ptr(n) as usize;
                    if let Some(r) = renderer.as_deref_mut()
                        && let Some((node, pieces, taken)) = r.pass_pieces.get(&key)
                        && Arc::ptr_eq(node, n)
                        && m.take_again(*taken)
                    {
                        return pieces.iter().filter_map(|boxes| keep_piece(boxes, keep)).reduce(|a, b| a.union(b));
                    }
                    // Such effects can draw between the pieces and around an empty result.
                    if draws_around_whole(n, *clip) {
                        let (bounds, taken) = m.taken(|| m.drawn(n, Some(n), renderer.as_deref_mut()));
                        if let Some(r) = renderer {
                            let pieces: Arc<[Vec<Rect>]> = bounds.into_iter().map(|b| vec![b]).collect();
                            r.pass_pieces.insert(key, (n.clone(), pieces, taken));
                        }
                        return bounds.and_then(keep);
                    }
                    let doc = symbols.document();
                    let evaluate = || crate::effects::drawn_container(Some(doc), n);
                    let (art, solids) = crate::effects::counting_three_d_members(|| crate::effects::measuring_three_d_members(evaluate));
                    if let Some(r) = renderer.as_deref_mut() {
                        r.stats.three_d_built += solids;
                    }
                    if let Some(art) = art {
                        let art = crate::effects::without_carried_marks(&art);
                        let (pieces, taken) = m.taken(|| evaluated_pieces(m, &art, n));
                        let bounds = pieces.iter().filter_map(|boxes| keep_piece(boxes, keep)).reduce(|a, b| a.union(b));
                        if let Some(r) = renderer {
                            r.pass_pieces.insert(key, (n.clone(), pieces, taken));
                        }
                        return bounds;
                    }
                }
                if *clip {
                    return m.drawn(n, Some(n), renderer).and_then(keep);
                }
                let items = match renderer.as_deref_mut() {
                    _ if !crate::effects::has_pathfinder(n) => None,
                    Some(r) => Some(r.live_expanded(symbols, n, true)),
                    None => crate::bounds::container_result_members(symbols.document(), n).map(Arc::new),
                };
                let Some(items) = items else {
                    return on_layer(m, n, keep, renderer);
                };
                // Only the members the Pathfinder result keeps draw their brush art.
                let kept: HashSet<*const Node> = items.iter().map(Arc::as_ptr).collect();
                let members = children.iter().fold(None, |acc, c| {
                    let m = Measures { brushes: m.brushes.filter(|_| kept.contains(&Arc::as_ptr(c))), ..m };
                    craft_geom::union_opt(acc, on(m, c, keep, renderer.as_deref_mut()))
                });
                // Each Pathfinder piece is tested against `rect` on its own, as the members are.
                let mut measure = |p: &Node| {
                    let b = if fx::export_measures_paint(symbols, p) { fx::export_cull_bounds(symbols, p) } else { fx::cull_bounds(symbols, p) };
                    m.grown(b, p)
                };
                crate::bounds::container_result_pieces(n, &items)
                    .filter(|c| crate::bounds::result_piece_paints(c))
                    .fold(members, |acc, c| craft_geom::union_opt(acc, m.piece_bounds(c, keep, &mut measure)))
            }
            // The clip region and each object a clipping layer's Pathfinder result draws are tested
            // against `rect` on their own, measured as `drawn_bounds_as` measures the layer.
            NodeKind::Layer { template: false, clip: true, .. } if n.visible && crate::effects::has_pathfinder(n) && !fx::has_object_fx(n) => {
                let items = match renderer.as_deref_mut() {
                    Some(r) => r.live_expanded(symbols, n, true),
                    None => match crate::bounds::container_result_members(symbols.document(), n) {
                        Some(items) => Arc::new(items),
                        None => return m.drawn(n, Some(n), None).and_then(keep),
                    },
                };
                let retained: std::collections::HashSet<*const Node> = n.children().into_iter().flatten().map(Arc::as_ptr).collect();
                // Reuse the contour-aware clip measure even when no result piece paints. A mask that the
                // result keeps draws its brush art as a piece.
                let plain = Measures { brushes: None, ..m };
                let shown = on_members(plain, n, n, &[], &MemberLookup::default(), &mut Members::new(), &mut |boxes| keep_piece(boxes, keep));
                let mask = n.clipping_path();
                crate::bounds::container_result_pieces(n, &items).filter(|c| crate::bounds::result_piece_paints(c)).fold(shown, |acc, c| {
                    // Retained masks keep their contour measure and their painted effects and descendants.
                    // Other retained artwork is still measured as one object.
                    let raster = |e: &vectorcraft_doc::Effect| e.visible && !crate::effects::is_geometry_only(&e.id);
                    let paints_effects =
                        c.appearance.effects.iter().any(raster) || c.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(raster));
                    // Container paint includes descendant strokes and effects even when its own
                    // appearance is empty. As for other retained containers, omit blank descendants.
                    let whole = paints_effects || matches!(c.kind, NodeKind::Group { .. } | NodeKind::Layer { .. });
                    let kept_mask = mask.is_some_and(|mask| Arc::ptr_eq(mask, c));
                    // A mask that draws brush art is measured as a piece, which holds that art.
                    let b = if kept_mask && (whole || m.brush_art(c).is_none()) {
                        let contours = crate::effects::clip_outline(c).and_then(|(outline, _)| {
                            let mask = Node::path(c.id, craft_geom::PathData::from_bezpath(&outline), Default::default());
                            let stroke = c.appearance.outset();
                            piece_bounds(&mask, keep, &mut |p| p.geometric_bounds_with(symbols).map(|b| b.inflate(stroke, stroke)))
                        });
                        let painted = if whole {
                            let painted = crate::bounds::painted_result_held(symbols.document(), c, renderer.as_deref_mut());
                            m.drawn(&painted, Some(&painted), renderer.as_deref_mut()).and_then(&mut *keep)
                        } else {
                            None
                        };
                        craft_geom::union_opt(contours, painted)
                    } else if !kept_mask && retained.contains(&Arc::as_ptr(c)) {
                        let painted = crate::bounds::painted_result_held(symbols.document(), c, renderer.as_deref_mut());
                        m.drawn(&painted, Some(&painted), renderer.as_deref_mut()).and_then(&mut *keep)
                    } else {
                        m.piece_bounds(c, keep, &mut |p| m.grown(fx::export_cull_bounds(symbols, p), p))
                    };
                    craft_geom::union_opt(acc, b)
                })
            }
            _ => m.drawn_on_board(n, renderer).and_then(keep),
        }
    }
    /// [`on`] of everything in `n`, a layer that draws its objects as they are. In a pass over several artboards
    /// the renderer keeps the objects' bounds for the next ones ([`LayerBoxes`]).
    fn on_layer(m: Measures, n: &Arc<Node>, keep: &mut dyn FnMut(Rect) -> Option<Rect>, mut renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
        let children = || n.children().into_iter().flatten();
        let board = m.board.filter(|_| renderer.as_deref().is_some_and(|r| r.pass_layers.is_some()));
        let Some((board, r)) = board.zip(renderer.as_deref_mut()) else {
            return children().fold(None, |acc, c| craft_geom::union_opt(acc, on(m, c, keep, renderer.as_deref_mut())));
        };
        let key = Arc::as_ptr(n) as usize;
        let stands = |k: &&Arc<LayerBoxes>| Arc::ptr_eq(&k.layer, n) && k.brushes == m.brushes.is_some() && k.frames == m.frames;
        if let Some(kept) = r.pass_layers.as_ref().and_then(|layers| layers.get(&key)).filter(stands).cloned() {
            let near = kept.boxes.meeting(board).filter_map(|(b, ())| keep(*b)).reduce(|a, b| a.union(b));
            let others = kept.others.iter().filter_map(|i| n.children()?.get(*i));
            return others.fold(near, |acc, c| craft_geom::union_opt(acc, on(m, c, keep, Some(&mut *r))));
        }
        let (mut found, mut boxes, mut others) = (None, vec![], vec![]);
        for (i, c) in children().enumerate() {
            let b = if matches!(c.kind, NodeKind::Layer { .. }) || fx::brush_room_holds(m.symbols, c) {
                others.push(i);
                on(m, c, keep, Some(&mut *r))
            } else {
                let (b, (live, brushes)) = m.taken(|| on(m, c, &mut Some, Some(&mut *r)));
                if !live.took_nothing() || brushes.is_some_and(|b| !b.took_nothing()) || b.is_some_and(|b| !b.is_finite()) {
                    others.push(i);
                } else if let Some(b) = b {
                    boxes.push((b, ()));
                }
                b.and_then(&mut *keep)
            };
            found = craft_geom::union_opt(found, b);
        }
        // Once the first object on an artboard is found, no other artboard is measured.
        let done = m.brushes.is_some_and(|b| b.done.get());
        if let Some(layers) = r.pass_layers.as_mut().filter(|_| !done) {
            let entry = LayerBoxes { layer: n.clone(), brushes: m.brushes.is_some(), frames: m.frames, boxes: Boxes::new(boxes), others };
            layers.insert(key, Arc::new(entry));
        }
        found
    }
    let symbols = doc.symbol_boxes();
    let done = Cell::new(false);
    let mut keep = |b: Rect| {
        let on = overlaps(b, rect);
        done.set(done.get() || (first && on));
        on.then_some(b)
    };
    let kept = RefCell::new(renderer.as_deref_mut().map(|r| std::mem::take(&mut r.pass_brushes)).unwrap_or_default());
    // The layers count as one measurement, as in `output_bounds`.
    let layers = || {
        fx::with_brush_art_bounds(&symbols, |measure, contours, work| {
            let brushes = BrushArt { measure, contours, kept: &kept, left: work.left, done: &done };
            let measures = Measures { symbols: &symbols, brushes: Some(&brushes), board: Some(rect), frames: false };
            doc.layers.iter().fold(None, |acc, l| craft_geom::union_opt(acc, on(measures, l, &mut keep, renderer.as_deref_mut())))
        })
    };
    let bounds = fx::sharing_live_brushes(layers);
    if let Some(r) = renderer {
        r.pass_brushes = kept.into_inner();
    }
    bounds
}

/// Bounds of the parts of `c`, an object in a Pathfinder effect's result, that `keep` keeps, each part
/// measured by `measure`: each contour of a path or compound path without effects is a part of its
/// own, and any other object is one part.
fn piece_bounds(c: &Node, keep: &mut dyn FnMut(Rect) -> Option<Rect>, measure: &mut dyn FnMut(&Node) -> Option<Rect>) -> Option<Rect> {
    part_bounds(c, &contour_parts(c), keep, measure)
}

/// [`piece_bounds`] of `c` with its [`contour_parts`].
fn part_bounds(c: &Node, parts: &[Node], keep: &mut dyn FnMut(Rect) -> Option<Rect>, measure: &mut dyn FnMut(&Node) -> Option<Rect>) -> Option<Rect> {
    if parts.len() < 2 {
        return measure(c).and_then(keep);
    }
    parts.iter().fold(None, |acc, p| craft_geom::union_opt(acc, measure(p).and_then(&mut *keep)))
}

/// The contours of `c`, a path or compound path without effects, each as an object of its own. Empty
/// for any other object and for a path with one contour.
fn contour_parts(c: &Node) -> Vec<Node> {
    fn with_kind(n: &Node, kind: NodeKind) -> Node {
        Node {
            id: n.id,
            name: n.name.clone(),
            visible: n.visible,
            locked: n.locked,
            opacity: n.opacity,
            blend: n.blend,
            isolate: n.isolate,
            knockout: n.knockout,
            knockout_shape: n.knockout_shape,
            appearance: n.appearance.clone(),
            kind,
            bbox_angle: n.bbox_angle,
            extras: n.extras.clone(),
        }
    }
    fn contour(path: &Node, sp: &craft_geom::SubPath) -> Option<Node> {
        let NodeKind::Path { rule, clipping, guide, .. } = &path.kind else { return None };
        Some(with_kind(
            path,
            NodeKind::Path { path: craft_geom::PathData::single(sp.clone()), rule: *rule, live: None, clipping: *clipping, guide: *guide },
        ))
    }
    let has_effects =
        c.appearance.effects.iter().any(|e| e.visible) || c.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible));
    match &c.kind {
        _ if has_effects => vec![],
        NodeKind::Path { path, .. } if path.subpaths.len() > 1 => path.subpaths.iter().filter_map(|sp| contour(c, sp)).collect(),
        NodeKind::Compound { children, rule } if children.iter().all(|p| p.path_data().is_some()) => children
            .iter()
            .flat_map(|p| p.path_data().into_iter().flat_map(|d| &d.subpaths).map(move |sp| (p, sp)))
            .filter_map(|(p, sp)| contour(p, sp).map(|part| with_kind(c, NodeKind::Compound { children: vec![Arc::new(part)], rule: *rule })))
            .collect(),
        _ => vec![],
    }
}

/// Bounds of what an export draws of object `n` ([`art_bounds`]): `None` when `n` is hidden, a
/// guide or a template layer. The hidden objects, guides and template layers in it are left out,
/// except in a group or layer with effects of its own that keep all its members (`without_undrawn`
/// lists them). A clip group, clipping layer or symbol instance that draws nothing adds no bounds, unless
/// a group or layer around it draws by its frame (`draws_by_frames`). Other symbol instances are measured
/// by their art in `symbols`.
pub fn drawn_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    let _brushes = vectorcraft_doc::placed_document::BrushOwners::name();
    fx::sharing_live_brushes(|| drawn_bounds_as(symbols, n, None, None, true, false))
}

/// [`drawn_bounds`] of `n` with type measured by its layout box, with room for the miters of its
/// strokes, with room for the brush art in live objects, and with the frames of clips and symbol
/// instances that draw nothing: the frame of a placed file. A placed file keeps the size it had when it was placed, and
/// its art is scaled from this frame to that size each time it is read.
pub fn drawn_layout_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    drawn_bounds_as(symbols, n, None, None, false, true)
}

/// [`drawn_bounds`] of `n` (`held`: `n` as held in its document, which `renderer` keeps what it
/// measures by). With `letters`, type is measured by its letters and the brush art in live objects by
/// what it paints, or else both with the room culling leaves. With `frames`, a clip or symbol
/// instance that draws nothing ([`is_empty_clip`], [`is_empty_instance`]) counts by its frame.
fn drawn_bounds_as(
    symbols: &SymbolBoxes,
    n: &Node,
    held: Option<&Arc<Node>>,
    mut renderer: Option<&mut crate::Renderer>,
    letters: bool,
    frames: bool,
) -> Option<Rect> {
    let piece = |c: &Node| if letters { fx::export_cull_bounds(symbols, c) } else { fx::effect_cull_bounds(symbols, c) };
    let clip = || if letters { fx::export_clip_bounds(symbols, n) } else { fx::plain_cull_bounds(symbols, n) };
    if !n.visible {
        return None;
    }
    match &n.kind {
        NodeKind::Layer { template: true, .. } | NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => None,
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } if !fx::has_object_fx(n) => {
            let members = children
                .iter()
                .skip(usize::from(n.extras().shaper.is_some()))
                .fold(None, |acc, c| craft_geom::union_opt(acc, drawn_bounds_as(symbols, c, Some(c), renderer.as_deref_mut(), letters, frames)));
            // A Pathfinder result can draw past the visible members.
            if crate::effects::has_pathfinder(n) {
                let items = match (renderer.as_deref_mut(), held) {
                    (Some(r), Some(a)) => r.live_expanded(symbols, a, true),
                    _ => match crate::bounds::container_result_members(symbols.document(), n) {
                        Some(items) => Arc::new(items),
                        None => return members,
                    },
                };
                crate::bounds::container_result_pieces(n, &items)
                    .filter(|c| crate::bounds::result_piece_paints(c))
                    .fold(members, |acc, c| craft_geom::union_opt(acc, piece(&crate::bounds::painted_result_art(symbols.document(), c))))
            } else {
                members
            }
        }
        NodeKind::Layer { clip: true, .. } | NodeKind::Group { clip: true, .. } if !frames && is_empty_clip(n) => None,
        NodeKind::SymbolInstance { .. } if !frames && is_empty_instance(symbols, n) => None,
        NodeKind::Layer { clip: true, .. } if crate::effects::has_pathfinder(n) && !fx::has_object_fx(n) => {
            let items = match (renderer.as_deref_mut(), held) {
                (Some(r), Some(a)) => r.live_expanded(symbols, a, true),
                _ => match crate::bounds::container_result_members(symbols.document(), n) {
                    Some(items) => Arc::new(items),
                    None => return clip(),
                },
            };
            crate::bounds::clipping_result_bounds_with(symbols, n, &items, clip(), |c| {
                let painted = crate::bounds::painted_result_held(symbols.document(), c, renderer.as_deref_mut());
                drawn_bounds_as(symbols, &painted, Some(&painted), renderer.as_deref_mut(), letters, frames)
            })
        }
        _ => {
            let kept = without_undrawn(symbols, n, frames);
            // The renderer keeps the room it leaves for type and for the brush art in live objects to
            // cull by. An export's box ends where the letters and their strokes do, and that brush art.
            let letters = letters && fx::export_measures_paint(symbols, kept.as_ref().unwrap_or(n));
            let measure = |kept: Option<&Node>, held: Option<&Arc<Node>>, renderer: Option<&mut crate::Renderer>| match kept.unwrap_or(n) {
                drawn if letters => fx::keeping_brush_art_for(n, drawn, || fx::export_cull_bounds(symbols, drawn)),
                drawn => crate::bounds::effect_bounds_with(symbols, drawn, held.filter(|_| kept.is_none()), renderer),
            };
            // A new object, type and brushed live art, measured once a pass by the object held in the
            // document.
            if let (Some(a), Some(r)) = (held, renderer.as_deref_mut())
                && (letters || kept.is_some())
            {
                let key = Arc::as_ptr(a) as usize;
                if let Some((node, b, live)) = r.pass_bounds.get(&key)
                    && Arc::ptr_eq(node, a)
                    && live.take_again()
                {
                    return *b;
                }
                let (b, live) = fx::LiveBrushes::taken(|| measure(kept.as_ref(), held, Some(&mut *r)));
                r.pass_bounds.insert(key, (a.clone(), b, live));
                return b;
            }
            measure(kept.as_ref(), held, renderer)
        }
    }
}

/// `n`, a group or layer that doesn't clip, without the hidden objects, guides and template layers
/// in it and in the groups and layers in it that don't clip, or `None` when it holds none of them
/// or is anything else. One whose own effects read them ([`fx::keeps_undrawn`]) keeps all its members.
/// Without `frames`, the clips and symbol instances that draw nothing ([`is_empty_clip`],
/// [`is_empty_instance`]) are left out too, except in a group or layer that draws by their frames
/// ([`draws_by_frames`]).
fn without_undrawn(symbols: &SymbolBoxes, n: &Node, frames: bool) -> Option<Node> {
    if keeps_undrawn(n) {
        return None;
    }
    let frames = frames || draws_by_frames(n);
    let undrawn = |c: &Node| !c.visible || c.is_guide() || c.is_template() || (!frames && (is_empty_clip(c) || is_empty_instance(symbols, c)));
    let mut changed = false;
    let kept: Vec<Arc<Node>> = n
        .children()?
        .iter()
        .filter_map(|c| {
            if undrawn(c) {
                changed = true;
                return None;
            }
            let part = without_undrawn(symbols, c, frames);
            changed |= part.is_some();
            Some(part.map_or_else(|| c.clone(), Arc::new))
        })
        .collect();
    if !changed {
        return None;
    }
    let mut out = n.clone();
    *out.children_mut()? = kept;
    Some(out)
}

/// Can the frame of a clip or symbol instance in `n` that draws nothing change what `n`, a group or layer, draws? It can when
/// `n` paints the shapes of its members, and when an effect of `n` draws by the box around them, as a
/// white Rasterize background does, or in their outlines, as an inner glow does. Drop shadows, outer
/// glows, feathers, Gaussian blurs, color adjustments and a transparent Rasterize background do not.
fn draws_by_frames(n: &Node) -> bool {
    use crate::effects::{RASTERIZE, is_adjustment, paints_without_art};

    let reads_frames = |e: &vectorcraft_doc::Effect| {
        e.visible
            && match e.id.as_str() {
                RASTERIZE => paints_without_art(e),
                "stylize.innerGlow" => true,
                id => !fx::paints_near_each_object(id) && !is_adjustment(id),
            }
    };
    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Layer { .. })
        && (n.appearance.paints_members() || n.appearance.effects.iter().any(reads_frames))
}

/// Is `n` a clip group or clipping layer that draws nothing ([`shows_nothing`])?
fn is_empty_clip(n: &Node) -> bool {
    n.clips() && shows_nothing(n)
}

/// Is `n` an instance that draws nothing, because the art of its symbol is a group or layer that shows
/// nothing ([`shows_nothing`]), as one clip group around hidden art does? An instance with overrides, which
/// can paint a clipping path in that art, or with a fill, a stroke or an effect of its own other than a color
/// adjustment is not. Neither is one of a symbol whose art is itself a template layer. An instance draws art
/// that is hidden itself, so that art is searched as if it were visible. The art of each symbol is searched
/// once for `symbols`.
fn is_empty_instance(symbols: &SymbolBoxes, n: &Node) -> bool {
    let NodeKind::SymbolInstance { symbol, .. } = &n.kind else { return false };
    let plain = n.extras().symbol_overrides.is_empty()
        && !n.appearance.paints_members()
        && !n.appearance.effects.iter().any(|e| e.visible && !crate::effects::is_adjustment(&e.id));
    let empty = |art: &Node| {
        matches!(art.kind, NodeKind::Group { .. } | NodeKind::Layer { template: false, .. })
            && if art.visible { shows_nothing(art) } else { shows_nothing(&Node { visible: true, ..art.clone() }) }
    };
    plain && fx::symbol_art_is(symbols, "empty art", symbol, empty)
}

/// Does group or layer `n` show no art apart from the frames of the clips in it
/// ([`Node::shows_exported_art`]), and does neither it nor a group or layer it draws have a visible effect
/// of its own other than a color adjustment? Such effects can draw around hidden art, as Crop Marks and a
/// white Rasterize background do.
fn shows_nothing(n: &Node) -> bool {
    fn has_effects(n: &Node) -> bool {
        let shown = n.visible && !n.is_guide() && !n.is_template();
        shown && (n.appearance.effects.iter().any(|e| e.visible && !crate::effects::is_adjustment(&e.id)) || holds_effects(n))
    }
    fn holds_effects(n: &Node) -> bool {
        let clip = n.clipping_path();
        n.drawn_children().filter(|c| clip.is_none_or(|clip| !Arc::ptr_eq(clip, c))).any(|c| has_effects(c))
    }
    !n.shows_exported_art() && !has_effects(n)
}

/// Whether `n` is measured with the hidden objects in it ([`without_undrawn`]).
fn keeps_undrawn(n: &Node) -> bool {
    fx::keeps_undrawn(n) || !matches!(n.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. })
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_bmp;
#[cfg(test)]
mod tests_jpeg;
#[cfg(test)]
mod tests_palette;
#[cfg(test)]
mod tests_psd;
#[cfg(test)]
mod tests_tga;
#[cfg(test)]
mod tests_tiff;
#[cfg(test)]
mod tests_type_bounds;
#[cfg(test)]
mod tests_web;
