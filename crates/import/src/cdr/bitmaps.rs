//! A drawing's bitmaps as embedded images: RGB and gray pixels as PNG, opaque CMYK pixels of at
//! most [`vectorcraft_doc::cmyk::max_cmyk_pixels`] as a CMYK TIFF that keeps their inks and other
//! CMYK pixels as sRGB, Lab pixels as sRGB, and 1-bit pixels as a two-color PNG in the colors the
//! object gives them, with clear pixels where it gives none.

use std::collections::HashMap;
use std::sync::Arc;

use craft_cdr::Warning;
use craft_cdr::model::{self as cd, Pixels, Raster};
use kurbo::{Affine, Point};
use vectorcraft_color::cms::Cms;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::geom::{FillRule, PathData};
use vectorcraft_doc::source_icc::cmyk_source;
use vectorcraft_doc::{Appearance, ImageObject, Node, NodeKind};

use super::shapes::{Builder, affine, bez, blend, in_range};
use crate::Result;
use crate::load::{RasterImage, as_png, err, stored};

/// The colors of a 1-bit bitmap's foreground and background pixels as 8-bit sRGB, `None` for
/// clear pixels; both `None` for a bitmap of another color model.
pub(super) type MonoColors = [Option<[u8; 3]>; 2];

/// An image of the document: its key, width and height.
pub(super) type StoredImage = (String, u32, u32);

/// Bitmaps already stored, by the address of their pixels and the colors of their 1-bit pixels:
/// the pixels kept alive, and the stored image, or `None` when it could not be stored.
pub(super) type Stored = HashMap<(usize, MonoColors), (Arc<Raster>, Option<StoredImage>)>;

/// The most pixels of 1-bit bitmaps stored again in other colors for each chunk of the drawing, all
/// bitmaps together: seven more copies of an A4 page at 1,200 dpi. The reader limits the pixels of all bitmaps, but not how many
/// colors a drawing shows one of them in. The value is VectorCraft's own.
pub(super) const MAX_RECOLORED_PIXELS: u64 = 1 << 30;

impl Builder {
    /// Bitmap `img` placed by `to_doc`, as an image of the document; `None` when it shows no
    /// pixels, lies past the document's range, doesn't fit the document or can't be stored, the last
    /// three counted for the warning that names left-out bitmaps.
    /// Objects that show the same pixels in the same colors share one stored image.
    pub(super) fn image(&mut self, img: &cd::Image, to_doc: Affine) -> Option<Arc<Node>> {
        let r = &img.raster;
        let xf = to_doc * affine(&img.matrix);
        let (w, h) = (f64::from(r.width), f64::from(r.height));
        let corners = [(0.0, 0.0), (w, 0.0), (0.0, h), (w, h)].map(|(x, y)| xf * Point::new(x, y));
        if !corners.iter().all(|p| p.x.is_finite() && p.y.is_finite() && p.x.abs() <= crate::MAX_COORD && p.y.abs() <= crate::MAX_COORD) {
            self.bitmaps_left_out += 1;
            return None;
        }
        let colors = mono_colors(r, img.mono.as_ref())?;
        // The clip is in the bitmap's pixel space, as its matrix takes the pixels.
        let clip = img.clip.as_ref().map(|clip| PathData::from_bezpath(&(xf * bez(clip))));
        if clip.as_ref().is_some_and(|path| path.is_empty() || !in_range(path)) {
            self.note(Warning::TooDeep);
            self.bitmaps_left_out += 1;
            return None;
        }
        // A clipped bitmap also takes its clipping path and the group around the two.
        let (anchors, objects) = clip.as_ref().map_or((0, 1), |path| (path.anchor_count(), 3));
        let before = self.room;
        if !self.take_room(anchors, objects) {
            self.bitmaps_left_out += 1;
            return None;
        }
        let Some(stored) = self.stored_bitmap(r, colors) else {
            self.room = before;
            self.bitmaps_left_out += 1;
            return None;
        };
        let mut n = Node::new(self.doc.alloc_id(), image_kind(stored, xf));
        if let Some(path) = clip {
            let mut mask = Node::new(self.doc.alloc_id(), NodeKind::Path { path, rule: FillRule::EvenOdd, live: None, clipping: true, guide: false });
            mask.appearance = Appearance::basic(Paint::None, Paint::None, 0.0).into();
            let children = vec![Arc::new(mask), Arc::new(n)];
            n = Node::new(self.doc.alloc_id(), NodeKind::Group { children, clip: true });
        }
        n.opacity = if img.opacity.is_finite() { img.opacity.clamp(0.0, 1.0) } else { 1.0 };
        n.blend = blend(img.blend);
        Some(Arc::new(n))
    }

