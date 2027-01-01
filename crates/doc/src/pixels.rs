//! Pixel access for embedded images: a stable content key and recolouring the pixels.

use std::collections::HashMap;
use std::io::Cursor;
use std::sync::Arc;

use vectorcraft_color::cms::ProfileKind;
use vectorcraft_color::{Color, cms};

use crate::ImageBlob;
use crate::cmyk::{Inks, TooLarge, extra_samples_tiff_inks};
use crate::raster_limit::raster_allowance;

/// The ink bytes of `c` when it is a CMYK color, each amount 0 to 1 rounded to 0 to 255; `None`
/// for other colors.
fn ink_bytes(c: &Color) -> Option<[u8; 4]> {
    let q = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    match *c {
        Color::Cmyk { c, m, y, k } => Some([q(c), q(m), q(y), q(k)]),
        _ => None,
    }
}

/// Bound the memo for noisy images whose pixels may all have distinct colors.
fn mapped<const N: usize, T: Copy>(memo: &mut HashMap<[u8; N], T>, input: [u8; N], f: impl FnOnce() -> T) -> T {
    const MAX_MEMO_COLORS: usize = 65_536;
    if memo.len() < MAX_MEMO_COLORS { *memo.entry(input).or_insert_with(f) } else { memo.get(&input).copied().unwrap_or_else(f) }
}

/// Flatten pixel data directly into bytes, without keeping a second copy to concatenate.
fn all_ink_bytes(inputs: impl Iterator<Item = Color>) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    for color in inputs {
        bytes.extend_from_slice(&ink_bytes(&color)?);
    }
    Some(bytes)
}

/// A box of an image to sample, in 0 to 1 units of its width and height (`None`: all of it), the
/// pixels to sample from it at most, and the pixel centres to take ([`ImageBlob::sample_pixels`]).
pub type PixelPick<'a> = (Option<[f64; 4]>, usize, &'a dyn Fn(f64, f64) -> bool);

/// An image's width, height, darkness and alpha, one byte a pixel each; the alpha is `None` when
/// every pixel is opaque ([`ImageBlob::darkness_and_alpha`]).
pub type DarknessAndAlpha = (u32, u32, Vec<u8>, Option<Vec<u8>>);

/// What [`ImageBlob::sample_object_srgb`] finds in the sampled area of an image object.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImageObjectSample {
    /// The straight RGBA average of the pixels there that are not fully transparent.
    Color([u8; 4]),
    /// Every pixel there is transparent, or the point is outside the image.
    Empty,
    /// The image can't be decoded.
    Unavailable,
}

/// The image can't be stored as a CMYK image ([`ImageBlob::convert_to_cmyk`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct NotCmyk;

/// Raw samples with the embedded ICC and decoded pixel model.
pub type ProfiledSamples<T> = (T, Option<Vec<u8>>, ProfileKind);

/// One raw straight RGBA sample, with the embedded ICC profile and the decoded pixel model.
pub type ProfiledSample = ([u8; 4], Option<Arc<Vec<u8>>>, ProfileKind);

/// Straight RGBA mesh samples in 0 to 1, the embedded ICC profile, and the decoded pixel model.
pub type ProfiledGrid = (Vec<([f32; 3], f32)>, Option<Vec<u8>>, vectorcraft_color::cms::ProfileKind);

/// The pixels of encoded image `bytes` at the depth the file holds, converted to sRGB from the gray
/// or RGB ICC profile the file embeds ([`crate::source_icc::in_srgb`]): the colors the renderer
/// draws. `None` when they can't be decoded, would take more than `max` bytes as RGBA, or need more
/// than `max` bytes to decode. The size is read from the header first: the decoder's limit is on the
/// file's samples, and a gray image is a quarter of what it is as RGBA (#1717).
fn srgb_within(bytes: &[u8], max: u64) -> Option<image::DynamicImage> {
    let (img, icc) = crate::decode::decode_within(bytes, max).ok()??;
    Some(crate::source_icc::in_srgb(img, icc.as_deref()))
}

/// [`srgb_within`] as RGBA of 8 bits a sample.
fn srgb_rgba_within(bytes: &[u8], max: u64) -> Option<image::RgbaImage> {
    Some(srgb_within(bytes, max)?.into_rgba8())
}

/// An image file's stored size in pixels, read from its header by craft-image-codecs without
/// decoding any pixels: PNG's IHDR, a JPEG's frame, a TIFF's first full-resolution page, a
/// still or animated WebP's canvas, BMP's header ([`craft_image_codecs::probe_allocation_size`],
/// with no size limit), and a GIF's logical screen and the other formats' headers
/// ([`craft_image_codecs::probe_size`]). Not turned by an EXIF orientation. `None` when no header
/// gives a size, and for an AVIF file, whose pixels [`crate::decode`] refuses.
pub fn header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    match craft_image_codecs::detect(bytes) {
        // A GIF frame may be larger than the logical screen the image crate gave as its size.
        Some(craft_image_codecs::Format::Gif) => return craft_image_codecs::probe_size(bytes).ok(),
        Some(craft_image_codecs::Format::Avif) => return None,
        _ => {}
    }
    craft_image_codecs::probe_allocation_size(bytes)
        .ok()
        .or_else(|| craft_image_codecs::probe_size(bytes).ok())
        // A BMP whose pixel data does not match its header (a truncated file, or a header that
        // declares more pixels than the file holds) is refused by the image crate decoder the
        // probes use. The BITMAPINFOHEADER still names the size, which Place, Paste and Open
        // need so they can say the image is too large to draw instead of that its size can't
        // be read.
        .or_else(|| bmp_header_size(bytes))
}

/// Width and height from a BMP file's BITMAPINFOHEADER, without opening it as a decoder would.
/// Height may be negative (top-down storage); the stored magnitude is the size.
fn bmp_header_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.get(..2) != Some(b"BM") {
        return None;
    }
    let dim = |at: usize| -> Option<i32> { Some(i32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?)) };
    let width = u32::try_from(dim(18)?).ok().filter(|&n| n > 0)?;
    let height = dim(22)?.unsigned_abs();
    (height > 0).then_some((width, height))
}

impl ImageBlob {
    /// A PNG blob of `png` bytes.
    pub fn png(png: Vec<u8>) -> Self {
        Self::new("image/png", png)
    }

    /// A PNG blob of `png` bytes that declares `ppi` (horizontal, vertical) pixels per inch, for an
    /// image drawn with as many: Replace sizes new art by the resolution of the image it replaces.
    /// `png` as it is when images can't declare that resolution ([`crate::ppi::in_range`]).
    pub fn png_at(png: Vec<u8>, ppi: (f64, f64)) -> Self {
        Self::png(if crate::ppi::in_range(&ppi) { crate::ppi::with_png_resolution(&png, ppi) } else { png })
    }

    /// A PNG blob of `png` bytes that declares the resolution this image's file declares
    /// ([`crate::ppi::resolution`]), for a copy with as many pixels: Replace sizes new art by the
    /// resolution of the image it replaces. `png` as it is when this image's file declares none.
    pub fn png_at_own_resolution(&self, png: Vec<u8>) -> Self {
        Self::png(match crate::ppi::resolution(&self.bytes) {
            Some(ppi) => crate::ppi::with_png_resolution(&png, ppi),
            None => png,
        })
    }

    /// Whether the header gives a decoded size past [`crate::drawn_allowance`], without reading the pixels.
    pub fn exceeds_decode_limit(&self) -> bool {
        craft_image_codecs::detect(&self.bytes).is_some_and(|format| {
            crate::decode::exceeds_decode_limit(&self.bytes, format, crate::drawn_allowance(&self.bytes)).is_ok_and(|over| over)
        })
    }

    /// A key derived from the bytes (FNV-1a), the same for identical images.
    pub fn content_key(&self) -> String {
        crate::links::hash_bytes(&self.bytes)
    }

