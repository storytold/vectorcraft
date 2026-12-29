//! Effect → Document Raster Effects Settings, besides the resolution
//! ([`crate::Document::raster_effects_ppi`]): how raster effects (shadows, glows, blurs, feathers)
//! become pixels when they are flattened for output or expanded, and the defaults of Rasterize.
//! Every field is defaulted, so documents saved before these settings existed load unchanged.

use serde::{Deserialize, Serialize};

use crate::setup::Background;

/// The colour model raster effect images are made in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RasterColorModel {
    /// The document's colour mode (RGB or CMYK).
    #[default]
    Document,
    Grayscale,
    /// Black and white pixels on an opaque background, black and transparent ones on a transparent
    /// background.
    Bitmap,
}

impl RasterColorModel {
    pub const ALL: [RasterColorModel; 3] = [RasterColorModel::Document, RasterColorModel::Grayscale, RasterColorModel::Bitmap];
    pub fn id(self) -> &'static str {
        match self {
            RasterColorModel::Document => "document",
            RasterColorModel::Grayscale => "grayscale",
            RasterColorModel::Bitmap => "bitmap",
        }
    }

    /// Convert premultiplied RGBA8 `pixels` to this model. `opaque`: they are drawn on an opaque
    /// background, which is already in them. Bitmap pixels on a transparent background become
    /// opaque black when they are dark and their input alpha is at least 50%, and clear elsewhere.
    pub fn convert_pixels(self, pixels: &mut [u8], opaque: bool) {
        if self == Self::Document {
            return;
        }
        for px in pixels.as_chunks_mut::<4>().0 {
            *px = self.convert_pixel(*px, opaque, false);
        }
    }

    /// The premultiplied RGBA8 pixel `px` in this model, as [`Self::convert_pixels`] makes it. With
    /// `keep_coverage`, a black Bitmap pixel on a transparent background keeps its alpha: `px` is a
    /// screen pixel wider than the image's own pixels.
    pub fn convert_pixel(self, mut px: [u8; 4], opaque: bool, keep_coverage: bool) -> [u8; 4] {
        let a = px[3];
        if self == Self::Document || a == 0 {
            return px;
        }
        // Rec. 709 luma of the premultiplied color (still premultiplied).
        let luma = 0.2126 * px[0] as f32 + 0.7152 * px[1] as f32 + 0.0722 * px[2] as f32;
        let dark = luma < a as f32 / 2.0;
        let gray = match self {
            Self::Bitmap if !opaque => {
                return match (dark, keep_coverage) {
                    (true, true) => [0, 0, 0, a],
                    (true, false) if a >= 128 => [0, 0, 0, 255],
                    _ => [0; 4],
                };
            }
            Self::Bitmap if dark => 0,
            Self::Bitmap => a,
            _ => luma.round().min(a as f32) as u8,
        };
        px[..3].fill(gray);
        px
    }
}

/// Largest Add … Around Object, in points.
pub const MAX_ADD_AROUND: f64 = 1000.0;

/// Document Raster Effects Settings (resolution aside).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RasterEffectsSettings {
    pub color_model: RasterColorModel,
    /// White: images are opaque, on white. Transparent: they keep their transparency.
    pub background: Background,
    /// Off: the art's edges are hard (raster effects stay smooth).
    pub anti_alias: bool,
    /// With a white background, the white stays only under the art (outside it the image is
    /// transparent); Rasterize clips its image to the art's outline.
    pub clipping_mask: bool,
    /// Extra room around the art, in points (0–[`MAX_ADD_AROUND`]).
    pub add_around: f64,
    /// Keep spot colors in raster effects: the images of art painted with spot inks hold each ink on
    /// its own plate. Off, they are made in process color.
    pub preserve_spot_colors: bool,
}

impl Default for RasterEffectsSettings {
    fn default() -> Self {
        Self {
            color_model: RasterColorModel::Document,
            background: Background::Transparent,
            anti_alias: true,
            clipping_mask: false,
            add_around: 0.0,
            preserve_spot_colors: true,
        }
    }
}

impl RasterEffectsSettings {
    /// Turn premultiplied RGBA8 pixels into what these settings make of them: the background, then
    /// the color model, so a partly covered Bitmap pixel on white is black or white. (Anti-aliasing
    /// is the renderer's.)
    pub fn finish_pixels(&self, pixels: &mut [u8]) {
        let white = self.background == Background::White;
        if white {
            for px in pixels.as_chunks_mut::<4>().0 {
                // Over white; a clipping mask leaves what the art doesn't cover transparent.
                if !(self.clipping_mask && px[3] == 0) {
                    let under = 255 - px[3];
                    *px = px.map(|c| c.saturating_add(under));
                }
            }
        }
        self.color_model.convert_pixels(pixels, white);
    }

