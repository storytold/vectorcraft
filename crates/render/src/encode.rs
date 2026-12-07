//! Raster export: render a document region with [`RasterExportOptions`] (resolution, background,
//! anti-aliasing) and encode it as PNG ([`png`]: resolution in `pHYs`, Adam7 interlacing), JPEG
//! ([`jpeg`]: RGB, CMYK or grey, progressive, resolution and colour profile), lossless or lossy WebP, or
//! a palette image ([`quantize`]) as PNG-8 or [`gif`], [`tiff`] (RGB, CMYK or grey, LZW, either byte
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

use std::sync::Arc;

use vectorcraft_doc::{Document, Node, NodeKind, SymbolBoxes};
use vectorcraft_geom::Rect;

use crate::{AntiAlias, RenderOptions, Rendered, Renderer, fx};

/// A raster file format.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RasterFormat {
    Png,
    Jpeg,
    WebP,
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
        }
    }
}

impl RasterExportOptions {
    /// Pixels per point.
    pub fn scale(&self) -> f64 {
        self.ppi / 72.0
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
                jpeg::encode(&px, img.width, img.height, self.quality, Some(self.ppi), &self.jpeg)
            }
            RasterFormat::WebP => webp(img, (!self.webp_lossless).then_some(self.quality), self.webp_embed_icc),
            RasterFormat::Png8 | RasterFormat::Gif => {
                let ix = quantize::quantize(&img.to_straight(), img.width, img.height, &self.palette);
                match format {
                    RasterFormat::Gif => gif::encode(&ix, self.interlaced),
                    _ => png::encode_indexed(&ix, &png::PngOptions { ppi: Some(self.ppi), interlaced: self.interlaced }),
                }
            }
            RasterFormat::Tiff => tiff::encode(img, self.ppi, &self.tiff),
            RasterFormat::Bmp => bmp::encode(&img.to_straight(), img.width, img.height, self.ppi, &self.bmp, &self.palette),
            RasterFormat::Tga => tga::encode(&img.to_straight(), img.width, img.height, &self.tga),
            RasterFormat::Psd => psd::encode(img, self.ppi, &self.psd),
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
    /// Render `region` of `doc` (an artboard or any rect) as exported and encode it as `format`.
    /// Callers check the size first ([`crate::raster_size`]). A CMYK JPEG or TIFF is drawn as ink
    /// amounts ([`Renderer::render_region_inks`]); a PSD with its layers ([`psd::export`]).
    pub fn export_region(&mut self, doc: &Document, region: Rect, format: RasterFormat, opts: &RasterExportOptions) -> Result<Vec<u8>, String> {
        if format == RasterFormat::Psd {
            return psd::export(self, doc, region, opts);
        }
        if opts.cmyk(format) {
            let (w, h) = crate::region_pixels(region, opts.scale());
            let inks = self.render_region_inks(doc, region, opts.scale(), &opts.render_options(format));
            return match format {
                RasterFormat::Tiff => tiff::encode_samples(&inks, w, h, opts.ppi, &opts.tiff),
                _ => jpeg::encode(&inks, w, h, opts.quality, Some(opts.ppi), &opts.jpeg),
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
/// extended (`VP8X`) and holds the sRGB profile in an `ICCP` chunk.
pub(crate) fn webp(img: &Rendered, lossy_quality: Option<u8>, embed_icc: bool) -> Result<Vec<u8>, String> {
    let icc = if embed_icc {
        Some(vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::SRGB).map_err(|e| format!("WebP colour profile: {e}"))?.to_vec())
    } else {
        None
    };
    let src = craft_image_codecs::Image::from_raw(
        img.width,
        img.height,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        img.to_straight(),
    )
    .map_err(|e| format!("WebP encoding failed: {e}"))?
    .with_icc(icc);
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
/// without effects of its own by the art it shows. `None` when nothing would be drawn.
pub fn art_bounds(doc: &Document) -> Option<Rect> {
    let symbols = doc.symbol_boxes();
    doc.layers.iter().fold(None, |acc, l| vectorcraft_geom::union_opt(acc, drawn_bounds(&symbols, l)))
}

/// The first artboard (else the art, [`art_bounds`]) rendered with a transparent background, its
/// longer side `max_side` pixels: the picture of a native file's embedded preview, and of the
/// thumbnail `vectorcraft-cli thumbnail` writes for file managers. `None` when the document has
/// no artboard and no art, or the region can't be rendered at that size ([`crate::raster_size`]).
pub fn first_artboard(doc: &Document, max_side: u32) -> Option<Rendered> {
    let r = doc.artboards.first().map(|a| a.rect).or_else(|| art_bounds(doc))?;
    let scale = f64::from(max_side) / r.width().max(r.height());
    crate::raster_size(r, scale).ok()?;
    Some(Renderer::new().render_region(doc, r, scale, false))
}

/// [`first_artboard`] as a PNG.
pub fn first_artboard_png(doc: &Document, max_side: u32) -> Result<Option<Vec<u8>>, String> {
    first_artboard(doc, max_side).map(|img| img.to_png()).transpose()
}

/// Bounds of the art an export draws ([`art_bounds`]) that is on artboard rectangle `rect`: each
/// object of a layer or sublayer whose drawn bounds overlap `rect`, with all of its bounds; a group
/// or a clipping layer counts as one object, and so does each piece a layer's Pathfinder effect
/// makes. A layer with both a Pathfinder effect and a geometry effect is tested by the objects of
/// its evaluated art, where it draws them. A layer's own effects other than geometry and Pathfinder
/// effects are not measured. `None` when no object overlaps `rect`.
pub fn art_bounds_on(doc: &Document, rect: Rect) -> Option<Rect> {
    art_bounds_on_with(doc, rect, None)
}

impl crate::Renderer {
    /// [`art_bounds_on`], its 3D art measured as this renderer draws and keeps it
    /// (`Renderer::bounds_of`): a pass over each artboard builds each solid once. The painted
    /// objects' bounds in a layer's evaluated Pathfinder and geometry art are also kept for the
    /// pass. What it keeps is measured with the document's symbol boxes as it first measured them,
    /// and found by the objects' addresses: give each document its own renderer. Kept bounds are
    /// measured again when placed files are read or let go, fonts change, or plug-ins change.
    pub fn art_bounds_on(&mut self, doc: &Document, rect: Rect) -> Option<Rect> {
        self.check_reads_and_fonts();
        if crate::effects::plugin_revision() != self.plugin_revision {
            self.check_plugins(doc);
        }
        art_bounds_on_with(doc, rect, Some(self))
    }
}

fn art_bounds_on_with(doc: &Document, rect: Rect, mut renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
    // Art flush with an edge from outside can overlap it by a rounding error (#1295).
    let rect = rect.inflate(-1e-6, -1e-6);
    fn is_placement(n: &Node, parent: vectorcraft_doc::NodeId) -> bool {
        // Generated placement groups carry their direct parent's ID; authored groups stay one object.
        matches!(n.kind, NodeKind::Group { clip: false, .. }) && n.id == parent
    }
    /// Bounds of an evaluated object's painting contents: containers with paint of their own are
    /// measured whole, and unpainted result pieces are left out.
    fn painting_bounds(symbols: &SymbolBoxes, c: &Arc<Node>) -> Option<Rect> {
        if !c.visible || c.is_guide() || !crate::bounds::result_piece_paints(c) {
            return None;
        }
        match &c.kind {
            NodeKind::Layer { template: true, .. } => None,
            NodeKind::Group { .. } | NodeKind::Layer { .. } if c.appearance.items.iter().any(crate::effects::paints) => {
                drawn_bounds_with(symbols, c, Some(c), None)
            }
            NodeKind::Group { children, clip: false } | NodeKind::Layer { children, clip: false, .. } if !fx::has_object_fx(c) => children
                .iter()
                .skip(usize::from(c.extras().shaper.is_some()))
                .fold(None, |acc, c| vectorcraft_geom::union_opt(acc, painting_bounds(symbols, c))),
            _ => drawn_bounds_with(symbols, c, Some(c), None),
        }
    }
    fn on_pieces(symbols: &SymbolBoxes, art: &Node, keep: &mut dyn FnMut(Rect) -> Option<Rect>) -> Option<Rect> {
        art.children().into_iter().flatten().filter(|c| crate::bounds::result_piece_paints(c)).fold(None, |acc, c| {
            let bounds = match &c.kind {
                NodeKind::Layer { template: true, .. } => None,
                NodeKind::Layer { .. } if !c.visible => None,
                NodeKind::Layer { .. } if c.appearance.items.iter().any(crate::effects::paints) => on(symbols, c, keep, None),
                NodeKind::Layer { clip: false, .. } => on_pieces(symbols, c, keep),
                NodeKind::Group { .. } if c.appearance.items.iter().any(crate::effects::paints) => {
                    drawn_bounds_with(symbols, c, Some(c), None).and_then(&mut *keep)
                }
                _ if is_placement(c, art.id) => on_pieces(symbols, c, keep),
                NodeKind::Group { clip: false, .. } if !fx::has_object_fx(c) => painting_bounds(symbols, c).and_then(&mut *keep),
                _ => on(symbols, c, keep, None),
            };
            vectorcraft_geom::union_opt(acc, bounds)
        })
    }
    fn on(
        symbols: &SymbolBoxes,
        n: &Arc<Node>,
        keep: &mut dyn FnMut(Rect) -> Option<Rect>,
        mut renderer: Option<&mut crate::Renderer>,
    ) -> Option<Rect> {
        match &n.kind {
            NodeKind::Layer { template: false, clip: false, children, .. } if n.visible => {
                // Each painted object in the layer's evaluated art is tested where the layer draws it.
                if crate::effects::has_pathfinder(n) && crate::effects::has_geometry(&n.appearance.effects) {
                    let key = Arc::as_ptr(n) as usize;
                    if let Some(r) = renderer.as_deref_mut()
                        && let Some((node, pieces)) = r.pass_pieces.get(&key)
                        && Arc::ptr_eq(node, n)
                    {
                        return pieces.iter().fold(None, |acc, b| vectorcraft_geom::union_opt(acc, keep(*b)));
                    }
                    if let Some(art) = crate::effects::evaluate_container(Some(symbols.document()), n) {
                        if let Some(r) = renderer.as_deref_mut() {
                            let mut pieces = Vec::new();
                            // Each painted object keeps its own bounds, inside placement groups and non-clipping layers too.
                            let _ = on_pieces(symbols, &art, &mut |b| {
                                pieces.push(b);
                                None
                            });
                            let pieces: Arc<[Rect]> = pieces.into();
                            let bounds = pieces.iter().fold(None, |acc, b| vectorcraft_geom::union_opt(acc, keep(*b)));
                            r.pass_pieces.insert(key, (n.clone(), pieces));
                            return bounds;
                        }
                        return on_pieces(symbols, &art, keep);
                    }
                }
                let members = children.iter().fold(None, |acc, c| vectorcraft_geom::union_opt(acc, on(symbols, c, keep, renderer.as_deref_mut())));
                // Each Pathfinder piece is tested against `rect` on its own, as the members are.
                if !crate::effects::has_pathfinder(n) {
                    return members;
                }
                let items = match renderer {
                    Some(r) => r.live_expanded(symbols, n, true),
                    None => match crate::bounds::container_result_members(symbols.document(), n) {
                        Some(items) => Arc::new(items),
                        None => return members,
                    },
                };
                crate::bounds::container_result_pieces(n, &items).filter(|c| crate::bounds::result_piece_paints(c)).fold(members, |acc, c| {
                    let b = fx::cull_bounds(symbols, c).and_then(&mut *keep);
                    vectorcraft_geom::union_opt(acc, b)
                })
            }
            _ => drawn_bounds_with(symbols, n, Some(n), renderer).and_then(keep),
        }
    }
    let symbols = doc.symbol_boxes();
    let mut keep = |b: Rect| (b.x0 < rect.x1 && b.x1 > rect.x0 && b.y0 < rect.y1 && b.y1 > rect.y0).then_some(b);
    doc.layers.iter().fold(None, |acc, l| vectorcraft_geom::union_opt(acc, on(&symbols, l, &mut keep, renderer.as_deref_mut())))
}

/// Bounds of what an export draws of object `n` ([`art_bounds`]): `None` when `n` is hidden, a
/// guide or a template layer. The hidden objects, guides and template layers in it are left out,
/// except in a group or layer with effects of its own that keep all its members (`without_undrawn`
/// lists them). Symbol instances are measured by their art in `symbols`.
pub fn drawn_bounds(symbols: &SymbolBoxes, n: &Node) -> Option<Rect> {
    drawn_bounds_with(symbols, n, None, None)
}

/// [`drawn_bounds`] of `n` (`held`: `n` as held in its document, which `renderer` keeps what it
/// measures by).
fn drawn_bounds_with(symbols: &SymbolBoxes, n: &Node, held: Option<&Arc<Node>>, mut renderer: Option<&mut crate::Renderer>) -> Option<Rect> {
    if !n.visible {
        return None;
    }
    match &n.kind {
        NodeKind::Layer { template: true, .. } | NodeKind::Path { guide: true, .. } | NodeKind::RulerGuide { .. } => None,
        NodeKind::Layer { children, clip: false, .. } | NodeKind::Group { children, clip: false } if !fx::has_object_fx(n) => {
            let members = children
                .iter()
                .skip(usize::from(n.extras().shaper.is_some()))
                .fold(None, |acc, c| vectorcraft_geom::union_opt(acc, drawn_bounds_with(symbols, c, Some(c), renderer.as_deref_mut())));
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
                    .fold(members, |acc, c| vectorcraft_geom::union_opt(acc, fx::cull_bounds(symbols, c)))
            } else {
                members
            }
        }
        NodeKind::Layer { clip: true, .. } if crate::effects::has_pathfinder(n) && !fx::has_object_fx(n) => {
            let items = match (renderer.as_deref_mut(), held) {
                (Some(r), Some(a)) => r.live_expanded(symbols, a, true),
                _ => match crate::bounds::container_result_members(symbols.document(), n) {
                    Some(items) => Arc::new(items),
                    None => return fx::plain_cull_bounds(symbols, n),
                },
            };
            crate::bounds::clipping_result_bounds_with(symbols, n, &items, |c| drawn_bounds_with(symbols, c, Some(c), renderer.as_deref_mut()))
        }
        _ => match (without_undrawn(n), held, renderer) {
            // A new object, measured once a pass by the one it was made from.
            (Some(kept), Some(a), Some(r)) => {
                let key = Arc::as_ptr(a) as usize;
                if let Some((node, b)) = r.pass_bounds.get(&key)
                    && Arc::ptr_eq(node, a)
                {
                    return *b;
                }
                let b = crate::bounds::effect_bounds_with(symbols, &kept, None, Some(r));
                r.pass_bounds.insert(key, (a.clone(), b));
                b
            }
            (Some(kept), _, renderer) => crate::bounds::effect_bounds_with(symbols, &kept, None, renderer),
            (None, held, renderer) => crate::bounds::effect_bounds_with(symbols, n, held, renderer),
        },
    }
}

/// `n`, a group or layer that doesn't clip, without the hidden objects, guides and template layers
/// in it and in the groups and layers in it that don't clip, or `None` when it holds none of them
/// or is anything else. A Shaper group keeps all its members, and so does a group or layer with a
/// visible geometry, Pathfinder, Crop Marks or 3D effect, or with a visible effect on one of its
/// own visible fills or strokes.
fn without_undrawn(n: &Node) -> Option<Node> {
    use crate::effects;
    let keeps_all = n.extras().shaper.is_some()
        || effects::has_geometry(&n.appearance.effects)
        || effects::has_pathfinder(n)
        || effects::has_crop_marks(n)
        || effects::has_revolve(n)
        || effects::has_solid(n)
        || n.appearance.items.iter().any(|i| i.visible() && i.effects().iter().any(|e| e.visible));
    if keeps_all || !matches!(n.kind, NodeKind::Layer { clip: false, .. } | NodeKind::Group { clip: false, .. }) {
        return None;
    }
    let undrawn = |c: &Node| !c.visible || c.is_guide() || c.is_template();
    let mut changed = false;
    let kept: Vec<Arc<Node>> = n
        .children()?
        .iter()
        .filter_map(|c| {
            if undrawn(c) {
                changed = true;
                return None;
            }
            let part = without_undrawn(c);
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
mod tests_web;
