//! Images of the ink amounts of art in a CMYK document: its plates print them as they are, where
//! they separate the screen colors of an RGB image again.

use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, PngCompression, SampleType};
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{Background, ColorMode, Document, ImageBlob, RasterColorModel};

/// Do images of raster effects in `d` hold ink amounts? With the document's color model, in a CMYK
/// document.
pub(super) fn holds_inks(d: &Document) -> bool {
    d.color_mode == ColorMode::Cmyk && d.raster_effects.color_model == RasterColorModel::Document
}

/// Can such an image in `d` be see-through, so that it needs an opacity mask? Not over a white
/// background that covers every pixel ([`vectorcraft_doc::RasterEffectsSettings::finish_coverage`]).
pub(super) fn can_need_mask(d: &Document) -> bool {
    let look = &d.raster_effects;
    holds_inks(d) && (look.background != Background::White || look.clipping_mask)
}

/// The pixels of some art as ink amounts and coverage.
pub(crate) struct InkPixels {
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

    /// Does the art hold no ink, but for a rounding error?
    pub fn is_blank(&self) -> bool {
        self.inks.as_chunks::<4>().0.iter().zip(&self.alpha).all(|(px, a)| px.iter().all(|v| u32::from(*v) * u32::from(*a) / 255 <= 2))
    }

    /// The inks as an opaque CMYK image; `None` when it can't be made.
    pub fn image(&self) -> Option<ImageBlob> {
        Inks::new(self.width, self.height, self.inks.clone())?.into_cmyk_tiff(None, None)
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
pub(super) fn divided(ink: u8, alpha: u8) -> u8 {
    let (v, a) = (u32::from(ink), u32::from(alpha));
    (v * 255 + a / 2).checked_div(a).map_or(0, |v| v.min(255) as u8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_partly_covered_pixel_holds_the_inks_of_its_art() {
        // Black over half of a pixel, over all of one and over none.
        let px = InkPixels::new(3, 1, vec![0, 0, 0, 128, 0, 0, 0, 255, 0, 0, 0, 0], vec![128, 255, 0]);
        assert_eq!(px.image().unwrap().cmyk().unwrap().data, [0, 0, 0, 255, 0, 0, 0, 255, 0, 0, 0, 0]);
        let mask = px.mask(PngCompression::default()).unwrap().expect("part of the image is see-through");
        let back = InkPixels::read(&px.image().unwrap(), Some(&mask)).unwrap();
        assert_eq!((back.inks, back.alpha), (px.inks, px.alpha));
    }

    #[test]
    fn a_mask_that_does_not_fit_the_image_is_refused() {
        let px = InkPixels::new(2, 1, vec![9; 8], vec![255, 100]);
        let other = InkPixels::new(1, 1, vec![9; 4], vec![100]);
        let mask = other.mask(PngCompression::default()).unwrap().unwrap();
        assert!(InkPixels::read(&px.image().unwrap(), Some(&mask)).is_none());
        assert!(InkPixels::read(&ImageBlob::png(mask), None).is_none(), "not a CMYK image");
    }

    #[test]
    fn covered_pixels_without_ink_are_blank() {
        assert!(InkPixels::new(1, 1, vec![0; 4], vec![255]).is_blank());
        assert!(!InkPixels::new(1, 1, vec![0, 0, 40, 0], vec![255]).is_blank());
    }
}