    /// [`Self::finish_pixels`] for the coverage of pixels that hold ink amounts, in the document's
    /// color model: a white background adds no ink, so only the coverage changes.
    pub fn finish_coverage(&self, alpha: &mut [u8]) {
        if self.background == Background::White {
            for a in alpha.iter_mut().filter(|a| !(self.clipping_mask && **a == 0)) {
                *a = 255;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn finish(s: RasterEffectsSettings, px: [u8; 4]) -> [u8; 4] {
        let mut p = px;
        s.finish_pixels(&mut p);
        p
    }

    #[test]
    fn pixels_follow_the_settings() {
        let d = RasterEffectsSettings::default();
        assert_eq!(finish(d.clone(), [100, 0, 0, 100]), [100, 0, 0, 100], "the defaults change nothing");
        let white = RasterEffectsSettings { background: Background::White, ..d.clone() };
        assert_eq!(finish(white.clone(), [0, 0, 0, 0]), [255, 255, 255, 255]);
        assert_eq!(finish(white.clone(), [100, 0, 0, 100]), [255, 155, 155, 255]);
        let masked = RasterEffectsSettings { clipping_mask: true, ..white };
        assert_eq!(finish(masked, [0, 0, 0, 0]), [0, 0, 0, 0]);
        let gray = RasterEffectsSettings { color_model: RasterColorModel::Grayscale, ..d.clone() };
        assert_eq!(finish(gray, [255, 0, 0, 255]), [54, 54, 54, 255]);
        let bitmap = RasterEffectsSettings { color_model: RasterColorModel::Bitmap, background: Background::White, ..d };
        assert_eq!(finish(bitmap.clone(), [255, 0, 0, 255]), [0, 0, 0, 255]);
        assert_eq!(finish(bitmap, [0, 255, 0, 255]), [255, 255, 255, 255]);
    }

    #[test]
    fn a_white_background_covers_ink_pixels_as_it_covers_colors() {
        let coverage = |s: &RasterEffectsSettings| {
            let mut alpha = [0, 100, 255];
            s.finish_coverage(&mut alpha);
            alpha
        };
        let white = RasterEffectsSettings { background: Background::White, ..Default::default() };
        let masked = RasterEffectsSettings { clipping_mask: true, ..white.clone() };
        let clear = RasterEffectsSettings { clipping_mask: true, ..Default::default() };
        assert_eq!((coverage(&clear), coverage(&white), coverage(&masked)), ([0, 100, 255], [255; 3], [0, 255, 255]));
    }

    /// Bitmap on a transparent background leaves opaque black and clear pixels only.
    #[test]
    fn a_transparent_bitmap_is_black_and_clear() {
        let bitmap = |px| finish(RasterEffectsSettings { color_model: RasterColorModel::Bitmap, ..Default::default() }, px);
        assert_eq!(bitmap([255; 4]), [0; 4], "white");
        assert_eq!(bitmap([255, 0, 0, 255]), [0, 0, 0, 255], "red is dark");
        assert_eq!(bitmap([0, 255, 0, 255]), [0; 4], "green is light");
        assert_eq!(bitmap([0, 0, 0, 127]), [0; 4], "black just below 50% alpha");
        assert_eq!(bitmap([0, 0, 0, 128]), [0, 0, 0, 255], "black just above 50% alpha");
        assert_eq!(bitmap([128; 4]), [0; 4], "white just above 50% alpha");
        assert_eq!(bitmap([0; 4]), [0; 4], "nothing");
    }

    /// Bitmap on a white background leaves black and white pixels only, also where the art covers
    /// part of a pixel; a clipping mask keeps what it doesn't cover clear.
    #[test]
    fn a_white_bitmap_is_black_and_white_where_the_art_covers_part_of_a_pixel() {
        let white = RasterEffectsSettings { color_model: RasterColorModel::Bitmap, background: Background::White, ..Default::default() };
        let masked = RasterEffectsSettings { clipping_mask: true, ..white.clone() };
        for s in [white.clone(), masked.clone()] {
            assert_eq!(finish(s.clone(), [0, 0, 0, 127]), [255; 4], "{s:?}");
            assert_eq!(finish(s.clone(), [0, 0, 0, 128]), [0, 0, 0, 255], "{s:?}");
            assert_eq!(finish(s.clone(), [128; 4]), [255; 4], "{s:?}");
        }
        assert_eq!((finish(white, [0; 4]), finish(masked, [0; 4])), ([255; 4], [0; 4]));
    }

    #[test]
    fn partial_settings_fill_in_the_rest() {
        let s: RasterEffectsSettings = serde_json::from_str(r#"{"background":"white"}"#).unwrap();
        assert_eq!(s, RasterEffectsSettings { background: Background::White, ..Default::default() });
    }
}