    /// The image with `f` applied to each pixel's (straight) RGB, alpha kept and fully transparent
    /// pixels left alone, re-encoded as PNG at the resolution the file declares. `f` runs once per
    /// distinct colour. The colors are read in sRGB, converted from the gray or RGB profile the file
    /// embeds ([`srgb_rgba_within`]), since the new image carries no profile. `None` when the image
    /// can't be decoded or no pixel changed.
    pub fn map_rgb(&self, mut f: impl FnMut([u8; 3]) -> [u8; 3]) -> Option<ImageBlob> {
        let mut img = srgb_rgba_within(&self.bytes, raster_allowance(&self.bytes))?;
        let mut memo: HashMap<[u8; 3], [u8; 3]> = HashMap::new();
        let mut changed = false;
        for px in img.pixels_mut().filter(|p| p.0[3] > 0) {
            let rgb = [px.0[0], px.0[1], px.0[2]];
            let out = *memo.entry(rgb).or_insert_with(|| f(rgb));
            if out != rgb {
                px.0[..3].copy_from_slice(&out);
                changed = true;
            }
        }
        if !changed {
            return None;
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(self.png_at_own_resolution(png))
    }

    /// The image with `f` applied to each pixel's color, as Edit › Edit Colors maps colors. A CMYK
    /// image whose inks [`Self::cmyk`] reads gives `f` each pixel's inks as a CMYK color; any other
    /// image gives its straight RGB, and its fully transparent pixels are left alone. The new
    /// image is a Deflate-compressed CMYK TIFF of 8-bit inks when `f` gives a CMYK color for every
    /// pixel and the image is opaque, carrying the CMYK ICC profile of a CMYK source; otherwise it
    /// is a PNG of each result's RGB with the alpha kept.
    /// Either one declares the resolution the file declares. If `use_embedded_profile` is set, the
    /// map sees the source's CMYK profile ([`Self::cmyk_icc_profile`]) as active when it converts
    /// inks to another color model. Colors separate into that profile with the selected intent or
    /// relative colorimetric. When neither intent works, colors separate with the active settings.
    /// `None` when the image can't be decoded, when there isn't enough
    /// memory for a CMYK image's inks, or when nothing changed: a CMYK image whose inks all stay,
    /// or an RGB image that stays RGB with the same pixels.
    pub fn map_colors(&self, use_embedded_profile: bool, f: impl FnMut(Color) -> Color) -> Option<ImageBlob> {
        self.try_map_colors(use_embedded_profile, f).ok().flatten()
    }

    /// [`Self::map_colors`], with an error for a CMYK image there isn't enough memory to read. It
    /// isn't recolored as RGB, which would lose its inks.
    pub fn try_map_colors(&self, use_embedded_profile: bool, mut f: impl FnMut(Color) -> Color) -> Result<Option<ImageBlob>, TooLarge> {
        Ok(match self.map_own_inks(use_embedded_profile, &mut f)? {
            Some(new) => new,
            None => self.map_rgb_colors(false, f),
        })
    }

    /// [`Self::map_colors`] for an `f` that only converts colors to CMYK. [`NotCmyk`] for an RGB
    /// image that can't be stored as a CMYK image (one with transparent pixels, with more pixels
    /// than [`Inks`] holds, or that can't be decoded): its pixels would show the new inks in RGB,
    /// and the next conversion would move them again. A CMYK image there isn't enough memory to read
    /// gives `None`, as one that nothing changes.
    pub fn convert_to_cmyk(&self, use_embedded_profile: bool, f: impl FnMut(Color) -> Color) -> Result<Option<ImageBlob>, NotCmyk> {
        self.try_convert_to_cmyk(use_embedded_profile, f).unwrap_or(Ok(None))
    }

    /// [`Self::convert_to_cmyk`], with [`TooLarge`] for a CMYK image there isn't enough memory to
    /// read.
    pub fn try_convert_to_cmyk(
        &self,
        use_embedded_profile: bool,
        mut f: impl FnMut(Color) -> Color,
    ) -> Result<Result<Option<ImageBlob>, NotCmyk>, TooLarge> {
        Ok(match self.map_own_inks(use_embedded_profile, &mut f)? {
            Some(new) => Ok(new),
            None if self.is_cmyk() => Ok(None),
            None => self.map_rgb_colors(true, f).map(Some).ok_or(NotCmyk),
        })
    }

    /// [`Self::map_colors`] of a CMYK image, from its inks. `None` for an image without inks to
    /// read, and an error when there isn't enough memory for them.
    fn map_own_inks(&self, use_embedded_profile: bool, f: impl FnMut(Color) -> Color) -> Result<Option<Option<ImageBlob>>, TooLarge> {
        let (inks, alpha) = match extra_samples_tiff_inks(&self.bytes) {
            Ok(Some((inks, alpha))) => (inks, Some(alpha)),
            Ok(None) => match self.try_cmyk()? {
                Some(inks) => (inks, None),
                None => return Ok(None),
            },
            Err(TooLarge::MESSAGE) => return Err(TooLarge),
            Err(_) if self.alpha_inks_past_limit() => return Err(TooLarge),
            // CMYK samples that can't be read.
            Err(_) => return Ok(Some(None)),
        };
        let profile = self.cmyk_icc_profile();
        let own = profile.as_deref().filter(|_| use_embedded_profile).and_then(|icc| cms::active().for_recoloring_inks(icc).ok());
        let recolor = || self.map_inks(&inks, alpha.as_deref(), profile.as_deref(), f);
        Ok(Some(match own {
            Some(own) => cms::with_active(own, recolor),
            None => recolor(),
        }))
    }

    /// [`Self::map_colors`] of an image read as RGB. With `only_cmyk`, `None` also when the new
    /// image would not be a CMYK image.
    fn map_rgb_colors(&self, only_cmyk: bool, mut f: impl FnMut(Color) -> Color) -> Option<ImageBlob> {
        // The new image carries no profile, so the colors are read as they are drawn. `f` gets
        // each one in the working RGB space, where `Color::Rgb` values live. `None`: `f` gave the
        // color back as it got it, and the pixel keeps its bytes.
        let img = srgb_within(&self.bytes, raster_allowance(&self.bytes))?;
        // An image that is only converted is opaque at the depth its file holds, where a 16-bit
        // alpha just below the largest counts. A new 8-bit RGB copy would lose such an alpha too,
        // so it doesn't keep a recolored image from its inks.
        let file_opaque = only_cmyk && crate::resample::opaque(&img);
        let mut img = img.into_rgba8();
        let opaque = if only_cmyk { file_opaque } else { img.pixels().all(|p| p.0[3] == 255) };
        let mut memo = HashMap::new();
        let active = cms::active();
        let mut map = |px: &image::Rgba<u8>| {
            let rgb = [px.0[0], px.0[1], px.0[2]];
            mapped(&mut memo, rgb, || {
                let [r, g, b] = active.srgb_to_rgb(rgb.map(|c| f32::from(c) / 255.0));
                let input = Color::rgb(r, g, b);
                Some(f(input)).filter(|out| out.key() != input.key())
            })
        };
        // A CMYK image has no alpha channel, so an image with transparent pixels stays RGB.
        if opaque {
            let (width, height) = img.dimensions();
            // A pixel `f` gave back is still RGB, which keeps the image RGB.
            let colors = img.pixels().map(|px| map(px).unwrap_or(Color::rgb8(px.0[0], px.0[1], px.0[2])));
            if let Some(inks) = all_ink_bytes(colors).and_then(|data| Inks::new(width, height, data)) {
                return inks.into_cmyk_tiff(None, crate::ppi::resolution(&self.bytes));
            }
        }
        if only_cmyk {
            return None;
        }
        let mut changed = false;
        for px in img.pixels_mut().filter(|p| p.0[3] > 0) {
            let Some(out) = map(px) else { continue };
            let [r, g, b, _] = out.to_rgba8(1.0);
            if [r, g, b] != px.0[..3] {
                px.0[..3].copy_from_slice(&[r, g, b]);
                changed = true;
            }
        }
        if !changed {
            return None;
        }
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).ok()?;
        Some(self.png_at_own_resolution(png))
    }

    /// Recolor `inks`, the straight inks of this image, retaining alpha in the PNG if the original
    /// cannot stay CMYK. The new image declares the resolution this image's file declares.
    fn map_inks(&self, inks: &Inks, alpha: Option<&[u8]>, icc: Option<&[u8]>, mut f: impl FnMut(Color) -> Color) -> Option<ImageBlob> {
        let mut memo = HashMap::new();
        let mut map = |px: [u8; 4]| {
            mapped(&mut memo, px, || {
                let [c, m, y, k] = px.map(|v| f32::from(v) / 255.0);
                f(Color::cmyk(c, m, y, k))
            })
        };
        let pixels = inks.data.as_chunks::<4>().0;
        let opaque = alpha.is_none_or(|a| a.iter().all(|&v| v == 255));
        if opaque && let Some(data) = all_ink_bytes(pixels.iter().copied().map(&mut map)) {
            if data == inks.data {
                return None;
            }
            let out = Inks::new(inks.width, inks.height, data)?;
            return out.into_cmyk_tiff(icc, crate::ppi::resolution(&self.bytes));
        }
        let channels = if opaque { 3 } else { 4 };
        let mut rgb = Vec::with_capacity(pixels.len() * channels);
        let mut changed = opaque;
        for (i, &px) in pixels.iter().enumerate() {
            let a = alpha.map_or(255, |a| a[i]);
            if a == 0 {
                rgb.extend_from_slice(&[0; 4]);
                continue;
            }
            let out = map(px);
            changed |= ink_bytes(&out) != Some(px);
            let [r, g, b, _] = out.to_rgba8(1.0);
            rgb.extend_from_slice(&[r, g, b, a][..channels]);
        }
        if !changed {
            return None;
        }
        let mut png = Vec::new();
        let mut file = Cursor::new(&mut png);
        if opaque {
            image::RgbImage::from_raw(inks.width, inks.height, rgb)?.write_to(&mut file, image::ImageFormat::Png).ok()?;
        } else {
            image::RgbaImage::from_raw(inks.width, inks.height, rgb)?.write_to(&mut file, image::ImageFormat::Png).ok()?;
        }
        Some(self.png_at_own_resolution(png))
    }

