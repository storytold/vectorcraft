//! Images of the ink amounts of art in a CMYK document: its plates print them as they are, where
//! they separate the screen colors of an RGB image again.

use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, PngCompression, SampleType};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{Background, ColorMode, Document, ImageBlob, RasterColorModel};

/// Do images of raster effects in `d` hold ink amounts? With the document's color model, in a CMYK
/// document.
pub fn holds_inks(d: &Document) -> bool {
    d.color_mode == ColorMode::Cmyk && d.raster_effects.color_model == RasterColorModel::Document
}

/// Can such an image in `d` be see-through, so that it needs an opacity mask? Not over a white
/// background that covers every pixel ([`vectorcraft_doc::RasterEffectsSettings::finish_coverage`]).
pub fn can_need_mask(d: &Document) -> bool {
    let look = &d.raster_effects;
    holds_inks(d) && (look.background != Background::White || look.clipping_mask)
}

/// The pixels of some art as ink amounts and coverage.
pub struct InkPixels {
    width: u32,
    height: u32,
    /// C, M, Y and K bytes, 0 is no ink. The coverage is divided out: a pixel holds the inks of the
    /// art in it.
    inks: Vec<u8>,
    /// How much of each pixel the art covers.
    alpha: Vec<u8>,
}

impl InkPixels {
    /// `width` × `height` pixels of `inks`, as much of each ink as the coverage `alpha` carries
    /// ([`vectorcraft_render::Renderer::render_region_inks`]).
    pub fn new(width: u32, height: u32, mut inks: Vec<u8>, alpha: Vec<u8>) -> Self {
        for (px, a) in inks.as_chunks_mut::<4>().0.iter_mut().zip(&alpha) {
            *px = px.map(|v| divided(v, *a));
        }
        Self { width, height, inks, alpha }
    }

    /// The pixels of CMYK image `blob` with `alpha`, a grayscale PNG of its coverage; without one
    /// the image is opaque. `None` when either can't be read or they differ in size.
    pub fn read(blob: &ImageBlob, alpha: Option<&[u8]>) -> Option<Self> {
        let Inks { width, height, data: inks } = blob.cmyk()?;
        let alpha = match alpha {
            Some(png) => {
                let mask = craft_image_codecs::decode(png).ok()?;
                if mask.layout() != ChannelLayout::Gray || mask.sample_type() != SampleType::U8 || mask.dimensions() != (width, height) {
                    return None;
                }
                mask.into_data()
            }
            None => vec![255; inks.len() / 4],
        };
        Some(Self { width, height, inks, alpha })
    }