    /// The document image of bitmap `r` with its 1-bit pixels in `colors`, stored the first time:
    /// its key and size. `None` when it can't be stored, when the memory ran out, or when a 1-bit bitmap already stored in
    /// other colors would pass what [`MAX_RECOLORED_PIXELS`] still allows.
    pub(super) fn stored_bitmap(&mut self, r: &Arc<Raster>, colors: MonoColors) -> Option<StoredImage> {
        let at = Arc::as_ptr(r) as usize;
        if let Some((_, found)) = self.bitmaps.get(&(at, colors)) {
            return found.clone();
        }
        let again = !self.bitmaps_seen.insert(at);
        let pixels = u64::from(r.width) * u64::from(r.height);
        if again {
            let Some(left) = self.recolored_left.checked_sub(pixels) else {
                self.recolored_cut = true;
                return None;
            };
            self.recolored_left = left;
        }
        if !self.has_memory_for_pixels(pixels) {
            return None;
        }
        let found = raster(r, colors).ok().map(|RasterImage { key, blob, width, height, .. }| {
            self.doc.images.insert(key.clone(), blob);
            (key, width, height)
        });
        self.bitmaps.insert((at, colors), (Arc::clone(r), found.clone()));
        found
    }
}

/// Whether bitmap `r` shows any pixels: a 1-bit bitmap that `mono` gives no color shows none.
pub(super) fn shows_pixels(r: &Raster, mono: Option<&cd::Mono>) -> bool {
    !matches!((&r.pixels, mono), (Pixels::Mono(_), Some(cd::Mono { foreground: None, background: None })))
}

/// The colors of the pixels of 1-bit bitmap `r` that `mono` gives; both `None` for a bitmap of
/// another color model. `None` when a 1-bit bitmap shows no pixels.
pub(super) fn mono_colors(r: &Raster, mono: Option<&cd::Mono>) -> Option<MonoColors> {
    shows_pixels(r, mono).then(|| match (&r.pixels, mono) {
        (Pixels::Mono(_), Some(m)) => [m.foreground.as_ref().map(rgb8), m.background.as_ref().map(rgb8)],
        // A 1-bit bitmap without colors shows black on white, as one with no fill or outline does.
        (Pixels::Mono(_), None) => [Some([0; 3]), Some([255; 3])],
        _ => [None, None],
    })
}

/// Stored image `stored` placed by `xf`, from pixel space.
pub(super) fn image_kind((key, width, height): StoredImage, xf: Affine) -> NodeKind {
    NodeKind::Image(Box::new(ImageObject { key, width, height, xf, link: None, placement: Default::default(), pixels: None }))
}

/// Color `c` of a 1-bit bitmap's pixels as 8-bit sRGB, converted as a fill of that color is shown.
fn rgb8(c: &cd::Color) -> [u8; 3] {
    let color = match c {
        cd::Color::Rgb([r, g, b]) => Color::rgb(*r, *g, *b),
        cd::Color::Cmyk(inks) => return inks_rgb8(&cmyk_source(None), *inks),
        cd::Color::Gray(k) => Color::Gray { k: *k },
        cd::Color::Registration => return inks_rgb8(&cmyk_source(None), [1.0; 4]),
        cd::Color::Spot { tint, look, .. } => look.map_or(Color::BLACK, |[r, g, b]| Color::rgb(r, g, b)).tinted(tint.clamp(0.0, 1.0)),
    };
    let [r, g, b, _] = color.to_rgba8(1.0);
    [r, g, b]
}