    /// For each of `picks`, at most its budget of the image's pixels (at least one), spread evenly
    /// in rows and columns over the pick's box (`[u0, v0, u1, v1]`, where 0 to 1 spans the
    /// image's width and height from the top left; clipped to the image; `None`: the whole image),
    /// as straight RGBA. Only pixels whose centres the pick's function takes (in the same 0 to 1
    /// units) are given, and the function is called once for each pixel sampled. The image is
    /// decoded once for all the picks. `None` when it can't be decoded within [`raster_allowance`].
    pub fn sample_pixels(&self, picks: &[PixelPick<'_>]) -> Option<Vec<Vec<[u8; 4]>>> {
        self.sample_pixels_with_profile(picks).map(|(pixels, _, _)| pixels)
    }

    /// Sample raw RGBA8 pixels and return their source profile and model from the same decode.
    pub fn sample_pixels_with_profile(&self, picks: &[PixelPick<'_>]) -> Option<ProfiledSamples<Vec<Vec<[u8; 4]>>>> {
        let (image, profile) = crate::decode::decode_within(&self.bytes, raster_allowance(&self.bytes)).ok()??;
        let model = if image.color().has_color() { ProfileKind::Rgb } else { ProfileKind::Gray };
        let img = image.into_rgba8();
        let (w, h) = img.dimensions();
        let (fw, fh) = (f64::from(w), f64::from(h));
        let span = |a: f64, b: f64, n: f64| {
            let (a, b) = (a.min(b), a.max(b));
            ((a * n).floor().clamp(0.0, n) as u32, (b * n).ceil().clamp(0.0, n) as u32)
        };
        let sample = |area: Option<[f64; 4]>, budget: usize, keep: &dyn Fn(f64, f64) -> bool| {
            let [u0, v0, u1, v1] = area.unwrap_or([0.0, 0.0, 1.0, 1.0]);
            let (x0, x1) = span(u0, u1, fw);
            let (y0, y1) = span(v0, v1, fh);
            if x0 >= x1 || y0 >= y1 {
                return vec![];
            }
            // Rows and columns in proportion to the box, at most `budget` cells in all.
            let (bw, bh, budget) = (f64::from(x1 - x0), f64::from(y1 - y0), budget.max(1) as f64);
            let (sx, sy) = if bw * bh <= budget {
                (1, 1)
            } else {
                let rows = (budget * bh / bw).sqrt().floor().clamp(1.0, bh.min(budget));
                let cols = (budget / rows).floor().clamp(1.0, bw);
                ((bw / cols).ceil() as usize, (bh / rows).ceil() as usize)
            };
            let mut out = vec![];
            for y in (y0..y1).step_by(sy) {
                for x in (x0..x1).step_by(sx) {
                    if keep((f64::from(x) + 0.5) / fw, (f64::from(y) + 0.5) / fh) {
                        out.push(img.get_pixel(x, y).0);
                    }
                }
            }
            out
        };
        Some((picks.iter().map(|(area, budget, keep)| sample(*area, *budget, *keep)).collect(), profile, model))
    }

    /// The image as a grayscale PNG: `f` gives each pixel's gray level from its (straight) RGB in
    /// `shown`, and the PNG has an alpha channel only when some pixel isn't opaque. It declares the
    /// resolution the file declares. `f` runs once per distinct color. `shown` holds the image's
    /// colors as its object shows them, in sRGB, since the new image carries no profile. `None` when it
    /// doesn't hold `width` × `height` pixels, or when the file stores grayscale already and no visible
    /// pixel changed.
    pub fn map_gray(&self, (width, height, shown): (u32, u32, Vec<u8>), mut f: impl FnMut([u8; 3]) -> u8) -> Option<ImageBlob> {
        let mut memo: HashMap<[u8; 3], u8> = HashMap::new();
        let mut changed = self.gray_source().is_none();
        let mut opaque = true;
        let mut gray_alpha = Vec::with_capacity(shown.len() / 2);
        for &[r, g, b, a] in shown.as_chunks::<4>().0 {
            let level = *memo.entry([r, g, b]).or_insert_with(|| f([r, g, b]));
            changed |= a > 0 && [level; 3] != [r, g, b];
            opaque &= a == 255;
            gray_alpha.extend_from_slice(&[level, a]);
        }
        if !changed {
            return None;
        }
        let mut png = Vec::new();
        let mut out = Cursor::new(&mut png);
        if opaque {
            let levels = gray_alpha.iter().step_by(2).copied().collect();
            image::GrayImage::from_raw(width, height, levels)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
        } else {
            image::GrayAlphaImage::from_raw(width, height, gray_alpha)?.write_to(&mut out, image::ImageFormat::Png).ok()?;
        }
        Some(self.png_at_own_resolution(png))
    }
}

/// How a grayscale image's file stores its pixels ([`ImageBlob::gray_source`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct GraySource {
    /// One bit a pixel: black and white only.
    pub one_bit: bool,
    /// The file has an alpha channel.
    pub alpha: bool,
}

/// Whether coverage `cover` (one value a pixel, as [`ImageBlob::coverage`] gives) only covers or
/// doesn't, as a 1-bit image mask's does: a black-and-white colorized image, whose pixels are
/// kept hard rather than smoothed when drawn or exported.
pub fn bilevel_coverage(cover: impl IntoIterator<Item = u8>) -> bool {
    cover.into_iter().all(|v| v == 0 || v == 255)
}

impl ImageBlob {
    /// Whether the image's file stores grayscale or 1-bit pixels (the images a fill color
    /// colorizes), and how; `None` for color images and data that isn't an image. Reads only its
    /// header.
    pub fn gray_source(&self) -> Option<GraySource> {
        let gray = |one_bit: bool, alpha: bool| Some(GraySource { one_bit, alpha });
        if let Some((kind, _)) = crate::cmyk::tiff(&self.bytes) {
            return match kind {
                tiff::ColorType::Gray(bits) => gray(bits == 1, false),
                tiff::ColorType::GrayA(bits) => gray(bits == 1, true),
                _ => None,
            };
        }
        if crate::cmyk::jpeg_components(&self.bytes) == Some(1) {
            return gray(false, false);
        }
        use image::{ExtendedColorType as E, ImageDecoder as _};
        match crate::cmyk::image_reader(&self.bytes)?.into_decoder().ok()?.original_color_type() {
            E::L1 => gray(true, false),
            E::La1 => gray(true, true),
            E::L2 | E::L4 | E::L8 | E::L16 => gray(false, false),
            E::La2 | E::La4 | E::La8 | E::La16 => gray(false, true),
            _ => None,
        }
    }

    /// How much of a colorize paint each pixel shows, row by row from the top: how dark the pixel
    /// is (255 less its Rec. 709 luma) scaled by its alpha, so white and transparent pixels are 0.
    /// The pixels are read in sRGB ([`srgb_rgba_within`]), as the renderer reads them to colorize them.
    /// Returns the width, the height and one byte a pixel; `None` when the image can't be decoded
    /// within [`raster_allowance`].
    pub fn coverage(&self) -> Option<(u32, u32, Vec<u8>)> {
        let img = srgb_rgba_within(&self.bytes, raster_allowance(&self.bytes))?;
        let (w, h) = img.dimensions();
        let cover = img
            .pixels()
            .map(|p| {
                let [r, g, b, a] = p.0;
                let luma = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
                ((255.0 - luma).clamp(0.0, 255.0) * a as f32 / 255.0).round() as u8
            })
            .collect();
        Some((w, h, cover))
    }

    /// [`Self::coverage`] with the alpha kept apart, for an opaque colorized image
    /// ([`crate::NodeExtras::colorize_opaque`]): how dark each pixel is (255 less its Rec. 709
    /// luma), and its alpha, row by row from the top. Returns the width, the height, the darkness
    /// and the alpha, one byte a pixel each; the alpha is `None` when every pixel is opaque. `None`
    /// when the image can't be decoded within [`raster_allowance`].
    pub fn darkness_and_alpha(&self) -> Option<DarknessAndAlpha> {
        let img = srgb_rgba_within(&self.bytes, raster_allowance(&self.bytes))?;
        let (w, h) = img.dimensions();
        let dark = img
            .pixels()
            .map(|p| {
                let [r, g, b, _] = p.0;
                let luma = 0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32;
                (255.0 - luma).clamp(0.0, 255.0).round() as u8
            })
            .collect();
        let alpha = img.pixels().any(|p| p.0[3] < 255).then(|| img.pixels().map(|p| p.0[3]).collect());
        Some((w, h, dark, alpha))
    }

    /// The pixels as straight RGBA in sRGB, converted from the gray or RGB profile the file embeds
    /// ([`srgb_rgba_within`]), row by row from the top, with the width and the height; `None` when
    /// the image can't be decoded within [`raster_allowance`].
    pub fn rgba(&self) -> Option<(u32, u32, Vec<u8>)> {
        let img = srgb_rgba_within(&self.bytes, raster_allowance(&self.bytes))?;
        let (w, h) = img.dimensions();
        Some((w, h, img.into_raw()))
    }

    /// The width and height in pixels the image's file says it has, those of a TIFF the image decoder
    /// doesn't read, such as a CMYK one of 32-bit samples, from [`Self::header_size`]; `None` for data
    /// that isn't an image the decoders read. Reads only its header.
    pub fn pixel_size(&self) -> Option<(u32, u32)> {
        crate::cmyk::image_reader(&self.bytes)?.into_dimensions().ok().or_else(|| self.header_size())
    }

    /// Whether the image's file is a PNG that stores palette indices (an indexed-color image).
    /// Reads only its header.
    pub fn indexed_png(&self) -> bool {
        // The signature, then the IHDR chunk: length, type, width, height, bit depth, color type.
        self.bytes.starts_with(b"\x89PNG\r\n\x1a\n") && self.bytes.get(12..16) == Some(b"IHDR".as_slice()) && self.bytes.get(25) == Some(&3)
    }
}

impl ImageBlob {
    /// The colour around pixel (`x`, `y`) (pixel space): the alpha-weighted average of the `size` ×
    /// `size` pixels centred on it, clipped to the image, as straight RGBA. `None` outside the
    /// image, where every pixel is transparent, or when the image can't be decoded. The last image
    /// decoded is kept for the next sample (the Eyedropper samples one image click after click).
    pub fn sample(&self, x: f64, y: f64, size: u32) -> Option<[u8; 4]> {
        sample_pixels(&*self.decoded(false)?, x, y, size)
    }

    /// [`Self::sample`] at (`x`, `y`) in the pixel space of an image object of `object` (width,
    /// height) pixels, which the decoded pixels may not match (a linked image showing its preview).
    pub fn sample_object(&self, x: f64, y: f64, object: (u32, u32), size: u32) -> Option<[u8; 4]> {
        sample_object_pixels(&*self.decoded(false)?, x, y, object, size)
    }

    /// [`Self::sample_object`], with the embedded ICC profile and the pixel model from the same decode.
    pub fn sample_object_with_profile(&self, x: f64, y: f64, object: (u32, u32), size: u32) -> Option<ProfiledSample> {
        let (img, profile, model) = self.decoded_with_profile(false)?;
        Some((sample_object_pixels(&img, x, y, object, size)?, profile, model))
    }

    /// Samples like [`Self::sample_object`], converting gray or RGB pixels to sRGB from their
    /// embedded ICC profile before averaging. Tells a transparent area from an image that can't
    /// be decoded. The image isn't decoded for a point outside it.
    pub fn sample_object_srgb(&self, x: f64, y: f64, object: (u32, u32), size: u32) -> ImageObjectSample {
        if !within_object(x, y, object) {
            return ImageObjectSample::Empty;
        }
        let Some(img) = self.decoded(true) else { return ImageObjectSample::Unavailable };
        sample_object_pixels(&img, x, y, object, size).map_or(ImageObjectSample::Empty, ImageObjectSample::Color)
    }

    /// The colours of a `rows` × `cols` mesh laid over the image: `(rows + 1) * (cols + 1)` straight
    /// RGBA samples, row-major, one per grid line crossing (row 0 is the top). Each is the
    /// alpha-weighted average of the area around the crossing, one grid cell wide and high (a
    /// quarter of each of the neighbouring cells), not a single pixel. A crossing over transparent
    /// pixels gets their average colour at alpha 0. `None` when `rows` or `cols` is 0 or the
    /// image can't be decoded.
    pub fn grid_samples(&self, rows: u32, cols: u32) -> Option<Vec<[u8; 4]>> {
        if rows == 0 || cols == 0 {
            return None;
        }
        let img = self.decoded(false)?;
        rgb_grid(&img, rows, cols)
    }

    /// As [`Self::grid_samples`], retaining its RGBA8 rounding and the source profile.
    pub fn grid_samples_rgb8_with_profile(&self, rows: u32, cols: u32) -> Option<ProfiledSamples<Vec<[u8; 4]>>> {
        if rows == 0 || cols == 0 {
            return None;
        }
        let (img, profile, model) = self.decoded_with_profile(false)?;
        Some((rgb_grid(&img, rows, cols)?, profile.as_deref().cloned(), model))
    }