    /// Width and height.
    pub fn size(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn alpha(&self) -> &[u8] {
        &self.alpha
    }

    /// Take out of the C, M, Y and K amounts what an image of `plates` multiplied over these pixels
    /// prints there. `overprinting` holds how much of each plate overprints: of that part and the
    /// pixel's own amount the larger prints, and the rest of the plate adds to it. An empty one has no
    /// such part.
    pub fn leave_room(&mut self, plates: &[Vec<u8>; 4], overprinting: &[Vec<u8>; 4]) {
        for (channel, (plate, overprinting)) in plates.iter().zip(overprinting).enumerate() {
            let amounts = self.inks.iter_mut().skip(channel).step_by(4);
            let parts = overprinting.iter().copied().chain(std::iter::repeat(0));
            for ((v, over), part) in amounts.zip(plate).zip(parts) {
                *v = divided(v.saturating_sub(part.min(*over)), 255 - over);
            }
        }
    }

    /// Does the art hold no ink, but for a rounding error?
    pub fn is_blank(&self) -> bool {
        self.inks.as_chunks::<4>().0.iter().zip(&self.alpha).all(|(px, a)| px.iter().all(|v| u32::from(*v) * u32::from(*a) / 255 <= 2))
    }

    /// The inks as an opaque CMYK image that declares `ppi` pixels per inch; `None` when it can't be
    /// made. A clear pixel beside covered ones holds their inks: the image is smoothed apart from its
    /// opacity mask, and without ink there its edge would come out lighter than the art.
    pub fn image(&self, ppi: f64) -> Option<ImageBlob> {
        let mut inks = self.inks.clone();
        let clear = self.alpha.iter().enumerate().filter(|(_, a)| **a == 0);
        for (i, px) in clear.filter_map(|(i, _)| self.inks_around(i).map(|px| (i, px))) {
            if let Some(out) = inks.as_chunks_mut::<4>().0.get_mut(i) {
                *out = px;
            }
        }
        Inks::new(self.width, self.height, inks)?.into_cmyk_tiff(None, Some((ppi, ppi)))
    }

    /// The mean inks of the pixels around pixel `i`, each counted by how much of it the art covers;
    /// `None` when the art covers none of them.
    fn inks_around(&self, i: usize) -> Option<[u8; 4]> {
        let width = self.width as usize;
        let (x, y) = (i.checked_rem(width)?, i / width);
        let (mut sum, mut covered) = ([0u32; 4], 0u32);
        for y in y.saturating_sub(1)..=y + 1 {
            for x in x.saturating_sub(1)..=(x + 1).min(width - 1) {
                let at = y * width + x;
                let Some((a, px)) = self.alpha.get(at).zip(self.inks.as_chunks::<4>().0.get(at)).filter(|(a, _)| **a > 0) else { continue };
                covered += u32::from(*a);
                for (s, v) in sum.iter_mut().zip(px) {
                    *s += u32::from(*v) * u32::from(*a);
                }
            }
        }
        (covered > 0).then(|| sum.map(|s| ((s + covered / 2) / covered).min(255) as u8))
    }

    /// The coverage as a grayscale PNG for an opacity mask, as a CMYK image keeps no alpha of its
    /// own. `Ok(None)` when the art covers every pixel.
    pub fn mask(&self, compression: PngCompression) -> Result<Option<Vec<u8>>, String> {
        if self.alpha.iter().all(|a| *a == 255) {
            return Ok(None);
        }
        let mask = craft_image_codecs::Image::from_raw(self.width, self.height, ChannelLayout::Gray, SampleType::U8, self.alpha.clone())
            .map_err(|e| e.to_string())?;
        let options = EncodeOptions { png_compression: compression, ..Default::default() };
        craft_image_codecs::encode(&mask, Format::Png, &options).map(Some).map_err(|e| e.to_string())
    }
}

/// The ink of art that covers `alpha` of a pixel and leaves `ink` on it.
pub fn divided(ink: u8, alpha: u8) -> u8 {
    let (v, a) = (u32::from(ink), u32::from(alpha));
    (v * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partly_covered_pixel_holds_the_inks_of_its_art() {
        // Black over half of a pixel and over all of one.
        let px = InkPixels::new(2, 1, vec![0, 0, 0, 128, 0, 0, 0, 255], vec![128, 255]);
        let image = px.image(300.0).unwrap();
        assert_eq!(image.cmyk().unwrap().data, [0, 0, 0, 255, 0, 0, 0, 255]);
        assert_eq!(vectorcraft_doc::ppi::resolution(&image.bytes), Some((300.0, 300.0)));
        let mask = px.mask(PngCompression::default()).unwrap().expect("part of the image is see-through");
        let back = InkPixels::read(&image, Some(&mask)).unwrap();
        assert_eq!((back.inks, back.alpha), (px.inks, px.alpha));
    }

    /// Clear pixels beside the art hold its inks, weighted by its coverage, and the next ones none.
    /// The mask still hides them all.
    #[test]
    fn a_clear_pixel_beside_the_art_holds_its_inks() {
        // Black over all of a pixel and cyan over a third of the one below it, at the left edge.
        let (black, cyan, clear) = ([0, 0, 0, 255], [85, 0, 0, 0], [0; 4]);
        let px = InkPixels::new(3, 2, [black, clear, clear, cyan, clear, clear].concat(), vec![255, 0, 0, 85, 0, 0]);
        let shown = px.image(72.0).unwrap().cmyk().unwrap().data;
        let mixed = [64, 0, 0, 191];
        assert_eq!(shown.as_chunks::<4>().0, [black, mixed, clear, [255, 0, 0, 0], mixed, clear]);
        let mask = px.mask(PngCompression::default()).unwrap().unwrap();
        assert_eq!(craft_image_codecs::decode(&mask).unwrap().into_data(), px.alpha);
    }

    /// An image drawn between its pixels is smoothed apart from its mask. Halfway from black to
    /// clear, it still puts down half of the black.
    #[test]
    fn a_smoothed_edge_is_as_dark_as_its_art() {
        use vectorcraft_doc::{ImageObject, Node, NodeKind, OpacityMask};
        let px = InkPixels::new(2, 1, vec![0, 0, 0, 255, 0, 0, 0, 0], vec![255, 0]);
        let mut d = Document::new(40.0, 20.0);
        d.color_mode = ColorMode::Cmyk;
        let mut placed = |key: &str, blob: ImageBlob| {
            d.images.insert(key.into(), blob);
            let xf = craft_geom::Affine::scale(20.0);
            let object = ImageObject { key: key.into(), width: 2, height: 1, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(d.alloc_id(), NodeKind::Image(Box::new(object)))
        };
        let mask = placed("mask", ImageBlob::png(px.mask(PngCompression::default()).unwrap().unwrap()));
        let art = placed("art", px.image(72.0).unwrap()).with_mask(Some(Box::new(OpacityMask::new(mask, true))));
        d.insert(d.default_layer(), 0, art).unwrap();
        let page = craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0);
        let inks = vectorcraft_render::Renderer::new().render_region_inks(&d, page, 1.0, &Default::default());
        let black: Vec<u8> = inks.as_chunks::<4>().0[10 * 40..][..40].iter().map(|p| p[3]).collect();
        // The mask's own fade alone sets how dark each pixel is: it is halfway at the middle.
        assert!(black[2] >= 252 && black[37] <= 3, "{black:?}");
        assert!(black[19].abs_diff(black[20]) < 40, "the edge is smoothed: {black:?}");
        assert!((110..=145).contains(&black[19].midpoint(black[20])), "half of the black at the middle: {black:?}");
    }

    #[test]
    fn a_mask_that_does_not_fit_the_image_is_refused() {
        let px = InkPixels::new(2, 1, vec![9; 8], vec![255, 100]);
        let other = InkPixels::new(1, 1, vec![9; 4], vec![100]);
        let mask = other.mask(PngCompression::default()).unwrap().unwrap();
        assert!(InkPixels::read(&px.image(72.0).unwrap(), Some(&mask)).is_none());
        assert!(InkPixels::read(&ImageBlob::png(mask), None).is_none(), "not a CMYK image");
    }

    /// Cyan that an image multiplies over the pixels adds to theirs, up to solid ink, but for the part
    /// that overprints, which replaces a smaller amount.
    #[test]
    fn plates_multiplied_over_the_pixels_print_the_sum_or_the_larger_amount() {
        let over = [vec![51, 128, 204, 255], vec![], vec![51, 128, 204, 255], vec![]];
        let mut px = InkPixels::new(4, 1, [[102, 9, 102, 0]; 4].concat(), vec![255; 4]);
        px.leave_room(&over, &[vec![0, 78, 204, 0], vec![], over[2].clone(), vec![]]);
        let printed = |channel: usize| -> Vec<u8> {
            let under = px.inks.iter().skip(channel).step_by(4);
            under.zip(&over[channel]).map(|(v, o)| 255 - ((255 - u32::from(*v)) * (255 - u32::from(*o)) + 127).div_euclid(255) as u8).collect()
        };
        for (channel, expected) in [(0, [153, 152, 204, 255]), (2, [102, 128, 204, 255])] {
            let got = printed(channel);
            let close: Vec<bool> = got.iter().zip(expected).map(|(a, b)| a.abs_diff(b) <= 1).collect();
            assert_eq!(close, [true; 4], "{channel}: {got:?}, not {expected:?}");
        }
        assert_eq!(px.inks.iter().skip(1).step_by(4).copied().collect::<Vec<_>>(), [9; 4], "an empty plate changes no amount");
    }

    #[test]
    fn covered_pixels_without_ink_are_blank() {
        assert!(InkPixels::new(1, 1, vec![0; 4], vec![255]).is_blank());
        assert!(!InkPixels::new(1, 1, vec![0, 0, 40, 0], vec![255]).is_blank());
    }
}