/// Ink amounts from 0 to 1 as 8-bit sRGB in the color settings `cms`.
fn inks_rgb8(cms: &Cms, inks: [f32; 4]) -> [u8; 3] {
    cms.cmyk_to_srgb(inks, false).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// Pixels `r` stored for embedding, 1-bit pixels in `colors`. Fails when the pixels as RGBA would
/// pass [`vectorcraft_doc::max_raster_alloc`], the limit images are drawn within, or when
/// their buffers don't match their size.
fn raster(r: &Raster, colors: MonoColors) -> Result<RasterImage> {
    let (w, h) = (r.width, r.height);
    let count = u64::from(w) * u64::from(h);
    if count == 0 || count.saturating_mul(4) > vectorcraft_doc::max_raster_alloc() {
        return Err(err(format!("a bitmap of {w} × {h} pixels is too large to draw")));
    }
    let n = count as usize;
    let alpha = match &r.alpha {
        Some(a) if a.len() != n => return Err(err("the bitmap's transparency doesn't match its size")),
        a => a.as_deref(),
    };
    let samples = |per: usize, len: usize| if len == n * per { Ok(()) } else { Err(err("the bitmap's pixels don't match its size")) };
    let bad = || err("the bitmap's pixels don't match its size");
    match &r.pixels {
        Pixels::Rgb(px) => {
            samples(3, px.len())?;
            match alpha {
                None => as_png(image::RgbImage::from_raw(w, h, px.clone()).ok_or_else(bad)?, None, None),
                Some(a) => as_png(image::RgbaImage::from_raw(w, h, with_alpha(px.as_chunks::<3>().0, a)).ok_or_else(bad)?, None, None),
            }
        }
        Pixels::Gray(px) => {
            samples(1, px.len())?;
            match alpha {
                None => as_png(image::GrayImage::from_raw(w, h, px.clone()).ok_or_else(bad)?, None, None),
                Some(a) => {
                    let pairs = px.iter().zip(a).flat_map(|(&g, &a)| [g, a]).collect();
                    as_png(image::GrayAlphaImage::from_raw(w, h, pairs).ok_or_else(bad)?, None, None)
                }
            }
        }
        Pixels::Lab(px) => {
            samples(3, px.len())?;
            let rgb: Vec<[u8; 3]> = px.as_chunks::<3>().0.iter().map(lab_rgb8).collect();
            rgb_png(w, h, &rgb, alpha)
        }
        Pixels::Cmyk(px) => {
            samples(4, px.len())?;
            // Opaque inks are kept as they are; with transparency, or past the size kept as
            // inks, the pixels become sRGB in the active color settings, which are noted.
            if alpha.is_none() && count <= vectorcraft_doc::cmyk::max_cmyk_pixels() {
                let inks = vectorcraft_doc::cmyk::Inks::new(w, h, px.clone()).ok_or_else(bad)?;
                let tiff = inks.into_cmyk_tiff(None, None).ok_or_else(|| err("the bitmap's inks couldn't be stored"))?;
                return stored(Arc::unwrap_or_clone(tiff.bytes), "image/tiff", (w, h), None);
            }
            let cms = cmyk_source(None);
            let rgb: Vec<[u8; 3]> = px.as_chunks::<4>().0.iter().map(|c| inks_rgb8(&cms, c.map(|v| f32::from(v) / 255.0))).collect();
            rgb_png(w, h, &rgb, alpha)
        }
        Pixels::Mono(bits) => {
            let row = (w as usize).div_ceil(8);
            if bits.len() != row * h as usize {
                return Err(bad());
            }
            // 0 a foreground pixel, 1 a background pixel, as the PNG's palette index.
            let index = |x: usize, y: usize| bits.get(y * row + x / 8).map_or(0, |b| (b >> (7 - x % 8)) & 1);
            match alpha {
                None => {
                    let [fg, bg] = colors;
                    let transparent = if fg.is_none() {
                        Some(0)
                    } else if bg.is_none() {
                        Some(1)
                    } else {
                        None
                    };
                    let palette = vec![fg.unwrap_or_default(), bg.unwrap_or_default()];
                    let indices = (0..h as usize).flat_map(|y| (0..w as usize).map(move |x| (x, y))).map(|(x, y)| index(x, y)).collect();
                    let img = vectorcraft_render::encode::quantize::Indexed { width: w, height: h, palette, transparent, indices };
                    let png = vectorcraft_render::encode::png::encode_indexed(&img, &Default::default()).map_err(err)?;
                    stored(png, "image/png", (w, h), None)
                }
                Some(a) => {
                    let rgba: Vec<u8> = (0..h as usize)
                        .flat_map(|y| (0..w as usize).map(move |x| (x, y)))
                        .zip(a)
                        .flat_map(|((x, y), &a)| match colors.get(usize::from(index(x, y))).copied().flatten() {
                            Some([r, g, b]) => [r, g, b, a],
                            None => [0; 4],
                        })
                        .collect();
                    as_png(image::RgbaImage::from_raw(w, h, rgba).ok_or_else(bad)?, None, None)
                }
            }
        }
    }
}

/// A Lab pixel (L\* from 0 to 100 as 0 to 255, then a\* and b\* plus 128) as 8-bit sRGB.
fn lab_rgb8(&[l, a, b]: &[u8; 3]) -> [u8; 3] {
    let lab = vectorcraft_color::cms::Lab::new(f32::from(l) * 100.0 / 255.0, f32::from(a) - 128.0, f32::from(b) - 128.0);
    vectorcraft_color::cms::lab::lab_to_srgb(lab).map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

/// `rgb` with alpha `a`, 4 bytes a pixel.
fn with_alpha(rgb: &[[u8; 3]], a: &[u8]) -> Vec<u8> {
    rgb.iter().zip(a).flat_map(|(&[r, g, b], &a)| [r, g, b, a]).collect()
}

/// sRGB pixels `rgb`, with alpha `alpha` when given, as a PNG.
fn rgb_png(w: u32, h: u32, rgb: &[[u8; 3]], alpha: Option<&[u8]>) -> Result<RasterImage> {
    let bad = || err("the bitmap's pixels don't match its size");
    match alpha {
        None => as_png(image::RgbImage::from_raw(w, h, rgb.as_flattened().to_vec()).ok_or_else(bad)?, None, None),
        Some(a) => as_png(image::RgbaImage::from_raw(w, h, with_alpha(rgb, a)).ok_or_else(bad)?, None, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decoded(img: &RasterImage) -> image::RgbaImage {
        image::load_from_memory(&img.blob.bytes).unwrap().to_rgba8()
    }

    fn raster_of(pixels: Pixels, alpha: Option<Vec<u8>>) -> Raster {
        Raster { width: 2, height: 1, pixels, alpha }
    }

    fn bitmap(clip: Option<cd::Path>) -> cd::Image {
        cd::Image {
            raster: Arc::new(raster_of(Pixels::Gray(vec![0, 255]), None)),
            matrix: cd::Matrix::IDENTITY,
            clip,
            fill: None,
            outline: None,
            mono: None,
            opacity: 1.0,
            blend: cd::Blend::Normal,
            flags: cd::Flags::default(),
        }
    }

    /// A bitmap takes one object from what a saved document may hold, and a clipped one takes the
    /// anchors of its clipping path and three objects. One that does not fit is left out with the
    /// limits warning, and its pixels are not stored.
    #[test]
    fn bitmaps_past_what_a_saved_document_may_hold_are_left_out() {
        use super::super::room::Room;
        let pt = |x: f64, y: f64| cd::Pt { x, y };
        let corners = [pt(2.0, 0.0), pt(2.0, 1.0)].map(cd::Segment::Line).to_vec();
        let clip = cd::Path { subpaths: vec![cd::SubPath { start: pt(0.0, 0.0), segments: corners, closed: true }] };
        for (clip, takes) in [(None, Room { anchors: 0, objects: 1 }), (Some(clip), Room { anchors: 3, objects: 3 })] {
            let img = bitmap(clip);
            let mut b = Builder::new();
            b.room = takes;
            let clipped = b.image(&img, Affine::IDENTITY).map(|n| matches!(n.kind, NodeKind::Group { clip: true, .. }));
            assert_eq!((clipped, b.room), (Some(img.clip.is_some()), Room { anchors: 0, objects: 0 }));
            assert!(b.notes.is_empty(), "{:?}", b.notes);
            let short = [Some(Room { objects: takes.objects - 1, ..takes }), takes.anchors.checked_sub(1).map(|anchors| Room { anchors, ..takes })];
            for room in short.into_iter().flatten() {
                let mut b = Builder::new();
                b.room = room;
                assert!(b.image(&img, Affine::IDENTITY).is_none(), "{room:?}");
                assert_eq!((b.room, b.bitmaps_left_out, b.notes.as_slice()), (room, 1, [Warning::TooDeep].as_slice()));
                assert_eq!(b.doc.images.len(), 0);
            }
        }
    }

    #[test]
    fn a_bitmap_with_an_invalid_clip_takes_no_room() {
        let wide = cd::SubPath {
            start: cd::Pt { x: 0.0, y: 0.0 },
            segments: vec![cd::Segment::Line(cd::Pt { x: crate::MAX_COORD + 1.0, y: 0.0 }), cd::Segment::Line(cd::Pt { x: 2.0, y: 1.0 })],
            closed: true,
        };
        for (what, subpaths) in [("empty", vec![]), ("out of range", vec![wide])] {
            let img = bitmap(Some(cd::Path { subpaths }));
            let mut b = Builder::new();
            let room = b.room;
            assert!(b.image(&img, Affine::IDENTITY).is_none(), "{what}");
            assert_eq!((b.room, b.bitmaps_left_out, b.notes.as_slice()), (room, 1, [Warning::TooDeep].as_slice()), "{what}");
            assert!(b.doc.images.is_empty(), "{what}");
        }
    }

    /// Lab pixels become their sRGB colors: L* 100 with neutral a* and b* is white, L* 0 black.
    #[test]
    fn lab_pixels_become_srgb() {
        let img = raster(&raster_of(Pixels::Lab(vec![255, 128, 128, 0, 128, 128]), None), [None, None]).unwrap();
        let px: Vec<[u8; 4]> = decoded(&img).pixels().map(|p| p.0).collect();
        assert_eq!(px, [[255, 255, 255, 255], [0, 0, 0, 255]]);
    }

    /// Pixels are read within the limit one image has now: two take 8 bytes as RGBA or as inks.
    #[test]
    fn pixels_are_read_within_the_current_limit() {
        for pixels in [Pixels::Rgb(vec![0; 6]), Pixels::Cmyk(vec![0; 8])] {
            let r = raster_of(pixels, None);
            let read = |max: u64| vectorcraft_doc::with_max_raster_alloc(max, || raster(&r, [None, None])).map(|i| i.blob.mime);
            let kind = if matches!(r.pixels, Pixels::Cmyk(_)) { "image/tiff" } else { "image/png" };
            assert_eq!(read(8).unwrap(), kind);
            assert_eq!(read(7).unwrap_err().to_string(), "a bitmap of 2 × 1 pixels is too large to draw");
        }
    }

    /// Opaque CMYK pixels are stored compressed as a CMYK TIFF that keeps their inks.
    #[test]
    fn opaque_cmyk_pixels_keep_their_inks_compressed() {
        let r = Raster { width: 64, height: 64, pixels: Pixels::Cmyk([10, 20, 30, 40].repeat(64 * 64)), alpha: None };
        let img = raster(&r, [None, None]).unwrap();
        assert_eq!(img.blob.mime, "image/tiff");
        assert!(img.blob.bytes.len() < 64 * 64 * 4, "{} bytes", img.blob.bytes.len());
        let inks = img.blob.cmyk().unwrap();
        assert_eq!((inks.width, inks.height), (64, 64));
        assert!(inks.data.as_chunks::<4>().0.iter().all(|c| *c == [10, 20, 30, 40]));
    }

    /// With transparency, CMYK pixels become sRGB that keeps their alpha; no ink is white.
    #[test]
    fn transparent_cmyk_pixels_become_srgb_with_their_alpha() {
        let img = raster(&raster_of(Pixels::Cmyk(vec![0; 8]), Some(vec![255, 0])), [None, None]).unwrap();
        assert_eq!(img.blob.mime, "image/png");
        let px: Vec<[u8; 4]> = decoded(&img).pixels().map(|p| p.0).collect();
        assert_eq!(px[0], [255, 255, 255, 255]);
        assert_eq!(px[1][3], 0);
    }

    /// A transparent 1-bit bitmap shows each pixel in its color at the pixel's alpha, and pixels of
    /// a color the object gives none of stay clear.
    #[test]
    fn transparent_1_bit_pixels_combine_their_color_and_alpha() {
        let r = raster_of(Pixels::Mono(vec![0b0100_0000]), Some(vec![128, 255]));
        let img = raster(&r, [Some([10, 20, 30]), None]).unwrap();
        let px: Vec<[u8; 4]> = decoded(&img).pixels().map(|p| p.0).collect();
        assert_eq!(px, [[10, 20, 30, 128], [0, 0, 0, 0]]);
    }

    /// Pixels or transparency that don't match the bitmap's size are refused, and so is a bitmap
    /// too large to draw.
    #[test]
    fn mismatched_and_oversized_bitmaps_are_refused() {
        assert!(raster(&raster_of(Pixels::Rgb(vec![0; 5]), None), [None, None]).is_err());
        assert!(raster(&raster_of(Pixels::Gray(vec![0; 2]), Some(vec![0; 3])), [None, None]).is_err());
        assert!(raster(&raster_of(Pixels::Mono(vec![0; 2]), None), [Some([0; 3]), None]).is_err());
        let huge = Raster { width: u32::MAX, height: u32::MAX, pixels: Pixels::Gray(Vec::new()), alpha: None };
        assert!(raster(&huge, [None, None]).is_err());
    }
}