    /// RGBA8 grid samples in working RGB when the source profile matches, otherwise in the
    /// colors the image displays. Convert each bounded run before averaging its pixels.
    pub fn grid_samples_rgb8_for_working(&self, rows: u32, cols: u32) -> Option<(Vec<[u8; 4]>, bool)> {
        if rows == 0 || cols == 0 {
            return None;
        }
        let (img, profile, model) = self.decoded_with_profile(false)?;
        let source = crate::source_icc::SampleProfile::resolve(profile.as_deref().map(Vec::as_slice), model == ProfileKind::Rgb);
        let grid = if source.needs_conversion() { rgb_grid_profiled(&img, rows, cols, &source)? } else { rgb_grid(&img, rows, cols)? };
        Some((grid, source.uses_working_rgb()))
    }

    /// As [`Self::grid_samples`], with the embedded ICC profile from the same decode, when present.
    pub fn grid_samples_with_profile(&self, rows: u32, cols: u32) -> Option<ProfiledGrid> {
        use vectorcraft_color::cms::ProfileKind;

        if rows == 0 || cols == 0 {
            return None;
        }
        let (image, profile) = crate::decode::decode_within(&self.bytes, raster_allowance(&self.bytes)).ok()??;
        let model = match image.color() {
            image::ColorType::L8 | image::ColorType::La8 | image::ColorType::L16 | image::ColorType::La16 => ProfileKind::Gray,
            _ => ProfileKind::Rgb,
        };
        Some((profiled_grid(image, rows, cols)?, profile, model))
    }

    /// Whether any pixel of the image is less than fully opaque. `None` when the image can't be
    /// decoded. The last image decoded is kept, as for [`Self::sample`].
    pub fn known_transparency(&self) -> Option<bool> {
        self.decoded(false).map(|img| img.pixels().any(|p| p.0[3] < 255))
    }

    /// Whether any pixel of the image is less than fully opaque. `false` when the image can't be
    /// decoded. The last image decoded is kept, as for [`Self::sample`].
    pub fn has_transparency(&self) -> bool {
        self.known_transparency().unwrap_or(false)
    }

    /// Whether any pixel of the image is partly transparent, neither fully opaque nor fully clear.
    /// `false` when the image can't be decoded. The last image decoded is kept, as for
    /// [`Self::sample`].
    pub fn has_partial_transparency(&self) -> bool {
        self.decoded(false).is_some_and(|img| img.pixels().any(|p| !matches!(p.0[3], 0 | u8::MAX)))
    }

    /// Whether every pixel of the image is fully opaque at the depth its file holds, where
    /// [`Self::has_transparency`] rounds alpha to 8 bits. `false` when the image can't be decoded.
    pub fn is_opaque(&self) -> bool {
        matches!(crate::decode::decode_within(&self.bytes, raster_allowance(&self.bytes)), Ok(Some((img, _))) if crate::resample::opaque(&img))
    }

    /// The alpha of each pixel, row by row from the top: the width, the height and one byte a
    /// pixel. `None` when the image can't be decoded. The last image decoded is kept, as for
    /// [`Self::sample`].
    pub fn alpha(&self) -> Option<(u32, u32, Vec<u8>)> {
        let img = self.decoded(false)?;
        Some((img.width(), img.height(), img.pixels().map(|p| p.0[3]).collect()))
    }

    /// The decoded pixels (the last image decoded is kept for the next sample).
    fn decoded(&self, srgb: bool) -> Option<Arc<image::RgbaImage>> {
        self.decoded_with_profile(srgb).map(|(img, _, _)| img)
    }

    fn decoded_with_profile(&self, srgb: bool) -> Option<CachedImage> {
        type CachedPixels = ((String, bool), CachedImage);
        thread_local! {
            static LAST: std::cell::RefCell<Option<CachedPixels>> = const { std::cell::RefCell::new(None) };
        }
        let key = (self.content_key(), srgb);
        LAST.with_borrow_mut(|last| match last {
            Some((k, img)) if *k == key => Some(img.clone()),
            _ => {
                let (img, profile) = crate::decode::decode_within(&self.bytes, raster_allowance(&self.bytes)).ok()??;
                let model = if img.color().has_color() { ProfileKind::Rgb } else { ProfileKind::Gray };
                let img = if srgb { crate::source_icc::in_srgb(img, profile.as_deref()) } else { img };
                // Only raw samples need the ICC in the cache. Keep its existing validation bound.
                let profile = profile.filter(|bytes| !srgb && bytes.len() <= crate::cmyk::MAX_ICC).map(Arc::new);
                let img = (Arc::new(img.into_rgba8()), profile, model);
                *last = Some((key, img.clone()));
                Some(img)
            }
        })
    }
}

type CachedImage = (Arc<image::RgbaImage>, Option<Arc<Vec<u8>>>, ProfileKind);

/// Whether (`x`, `y`) lies on an image object of `object` (width, height) pixels, in its pixel space.
pub(crate) fn within_object(x: f64, y: f64, object: (u32, u32)) -> bool {
    let within = |v: f64, side: u32| (0.0..f64::from(side.max(1))).contains(&v);
    within(x, object.0) && within(y, object.1)
}

fn sample_object_pixels(img: &image::RgbaImage, x: f64, y: f64, object: (u32, u32), size: u32) -> Option<[u8; 4]> {
    let scale = |n: u32, of: u32| f64::from(n) / f64::from(of.max(1));
    sample_pixels(img, x * scale(img.width(), object.0), y * scale(img.height(), object.1), size)
}

fn profiled_grid(image: image::DynamicImage, rows: u32, cols: u32) -> Option<Vec<([f32; 3], f32)>> {
    use image::{DynamicImage as D, Pixel as _};

    let (w, h) = (image.width(), image.height());
    let float_level = |v: f32| {
        let unit = if v < 1.0 { v.max(0.0) } else { 1.0 };
        (unit * 65_535.0).round() as u16
    };
    // Expand each deep pixel on the stack to keep the decoded raster in its native layout.
    match image {
        D::ImageRgb16(pixels) => unit_grid(w, h, rows, cols, 65_535.0, |x, y| pixels.get_pixel(x, y).to_rgba().0),
        D::ImageRgba16(pixels) => unit_grid(w, h, rows, cols, 65_535.0, |x, y| pixels.get_pixel(x, y).0),
        D::ImageLuma16(pixels) => unit_grid(w, h, rows, cols, 65_535.0, |x, y| pixels.get_pixel(x, y).to_rgba().0),
        D::ImageLumaA16(pixels) => unit_grid(w, h, rows, cols, 65_535.0, |x, y| pixels.get_pixel(x, y).to_rgba().0),
        D::ImageRgb32F(pixels) => unit_grid(w, h, rows, cols, 65_535.0, |x, y| pixels.get_pixel(x, y).to_rgba().0.map(float_level)),
        D::ImageRgba32F(pixels) => unit_grid(w, h, rows, cols, 65_535.0, |x, y| pixels.get_pixel(x, y).0.map(float_level)),
        other => {
            let pixels = other.into_rgba8();
            unit_grid(w, h, rows, cols, 255.0, |x, y| pixels.get_pixel(x, y).0.map(u16::from))
        }
    }
}

fn unit_grid(w: u32, h: u32, rows: u32, cols: u32, max: f64, pixel: impl Fn(u32, u32) -> [u16; 4]) -> Option<Vec<([f32; 3], f32)>> {
    grid_average(
        w,
        h,
        rows,
        cols,
        |x, y| {
            let [r, g, b, a] = pixel(x, y);
            ([r, g, b], a)
        },
        |rgb, alpha| (rgb.map(|v| (v / max) as f32), (alpha / max) as f32),
    )
}

fn rgb_grid(img: &image::RgbaImage, rows: u32, cols: u32) -> Option<Vec<[u8; 4]>> {
    grid_average(
        img.width(),
        img.height(),
        rows,
        cols,
        |x, y| {
            let [r, g, b, a] = img.get_pixel(x, y).0;
            ([r, g, b].map(u16::from), u16::from(a))
        },
        |[r, g, b], a| [r, g, b, a].map(|v| v.round() as u8),
    )
}

fn rgb_grid_profiled(img: &image::RgbaImage, rows: u32, cols: u32, source: &crate::source_icc::SampleProfile) -> Option<Vec<[u8; 4]>> {
    // The image is shared with the decoded-image cache. Convert runs within each cell as they
    // are sampled, instead of copying the whole image to recolor it.
    const RUN: u32 = 4096;
    let mut pixels = Vec::with_capacity(RUN as usize);
    let mut scratch = crate::source_icc::Scratch::default();
    let (mut start, mut row) = (0, u32::MAX);
    grid_average_with_bounds(
        img.width(),
        img.height(),
        rows,
        cols,
        |x, y, end| {
            if row != y || x < start || x - start >= pixels.len() as u32 {
                start = x;
                row = y;
                pixels.clear();
                pixels.extend((x..end.min(x.saturating_add(RUN))).map(|column| img.get_pixel(column, y).0));
                source.convert_rgba(&mut pixels, &mut scratch);
            }
            let [r, g, b, a] = pixels[(x - start) as usize];
            ([r, g, b].map(u16::from), u16::from(a))
        },
        |[r, g, b], a| [r, g, b, a].map(|v| v.round() as u8),
    )
}

/// The averages behind [`ImageBlob::grid_samples`] over a `w` × `h` image whose pixel (x, y) is
/// `pixel(x, y)`: its `K` channels and its alpha. One `(channels, alpha)` per crossing of a
/// `rows` × `cols` grid, row-major from the top. The channels are the alpha-weighted average of
/// the area around the crossing, one grid cell wide and high, and the alpha is the plain average.
/// Over transparent pixels the channels are their plain average at alpha 0. `None` when `rows`,
/// `cols`, `w` or `h` is 0.
pub(crate) fn grid_average<const K: usize, T>(
    w: u32,
    h: u32,
    rows: u32,
    cols: u32,
    pixel: impl Fn(u32, u32) -> ([u16; K], u16),
    convert: impl Fn([f64; K], f64) -> T,
) -> Option<Vec<T>> {
    grid_average_with_bounds(w, h, rows, cols, |x, y, _| pixel(x, y), convert)
}

/// As [`grid_average`], also giving the sample reader the exclusive end of the current cell's
/// row for bounded bulk pixel conversion.
fn grid_average_with_bounds<const K: usize, T>(
    w: u32,
    h: u32,
    rows: u32,
    cols: u32,
    mut pixel: impl FnMut(u32, u32, u32) -> ([u16; K], u16),
    convert: impl Fn([f64; K], f64) -> T,
) -> Option<Vec<T>> {
    let (w, h) = (w as usize, h as usize);
    if rows == 0 || cols == 0 || w == 0 || h == 0 {
        return None;
    }
    // The pixel columns [from, to) around grid line `i` of `n`, at least one pixel wide.
    let span = |i: u32, n: u32, len: usize| {
        let at = |k: f64| (k / n as f64 * len as f64).round().clamp(0.0, len as f64) as usize;
        let (from, to) = (at(i as f64 - 0.5), at(i as f64 + 0.5));
        let from = from.min(len - 1);
        (from, to.max(from + 1))
    };
    let count = (rows as usize).checked_add(1)?.checked_mul((cols as usize).checked_add(1)?)?;
    let mut out = Vec::new();
    out.try_reserve_exact(count).ok()?;
    for r in 0..=rows {
        let (y0, y1) = span(r, rows, h);
        for c in 0..=cols {
            let (x0, x1) = span(c, cols, w);
            let (mut sum, mut plain, mut alpha, mut n) = ([0u64; K], [0u64; K], 0u64, 0u64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let (channels, pa) = pixel(x as u32, y as u32, x1 as u32);
                    let a = pa as u64;
                    for (k, v) in channels.into_iter().enumerate() {
                        sum[k] += v as u64 * a;
                        plain[k] += v as u64;
                    }
                    alpha += a;
                    n += 1;
                }
            }
            let n = n.max(1);
            out.push(if alpha == 0 {
                convert(plain.map(|v| v as f64 / n as f64), 0.0)
            } else {
                convert(sum.map(|v| v as f64 / alpha as f64), alpha as f64 / n as f64)
            });
        }
    }
    Some(out)
}

/// [`ImageBlob::sample`] of decoded pixels `img`.
fn sample_pixels(img: &image::RgbaImage, x: f64, y: f64, size: u32) -> Option<[u8; 4]> {
    let (w, h) = (img.width() as i64, img.height() as i64);
    let (cx, cy) = (x.floor() as i64, y.floor() as i64);
    if !(0..w).contains(&cx) || !(0..h).contains(&cy) {
        return None;
    }
    let r = size.max(1) as i64 / 2;
    let (mut sum, mut alpha, mut n) = ([0u64; 3], 0u64, 0u64);
    for py in (cy - r).max(0)..=(cy + r).min(h - 1) {
        for px in (cx - r).max(0)..=(cx + r).min(w - 1) {
            let [pr, pg, pb, pa] = img.get_pixel(px as u32, py as u32).0;
            let a = pa as u64;
            sum = [sum[0] + pr as u64 * a, sum[1] + pg as u64 * a, sum[2] + pb as u64 * a];
            alpha += a;
            n += 1;
        }
    }
    if alpha == 0 {
        return None;
    }
    let c = |v: u64| ((v + alpha / 2) / alpha) as u8;
    Some([c(sum[0]), c(sum[1]), c(sum[2]), ((alpha + n / 2) / n) as u8])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::raster_limit::{MAX_RASTER_ALLOC, with_max_raster_alloc};

    fn blob(px: &[[u8; 4]], w: u32, h: u32) -> ImageBlob {
        let img = image::RgbaImage::from_raw(w, h, px.concat()).unwrap();
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        ImageBlob::png(png)
    }

    fn pixels(b: &ImageBlob) -> Vec<[u8; 4]> {
        image::load_from_memory(&b.bytes).unwrap().to_rgba8().pixels().map(|p| p.0).collect()
    }

    /// Pixels that are opaque or clear are not partly transparent.
    #[test]
    fn partial_transparency_leaves_out_clear_and_opaque_pixels() {
        let on_off = blob(&[[1, 2, 3, 255], [1, 2, 3, 0]], 2, 1);
        assert!(on_off.has_transparency() && !on_off.has_partial_transparency());
        for alpha in [1, 254] {
            assert!(blob(&[[1, 2, 3, 0], [1, 2, 3, alpha]], 2, 1).has_partial_transparency(), "alpha {alpha}");
        }
    }

    /// A 16-bit alpha just below the largest rounds to 255, and is still not opaque.
    #[test]
    fn an_image_is_opaque_only_at_the_depth_of_its_file() {
        let deep = |alpha: u16| {
            let img = image::ImageBuffer::from_pixel(2, 1, image::Rgba([9_u16, 9, 9, alpha]));
            let mut png = Vec::new();
            image::DynamicImage::ImageRgba16(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            ImageBlob::png(png)
        };
        assert!(deep(u16::MAX).is_opaque() && blob(&[[1, 2, 3, 255]], 1, 1).is_opaque());
        assert!(!deep(65_500).is_opaque() && !deep(65_500).has_transparency());
        assert!(!blob(&[[1, 2, 3, 254]], 1, 1).is_opaque());
        assert!(!ImageBlob::png(b"not an image".to_vec()).is_opaque());
    }

    /// Sampling reads the pixels of a box of the image, spread to about the budget, and only those
    /// whose centres `keep` takes.
    #[test]
    fn sampled_pixels_stay_in_their_box_and_budget() {
        // 4 × 2: a red left half and a blue right half.
        let (r, b) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let img = blob(&[r, r, b, b, r, r, b, b], 4, 2);
        let any = |_: f64, _: f64| true;
        let one = |b: &ImageBlob, area: Option<[f64; 4]>, budget: usize| b.sample_pixels(&[(area, budget, &any)]).unwrap().remove(0);
        assert_eq!(one(&img, None, 100).len(), 8, "the budget covers every pixel");
        assert_eq!(one(&img, Some([0.5, 0.0, 1.0, 1.0]), 100), vec![b; 4], "the right half");
        assert_eq!(one(&img, Some([1.0, 1.0, 0.5, 0.0]), 100), vec![b; 4], "a box given backwards");
        assert!(one(&img, Some([2.0, 0.0, 3.0, 1.0]), 100).is_empty(), "outside the image");
        assert_eq!(one(&img, None, 2).len(), 2, "every second pixel of every second row");
        assert_eq!(one(&img, None, 0), vec![r], "a budget of 0 counts as 1");
        let left = |u: f64, _: f64| u < 0.5;
        let both = img.sample_pixels(&[(None, 100, &left), (Some([0.5, 0.0, 1.0, 1.0]), 100, &any)]).unwrap();
        assert_eq!(both, vec![vec![r; 4], vec![b; 4]], "several picks, each with the centres its function takes");
        let sizes: Vec<usize> = img.sample_pixels(&[(None, 2, &any), (None, 100, &any)]).unwrap().iter().map(Vec::len).collect();
        assert_eq!(sizes, [2, 8], "each pick keeps to its own budget");
        // A narrow image keeps to the budget too.
        let tall = blob(&vec![r; 5000], 1, 5000);
        let n = one(&tall, None, 100).len();
        assert!((50..=100).contains(&n), "{n} pixels");
        assert!(ImageBlob::png(b"not a png".to_vec()).sample_pixels(&[(None, 100, &any)]).is_none());
    }

    /// An RGBA PNG of `w` × `h` pixels with one opaque red pixel at the top left, the rest
    /// transparent. Written row by row so the 11,586² allowance image is not held decoded
    /// while it is encoded.
    fn png_with_one_red_pixel(w: u32, h: u32) -> Vec<u8> {
        use std::io::Write;
        let mut z = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut row = vec![0u8; 1 + w as usize * 4];
        row[1..5].copy_from_slice(&[255, 0, 0, 255]);
        z.write_all(&row).unwrap();
        row[1..5].fill(0);
        for _ in 1..h {
            z.write_all(&row).unwrap();
        }
        let idat = [&b"IDAT"[..], &z.finish().unwrap()].concat();
        let ihdr = [&b"IHDR"[..], &w.to_be_bytes(), &h.to_be_bytes(), &[8, 6, 0, 0, 0]].concat();
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        for chunk in [&ihdr[..], &idat[..], b"IEND"] {
            out.extend((chunk.len() as u32 - 4).to_be_bytes());
            out.extend(chunk);
            let mut crc = flate2::Crc::new();
            crc.update(chunk);
            out.extend(crc.sum().to_be_bytes());
        }
        out
    }

    /// The pixels are decoded within the allowance, not within the decoder's own 512 MB: an RGBA
    /// image of 11,586 × 11,586 pixels (536,941,584 bytes) is recolored and sampled. A PNG, not a
    /// sparse GIF: craft-image-codecs refuses a GIF whose unbacked logical screen is past 256 MiB.
    #[test]
    fn pixels_past_the_decoders_own_limit_are_decoded_within_the_allowance() {
        let (w, h) = (11_586, 11_586);
        let rgba = u64::from(w) * u64::from(h) * 4;
        assert!(rgba > 512 << 20);
        let png = png_with_one_red_pixel(w, h);
        assert!(srgb_rgba_within(&png, rgba - 1).is_none(), "past the allowance");
        let b = ImageBlob::png(png);
        assert!(b.map_rgb(|[r, g, bl]| [bl, g, r]).is_some(), "red becomes blue");
        assert_eq!(b.sample(0.5, 0.5, 1), Some([255, 0, 0, 255]));
        assert_eq!(b.sample(f64::from(w) - 0.5, f64::from(h) - 0.5, 1), None, "transparent");
    }

    /// #1717: the RGBA size is checked from the header, before anything is decoded: a grey image
    /// the decoder's own limit lets through is four times that as RGBA.
    #[test]
    fn pixels_past_the_allowance_are_not_decoded() {
        let grey = image::GrayImage::from_raw(4, 2, vec![7; 8]).unwrap();
        let mut png = Vec::new();
        grey.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert!(srgb_rgba_within(&png, 31).is_none(), "8 grey bytes are 32 as RGBA");
        assert_eq!(srgb_rgba_within(&png, 32).map(|i| i.dimensions()), Some((4, 2)));
        assert!(srgb_rgba_within(b"not an image", u64::MAX).is_none());
    }

    /// A little-endian TIFF whose header gives `w` × `h` 8-bit gray pixels in one strip. The file holds
    /// no pixel data.
    fn tiff_header(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"II*\0".to_vec();
        out.extend(8u32.to_le_bytes());
        // Each entry is (tag, type: 3 SHORT or 4 LONG, value) and holds one value.
        let entries: [(u16, u16, u32); 9] =
            [(256, 4, w), (257, 4, h), (258, 3, 8), (259, 3, 1), (262, 3, 1), (273, 4, 8), (277, 3, 1), (278, 4, h), (279, 4, 0)];
        out.extend((entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            out.extend(tag.to_le_bytes());
            out.extend(kind.to_le_bytes());
            out.extend(1u32.to_le_bytes());
            out.extend(value.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        out
    }

    /// An image's pixels are read within the limit the app has now: 4 × 2 pixels are 32 bytes as RGBA.
    #[test]
    fn an_image_is_read_within_the_current_limit() {
        let b = blob(&[[9, 8, 7, 255]; 8], 4, 2);
        let read = |max: u64| with_max_raster_alloc(max, || (b.exceeds_decode_limit(), b.rgba().is_some(), b.coverage().is_some(), b.is_opaque()));
        assert_eq!(read(31), (true, false, false, false));
        assert_eq!(read(32), (false, true, true, true));
    }

    /// A TIFF's sides go up to 2^32 - 1 pixels: a size whose RGBA bytes don't fit in 64 bits is
    /// refused like any other past the allowance, and an image within the allowance still decodes.
    #[test]
    fn a_size_past_64_bits_as_rgba_is_not_decoded() {
        let huge = tiff_header(1 << 31, 1 << 31);
        assert!(srgb_rgba_within(&huge, MAX_RASTER_ALLOC).is_none());
        assert!(srgb_rgba_within(&huge, u64::MAX).is_none());
        let gray = image::GrayImage::from_raw(4, 2, vec![7; 8]).unwrap();
        let mut png = Vec::new();
        gray.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        assert_eq!(srgb_rgba_within(&png, 35).map(|i| i.dimensions()), Some((4, 2)), "32 bytes as RGBA, within 35");
    }

    /// The coverage of a colorized image is worked out from the sRGB colors its file's profile gives:
    /// a ProPhoto gray of 109 is the sRGB gray 128, whose coverage is 127, where the number alone
    /// would give 146.
    #[test]
    fn coverage_reads_the_pixels_through_the_profile_the_file_embeds() {
        use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, encode};
        let tagged = |icc: Option<&[u8]>| {
            let img = Image::from_u8(2, 1, ChannelLayout::Rgba, vec![109, 109, 109, 255, 109, 109, 109, 0]).unwrap();
            let img = img.with_icc(icc.map(<[u8]>::to_vec));
            ImageBlob::png(encode(&img, Format::Png, &EncodeOptions { embed_icc: true, ..Default::default() }).unwrap())
        };
        let icc = cms::icc_bytes(cms::PROPHOTO_RGB).unwrap();
        for (blob, want) in [(tagged(Some(&icc)), 127u8), (tagged(None), 146)] {
            let (w, h, cover) = blob.coverage().unwrap();
            assert_eq!((w, h, cover.len(), cover[1]), (2, 1, 2, 0));
            assert!(cover[0].abs_diff(want) <= 1, "coverage {}, not {want}", cover[0]);
            let (w, h, dark, alpha) = blob.darkness_and_alpha().unwrap();
            assert_eq!((w, h, dark.len(), alpha), (2, 1, 2, Some(vec![255, 0])));
            assert!(dark[0].abs_diff(want) <= 1, "darkness {}, not {want}", dark[0]);
        }
    }

    #[test]
    fn samples_a_pixel_or_the_average_around_it() {
        let b = blob(&[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [9, 9, 9, 0]], 4, 1);
        assert_eq!(b.sample(1.5, 0.5, 1), Some([0, 255, 0, 255]));
        assert_eq!(b.sample(1.5, 0.5, 3), Some([85, 85, 85, 255]), "red, green and blue averaged");
        assert_eq!(b.sample(3.2, 0.5, 3), Some([0, 0, 255, 128]), "transparent pixels don't count towards the colour");
        assert_eq!(b.sample(3.2, 0.5, 1), None, "all transparent");
        assert_eq!(b.sample(-0.5, 0.5, 5), None, "outside");
        assert_eq!(b.sample(0.0, 0.0, 5), Some([85, 85, 85, 255]), "clipped to the image");
    }

    #[test]
    fn samples_in_the_pixel_space_of_an_object_with_more_pixels() {
        // An object of 8 × 2 pixels showing these 4 × 1 (a linked image's preview).
        let b = blob(&[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [9, 9, 9, 255]], 4, 1);
        assert_eq!(b.sample_object(5.0, 1.5, (8, 2), 1), Some([0, 0, 255, 255]));
        assert_eq!(b.sample_object(1.0, 0.0, (4, 1), 1), b.sample(1.0, 0.0, 1), "the same size: the same pixels");
    }

    #[test]
    fn an_srgb_sample_tells_transparent_pixels_from_an_unreadable_image() {
        let b = blob(&[[255, 0, 0, 255], [9, 9, 9, 0]], 2, 1);
        assert_eq!(b.sample_object_srgb(1.0, 1.0, (4, 2), 1), ImageObjectSample::Color([255, 0, 0, 255]));
        assert_eq!(b.sample_object_srgb(3.0, 1.0, (4, 2), 1), ImageObjectSample::Empty, "a transparent pixel");
        assert_eq!(b.sample_object_srgb(-1.0, 1.0, (4, 2), 1), ImageObjectSample::Empty, "outside the image");
        let unreadable = ImageBlob::png(b"not an image".to_vec());
        assert_eq!(unreadable.sample_object_srgb(1.0, 1.0, (4, 2), 1), ImageObjectSample::Unavailable);
        for (x, y) in [(-0.5, 1.0), (1.0, -0.5), (4.0, 1.0), (1.0, 2.0)] {
            assert_eq!(unreadable.sample_object_srgb(x, y, (4, 2), 1), ImageObjectSample::Empty, "not decoded for a point outside: {x}, {y}");
        }
    }

    #[test]
    fn maps_each_colour_once_and_keeps_alpha() {
        let b = blob(&[[255, 0, 0, 255], [255, 0, 0, 128], [0, 0, 255, 255], [10, 20, 30, 0]], 2, 2);
        let mut calls = 0;
        let out = b
            .map_rgb(|[r, g, bl]| {
                calls += 1;
                [255 - r, 255 - g, 255 - bl]
            })
            .unwrap();
        assert_eq!(calls, 2, "red and blue, once each; the transparent pixel is skipped");
        assert_eq!(pixels(&out), [[0, 255, 255, 255], [0, 255, 255, 128], [255, 255, 0, 255], [10, 20, 30, 0]]);
        assert_ne!(out.content_key(), b.content_key());
        assert_eq!(b.content_key(), blob(&[[255, 0, 0, 255], [255, 0, 0, 128], [0, 0, 255, 255], [10, 20, 30, 0]], 2, 2).content_key());
        assert!(b.map_rgb(|c| c).is_none(), "nothing changed");
        assert!(ImageBlob::png(vec![1, 2, 3]).map_rgb(|c| c).is_none(), "undecodable");
    }

    /// The CMYK color a test map gives: `c`'s first channel as cyan ink, the others none.
    fn cyan_of(c: Color) -> Color {
        Color::cmyk(c.to_rgb()[0], 0.0, 0.0, 0.0)
    }

    /// An opaque RGB image whose new colors are all CMYK becomes a CMYK image of those inks; one
    /// with a transparent pixel stays an RGB PNG.
    #[test]
    fn map_colors_stores_cmyk_results_of_an_opaque_image_as_inks() {
        let opaque = blob(&[[255, 0, 0, 255], [0, 0, 0, 255]], 2, 1);
        let out = opaque.map_colors(false, cyan_of).unwrap();
        assert_eq!(out.cmyk().map(|i| i.data), Some(vec![255, 0, 0, 0, 0, 0, 0, 0]));
        let clear = blob(&[[255, 0, 0, 255], [0, 0, 0, 0]], 2, 1);
        let out = clear.map_colors(false, cyan_of).unwrap();
        assert!(!out.is_cmyk(), "an image with transparency keeps its alpha as RGB");
        assert_eq!(pixels(&out)[1], [0, 0, 0, 0], "the transparent pixel is left alone");
        assert!(opaque.map_colors(false, |c| c).is_none(), "RGB results with the same pixels change nothing");
    }

    /// A conversion to CMYK stores an opaque image's inks, leaves a CMYK image as it is, and tells
    /// an image with a transparent pixel or one that can't be decoded apart from it.
    #[test]
    fn convert_to_cmyk_gives_only_cmyk_images() {
        let to_cmyk = |b: &ImageBlob| b.convert_to_cmyk(false, |c| c.in_model(cms::Model::Cmyk));
        let inked = to_cmyk(&blob(&[[0, 255, 0, 255], [0, 0, 0, 255]], 2, 1)).unwrap().unwrap();
        assert_eq!(inked.cmyk().map(|i| i.data), Some(vec![255, 0, 255, 0, 0, 0, 0, 255]));
        assert!(to_cmyk(&inked).is_ok_and(|new| new.is_none()), "the inks stay");
        assert_eq!(to_cmyk(&blob(&[[0, 255, 0, 255], [0, 0, 0, 0]], 2, 1)).err(), Some(NotCmyk), "a clear pixel");
        assert_eq!(to_cmyk(&ImageBlob::png(vec![1, 2, 3])).err(), Some(NotCmyk), "undecodable");
    }

    /// A 16-bit image with an alpha just below the largest, which rounds to 255 at 8 bits, is not
    /// opaque: a conversion to CMYK leaves it as it is. A recolor, whose RGB copy would have 8 bits
    /// and lose that alpha as well, stores its inks.
    #[test]
    fn a_faint_16_bit_transparency_stops_a_conversion_to_cmyk() {
        let deep = |alpha: u16| {
            let img = image::ImageBuffer::from_pixel(2, 1, image::Rgba([0, u16::MAX, 0, alpha]));
            let mut png = Vec::new();
            image::DynamicImage::ImageRgba16(img).write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            ImageBlob::png(png)
        };
        let to_cmyk = |c: Color| c.in_model(cms::Model::Cmyk);
        assert!(deep(u16::MAX).convert_to_cmyk(false, to_cmyk).unwrap().unwrap().is_cmyk());
        assert_eq!(deep(65_500).convert_to_cmyk(false, to_cmyk).err(), Some(NotCmyk));
        assert!(deep(65_500).map_colors(false, cyan_of).unwrap().is_cmyk());
    }

    /// A CMYK image gives the map its inks; CMYK results keep it CMYK with its profile, RGB ones
    /// make it an RGB PNG, and unchanged inks change nothing.
    #[test]
    fn map_colors_maps_the_inks_of_a_cmyk_image() {
        let inks = Inks::new(2, 1, vec![255, 0, 0, 0, 0, 51, 0, 102]).unwrap();
        let b = ImageBlob::cmyk_tiff(&inks).unwrap();
        let mut seen = vec![];
        let out = b
            .map_colors(false, |c| {
                seen.push(c);
                match c {
                    Color::Cmyk { c, m, y, k } => Color::cmyk(1.0 - c, m, y, k),
                    other => other,
                }
            })
            .unwrap();
        assert_eq!(seen, [Color::cmyk(1.0, 0.0, 0.0, 0.0), Color::cmyk(0.0, 51.0 / 255.0, 0.0, 102.0 / 255.0)], "each pixel's inks, once each");
        assert_eq!(out.cmyk().map(|i| i.data), Some(vec![0, 0, 0, 0, 255, 51, 0, 102]), "cyan inverted, the other inks kept");
        let rgb = b.map_colors(false, |c| c.in_model(cms::Model::Rgb)).unwrap();
        assert!(!rgb.is_cmyk(), "RGB results make an RGB image");
        assert_eq!(pixels(&rgb)[0], Color::cmyk(1.0, 0.0, 0.0, 0.0).to_rgba8(1.0), "the inks as shown in RGB, opaque");
        assert!(b.map_colors(false, |c| c).is_none(), "the same inks change nothing");
    }

    /// A recolored copy declares the resolution of its source on each axis, as a PNG and as a CMYK
    /// TIFF, which keeps its CMYK profile too; a source that declares none gives a copy that
    /// declares none.
    #[test]
    fn recolored_copies_declare_the_resolution_of_their_source() {
        let ppi = Some((300.0, 150.0));
        let declared = |b: Option<ImageBlob>| crate::ppi::resolution(&b.expect("a pixel changed").bytes);
        let at = |b: ImageBlob| ImageBlob::png(crate::ppi::with_png_resolution(&b.bytes, (300.0, 150.0)));
        let plain = blob(&[[255, 0, 0, 255], [0, 0, 0, 255]], 2, 1);
        let opaque = at(plain.clone());
        let clear = at(blob(&[[255, 0, 0, 255], [0, 0, 0, 0]], 2, 1));
        let invert = |c: Color| c.invert_keep_model();
        assert_eq!(declared(opaque.map_rgb(|c| c.map(|v| 255 - v))), ppi, "map_rgb");
        assert_eq!(declared(opaque.map_gray(opaque.rgba().unwrap(), |[r, _, _]| r)), ppi, "map_gray, opaque");
        assert_eq!(declared(clear.map_gray(clear.rgba().unwrap(), |[r, _, _]| r)), ppi, "map_gray, with alpha");
        assert_eq!(declared(opaque.map_colors(false, invert)), ppi, "RGB to RGB");
        assert_eq!(declared(opaque.map_colors(false, cyan_of)), ppi, "RGB to CMYK");
        assert_eq!(declared(plain.map_colors(false, invert)), None, "a PNG of a source that declares none");
        assert_eq!(declared(plain.map_colors(false, cyan_of)), None, "a TIFF of a source that declares none");

        let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let inks = Inks::new(2, 1, vec![255, 0, 0, 0, 0, 51, 0, 102]).unwrap();
        let cmyk = ImageBlob::cmyk_tiff_with_icc_at(&inks, Some(&profile), ppi).unwrap();
        let inverted = cmyk.map_colors(false, invert).unwrap();
        assert_eq!(inverted.cmyk_icc_profile().as_deref(), Some(profile.as_ref()), "the profile stays beside the resolution");
        assert_eq!(declared(Some(inverted)), ppi, "CMYK to CMYK");
        assert_eq!(declared(cmyk.map_colors(false, |c| c.in_model(cms::Model::Rgb))), ppi, "CMYK to RGB");
    }

    #[test]
    fn map_colors_uses_the_embedded_profile_only_when_enabled() {
        let profile = cms::icc_bytes(cms::FOGRA52_CMYK).unwrap();
        let inks = Inks::new(1, 1, vec![0, 255, 0, 0]).unwrap();
        let tagged = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&profile)).unwrap();
        let rgb = |c: Color| c.in_model(cms::Model::Rgb);
        let magenta = Color::cmyk(0.0, 1.0, 0.0, 0.0);
        let tagged_rgb = pixels(&tagged.map_colors(true, rgb).unwrap())[0];
        let working_rgb = pixels(&tagged.map_colors(false, rgb).unwrap())[0];
        assert_eq!(working_rgb, magenta.to_rgba8(1.0));
        let own = cms::active().with_cmyk_icc(&profile).unwrap();
        assert_eq!(tagged_rgb, cms::with_active(Arc::new(own), || magenta.to_rgba8(1.0)));
        assert_ne!(tagged_rgb, working_rgb, "the embedded profile changes how its inks display");
        let changed = tagged.map_colors(true, |c| c.invert_keep_model()).unwrap();
        assert_eq!(changed.cmyk_icc_profile().as_deref(), Some(profile.as_ref()));
    }

    /// Recoloring an RGB image that embeds an RGB profile (Edit Colors, and baked color
    /// adjustments) reads its colors in sRGB, converted from that profile, so the pixels the map
    /// leaves alone keep the color they are drawn in when the new image, which carries no profile,
    /// replaces it.
    #[test]
    fn recoloring_reads_a_tagged_rgb_image_in_srgb() {
        let wide = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let px = [200u8, 60, 40, 10, 200, 30].to_vec();
        let img = craft_image_codecs::Image::from_u8(2, 1, craft_image_codecs::ChannelLayout::Rgb, px).unwrap().with_icc(Some(wide.clone()));
        let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
        let blob = ImageBlob::png(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).unwrap());
        let p = cms::IccProfile::from_bytes(None, &wide).unwrap();
        let shown = |rgb: [u8; 3]| {
            let v = p.to_srgb(&rgb.map(|c| f32::from(c) / 255.0), cms::Intent::RelativeColorimetric).unwrap();
            v.map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8)
        };
        let (kept, green) = (shown([200, 60, 40]), shown([10, 200, 30]));
        assert!(kept.iter().zip([200u8, 60, 40]).any(|(a, b)| a.abs_diff(b) > 8), "the profile moves the color");
        // Only the green pixel turns black.
        let mapped = blob.map_colors(false, |c| if c.to_rgba8(1.0)[1] > 150 { Color::rgb8(0, 0, 0) } else { c }).expect("a pixel changed");
        let got = pixels(&mapped);
        assert_eq!(got.len(), 2);
        assert!(got[0][..3].iter().zip(kept).all(|(a, b)| a.abs_diff(b) <= 1), "untouched pixel {:?}, shown as {kept:?}", got[0]);
        assert_eq!(got[1][..3], [0, 0, 0], "the mapped pixel (shown as {green:?})");
        // Baked color adjustments (map_rgb) read the image the same way.
        let mapped = blob.map_rgb(|rgb| if rgb[1] > 150 { [0, 0, 0] } else { rgb }).expect("a pixel changed");
        let got = pixels(&mapped);
        assert_eq!(got.len(), 2);
        assert!(got[0][..3].iter().zip(kept).all(|(a, b)| a.abs_diff(b) <= 1), "map_rgb untouched pixel {:?}, shown as {kept:?}", got[0]);
        assert_eq!(got[1][..3], [0, 0, 0], "map_rgb mapped pixel");
    }

    /// With a working RGB space other than sRGB, recoloring hands the map each pixel's color in
    /// that space, so a pixel the map leaves alone keeps the color it is drawn in, in an untagged
    /// image and in one that embeds an RGB profile.
    #[test]
    fn recoloring_keeps_untouched_pixels_in_a_wide_gamut_working_space() {
        let settings = cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() };
        let wide = Arc::new(cms::Cms::new(&settings).unwrap());
        assert!(!wide.rgb_is_srgb());
        let untagged = blob(&[[200, 60, 40, 255], [10, 200, 30, 255]], 2, 1);
        let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
        let px = [200u8, 60, 40, 10, 200, 30].to_vec();
        let img = craft_image_codecs::Image::from_u8(2, 1, craft_image_codecs::ChannelLayout::Rgb, px).unwrap().with_icc(Some(icc));
        let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
        let tagged = ImageBlob::png(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).unwrap());
        for (name, b) in [("untagged", untagged), ("tagged", tagged)] {
            let shown = srgb_rgba_within(&b.bytes, MAX_RASTER_ALLOC).unwrap();
            let kept: [u8; 3] = shown.get_pixel(0, 0).0[..3].try_into().unwrap();
            cms::with_active(wide.clone(), || {
                let mapped = b.map_colors(false, |c| if c.to_rgba8(1.0)[1] > 150 { Color::rgb8(0, 0, 0) } else { c }).expect("a pixel changed");
                let got = pixels(&mapped);
                assert!(got[0][..3].iter().zip(kept).all(|(a, b)| a.abs_diff(b) <= 1), "{name}: untouched pixel {:?}, shown as {kept:?}", got[0]);
                assert_eq!(got[1][..3], [0, 0, 0], "{name}: the mapped pixel");
                let mapped = b.map_rgb(|rgb| if rgb[1] > 150 { [0, 0, 0] } else { rgb }).expect("a pixel changed");
                let got = pixels(&mapped);
                assert!(
                    got[0][..3].iter().zip(kept).all(|(a, b)| a.abs_diff(b) <= 1),
                    "{name}: map_rgb untouched pixel {:?}, shown as {kept:?}",
                    got[0]
                );
                assert_eq!(got[1][..3], [0, 0, 0], "{name}: map_rgb mapped pixel");
            });
        }
    }

    /// [`ImageBlob::rgba`], and [`ImageBlob::map_gray`] of it, give a tagged image's colors as they are
    /// drawn: the ProPhoto RGB gray 109, linear 0.217 at its gamma of 1.8, is sRGB 128.
    #[test]
    fn tagged_pixels_are_read_in_srgb() {
        let icc = cms::icc_bytes(cms::PROPHOTO_RGB).unwrap().to_vec();
        let img = craft_image_codecs::Image::from_u8(1, 1, craft_image_codecs::ChannelLayout::Rgb, vec![109; 3]).unwrap().with_icc(Some(icc));
        let opts = craft_image_codecs::EncodeOptions { embed_icc: true, ..Default::default() };
        let tagged = ImageBlob::png(craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &opts).unwrap());
        let (w, h, px) = tagged.rgba().unwrap();
        assert_eq!((w, h, px.len(), px[3]), (1, 1, 4, 255));
        assert!(px[0].abs_diff(128) <= 1 && px[1].abs_diff(128) <= 1 && px[2].abs_diff(128) <= 1, "{px:?}");
        let gray = pixels(&tagged.map_gray((w, h, px), |[r, _, _]| r).unwrap());
        assert_eq!(gray.len(), 1);
        assert!(gray[0][0].abs_diff(128) <= 1 && gray[0][3] == 255, "{gray:?}");
    }

    /// With a working RGB space narrower than sRGB, a pixel the map gives back unchanged keeps its
    /// bytes, though the color the map saw was clipped to that space.
    #[test]
    fn recoloring_keeps_given_back_pixels_in_a_narrow_working_space() {
        // sRGB with each primary moved 30% of the way toward the white point: the same white, and
        // a gamut inside sRGB's.
        let mut icc = cms::icc_bytes(cms::SRGB).unwrap().to_vec();
        let be = |b: &[u8], at: usize| u32::from_be_bytes(b[at..at + 4].try_into().unwrap()) as usize;
        let colorant = |icc: &[u8], sig: &[u8; 4]| {
            let at = (0..be(icc, 128)).map(|i| 132 + i * 12).find(|e| &icc[*e..*e + 4] == sig).unwrap();
            be(icc, at + 4) + 8
        };
        let at = [b"rXYZ", b"gXYZ", b"bXYZ"].map(|sig| colorant(&icc, sig));
        let read = |icc: &[u8], at: usize| [0, 4, 8].map(|o| f64::from(be(icc, at + o) as i32) / 65_536.0);
        let xyz = at.map(|a| read(&icc, a));
        let mean = [0, 1, 2].map(|i| xyz.iter().map(|c| c[i]).sum::<f64>() / 3.0);
        for (a, c) in at.iter().zip(xyz) {
            for i in 0..3 {
                let v = ((0.7 * c[i] + 0.3 * mean[i]) * 65_536.0).round() as i32;
                icc[a + i * 4..a + i * 4 + 4].copy_from_slice(&v.to_be_bytes());
            }
        }
        let name = cms::register_icc(&icc, Some("Recolor Test Narrow RGB".into())).unwrap().name;
        let narrow = Arc::new(cms::Cms::new(&cms::ColorSettings { rgb: name.clone(), ..Default::default() }).unwrap());
        let b = blob(&[[255, 0, 0, 255], [10, 200, 30, 255]], 2, 1);
        let clipped = narrow.rgb_to_srgb(narrow.srgb_to_rgb([1.0, 0.0, 0.0]));
        let (mapped, same) = cms::with_active(narrow, || {
            (b.map_colors(false, |c| if c.to_rgba8(1.0)[1] > 150 { Color::rgb8(0, 0, 0) } else { c }), b.map_colors(false, |c| c))
        });
        assert!(cms::unregister_icc(&name));
        assert!((clipped[0] - 1.0).abs() > 0.05 || clipped[1] > 0.05, "the space clips pure red: {clipped:?}");
        let got = pixels(&mapped.expect("a pixel changed"));
        assert_eq!(got[0], [255, 0, 0, 255], "the given-back pixel");
        assert_eq!(got[1], [0, 0, 0, 255], "the mapped pixel");
        assert!(same.is_none(), "a map that gives every color back changes nothing");
    }

    /// An uncompressed 1-bit TIFF, BlackIsZero, of `w` × `h` pixels: `rows` holds each row's bits,
    /// padded to a byte, most significant bit first.
    fn bilevel_tiff(w: u16, h: u16, rows: &[u8]) -> Vec<u8> {
        // Tag, type (3 short, 4 long) and value of each entry, in tag order.
        let data_at = 8 + 2 + 9 * 12 + 4;
        let entries: [(u16, u16, u32); 9] = [
            (256, 3, w.into()),
            (257, 3, h.into()),
            (258, 3, 1),
            (259, 3, 1),
            (262, 3, 1),
            (273, 4, data_at),
            (277, 3, 1),
            (278, 3, h.into()),
            (279, 4, rows.len() as u32),
        ];
        let mut out = b"II*\0".to_vec();
        out.extend_from_slice(&8u32.to_le_bytes());
        out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        for (tag, kind, value) in entries {
            out.extend_from_slice(&tag.to_le_bytes());
            out.extend_from_slice(&kind.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(rows);
        out
    }

    fn png_of(img: image::DynamicImage) -> ImageBlob {
        let mut png = Vec::new();
        img.write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        ImageBlob::png(png)
    }

    #[test]
    fn grayscale_and_1_bit_files_are_told_from_color_ones() {
        let gray = |one_bit, alpha| Some(GraySource { one_bit, alpha });
        let l8 = png_of(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap()));
        assert_eq!(l8.gray_source(), gray(false, false));
        let la8 = png_of(image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(1, 1, vec![0, 128]).unwrap()));
        assert_eq!(la8.gray_source(), gray(false, true));
        let mut jpeg = Vec::new();
        jpeg_encoder::Encoder::new(&mut jpeg, 90).encode(&[0, 255, 0, 255], 2, 2, jpeg_encoder::ColorType::Luma).unwrap();
        assert_eq!(ImageBlob::new("image/jpeg", jpeg).gray_source(), gray(false, false));
        // Black, white; white, black.
        let tif = ImageBlob::new("image/tiff", bilevel_tiff(2, 2, &[0b0100_0000, 0b1000_0000]));
        assert_eq!(tif.gray_source(), gray(true, false));
        assert_eq!(tif.coverage(), Some((2, 2, vec![255, 0, 0, 255])), "black covers, white doesn't");
        // Color images and data that isn't an image.
        assert_eq!(blob(&[[0, 0, 0, 255], [9, 9, 9, 255]], 2, 1).gray_source(), None);
        assert_eq!(ImageBlob::png(vec![1, 2, 3]).gray_source(), None);
    }

    #[test]
    fn coverage_is_darkness_times_alpha() {
        let la8 = png_of(image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(4, 1, vec![0, 255, 255, 255, 51, 255, 0, 128]).unwrap()));
        assert_eq!(la8.coverage(), Some((4, 1, vec![255, 0, 204, 128])));
        assert_eq!(ImageBlob::png(vec![1, 2, 3]).coverage(), None);
    }

    /// Embedded-image pixels through craft-image-codecs (#778) are those the image crate decoded:
    /// the same layout and samples for PNG, GIF, WebP, TIFF and BMP at each depth the image
    /// crate writes, and JPEG samples within two steps.
    #[test]
    fn decoded_pixels_are_those_the_image_crate_read() {
        use image::{DynamicImage as D, ImageFormat as F};
        let rgba =
            image::RgbaImage::from_fn(9, 5, |x, y| image::Rgba([(x * 29) as u8, (y * 47) as u8, ((x + 2 * y) * 9) as u8, 255 - (x * y * 6) as u8]));
        let deep = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(9, 5, |x, y| {
            image::Rgba([(x * 7_001) as u16, (y * 12_007) as u16, 5, 65_535 - (x * y) as u16])
        });
        let images = [
            D::ImageRgba8(rgba.clone()),
            D::ImageRgb8(D::ImageRgba8(rgba.clone()).to_rgb8()),
            D::ImageLuma8(D::ImageRgba8(rgba.clone()).to_luma8()),
            D::ImageLumaA8(D::ImageRgba8(rgba).to_luma_alpha8()),
            D::ImageRgba16(deep.clone()),
            D::ImageLuma16(D::ImageRgba16(deep).to_luma16()),
        ];
        let mut checked = 0;
        for img in &images {
            for f in [F::Png, F::Gif, F::WebP, F::Tiff, F::Bmp, F::Jpeg] {
                let mut bytes = Vec::new();
                if img.write_to(&mut Cursor::new(&mut bytes), f).is_err() {
                    continue;
                }
                let what = format!("{f:?} {:?}", img.color());
                let want = image::load_from_memory_with_format(&bytes, f).unwrap();
                let (got, _) = crate::decode::decode_within(&bytes, MAX_RASTER_ALLOC)
                    .unwrap_or_else(|e| panic!("{what}: {e}"))
                    .unwrap_or_else(|| panic!("{what}: past the allowance"));
                let tolerance = if f == F::Jpeg { 2 * 257 } else { 0 };
                if f != F::Jpeg {
                    assert_eq!(got.color(), want.color(), "{what}");
                }
                let worst = got.to_rgba16().as_raw().iter().zip(want.to_rgba16().as_raw()).map(|(a, b)| a.abs_diff(*b)).max();
                assert!(worst.is_some_and(|w| w <= tolerance), "{what}: {worst:?}");
                // Link previews and the checked-image path read the same pixels.
                let handed = ImageBlob::new(format!("image/{f:?}").to_ascii_lowercase(), bytes.clone())
                    .checked_with_pixels(false)
                    .unwrap_or_else(|| panic!("{what}: checked"))
                    .1
                    .unwrap_or_else(|| panic!("{what}: checked past the allowance"));
                assert_eq!(handed.color(), got.color(), "{what} checked");
                assert_eq!(handed.as_bytes(), got.as_bytes(), "{what} checked");
                checked += 1;
            }
        }
        assert!(checked >= 20, "{checked}");
    }

    /// A BMP header that declares 30,000 × 30,000 pixels, with only one pixel of data, still
    /// reports that size: Paste and Place can then say the image is too large to draw.
    #[test]
    fn a_truncated_bmp_header_still_gives_its_declared_size() {
        let mut bmp = vec![];
        image::RgbImage::from_pixel(1, 1, image::Rgb([200, 40, 40])).write_to(&mut Cursor::new(&mut bmp), image::ImageFormat::Bmp).unwrap();
        bmp[18..22].copy_from_slice(&30_000i32.to_le_bytes());
        bmp[22..26].copy_from_slice(&30_000i32.to_le_bytes());
        assert_eq!(header_size(&bmp), Some((30_000, 30_000)));
        let (w, h, _) = crate::decode::decoded_layout(&bmp, craft_image_codecs::Format::Bmp).expect("layout from the header");
        assert_eq!((w, h), (30_000, 30_000));
    }
}
