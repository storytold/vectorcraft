//! The VectorCraft brand mark: the app icon (the engraved dragon, `assets/app-icon/`, see its
//! README). The PNG carries the icon's rounded corners; it is decoded once and shared by the app
//! bar's `Picture`, which takes it at the size it is drawn ([`image_at`]), and the About box.
//!
//! The ArtCraft mark (`docs/brand/`) is a trademark that is shown only as supplied, in blue or in
//! black. [`ArtcraftMark`] draws it.

use std::sync::{Arc, OnceLock};

use craft::theme::{Contrast, Rgba, contrast_ratio, non_text_contrast_min};
use craft::ui::contract::MemoProps;
use craft::ui::primitives::{Glyph, Revision, TextureStore, TextureStoreOptions};
use craft::ui::style::UiTokens;
use egui::{Color32, ColorImage, Painter, Pos2, Rect, Vec2};

/// 128 px: sharp at 44 pt on a 2× display.
const ICON_PNG: &[u8] = include_bytes!("../../../assets/app-icon/hicolor/128x128/apps/ai.storyteller.vectorcraft.png");

/// The key a `Picture` stores the brand mark's texture under.
pub(crate) const BRAND_KEY: u64 = 0x5643_4252_414e_4421;

/// The store that holds the ArtCraft mark's texture for each color and size it is drawn at.
const ARTCRAFT_MARK_STORE: &str = "artcraft-mark";

/// The colors the ArtCraft mark is supplied in, each 1024 px square on a transparent ground.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum MarkColor {
    Blue,
    Black,
}

impl MarkColor {
    /// Blue, or black on a ground where blue has too little contrast for a control and black has more. On a dark gray
    /// ground neither reaches that contrast, and blue is the better of the two.
    fn on(ground: Rgba) -> MarkColor {
        let contrast = |mark: MarkColor| contrast_ratio(mark.ink(), ground);
        let blue = contrast(MarkColor::Blue);
        if blue < non_text_contrast_min(Contrast::Standard) && contrast(MarkColor::Black) > blue { MarkColor::Black } else { MarkColor::Blue }
    }

    /// The color of the file's solid pixels.
    fn ink(self) -> Rgba {
        match self {
            MarkColor::Blue => Rgba::rgb(0x4e, 0x7b, 0xfb),
            MarkColor::Black => Rgba::rgb(0x0b, 0x0b, 0x0c),
        }
    }

    fn png(self) -> &'static [u8] {
        match self {
            MarkColor::Blue => include_bytes!("../../../docs/brand/artcraft-mark.png"),
            MarkColor::Black => include_bytes!("../../../docs/brand/artcraft-mark-black.png"),
        }
    }
}

/// The pixels of a PNG (one transparent pixel if it couldn't be decoded, which tests rule out).
fn decode(png: &[u8]) -> ColorImage {
    decoded(png).unwrap_or_else(|| ColorImage::filled([1, 1], Color32::TRANSPARENT))
}

/// The pixels of a PNG; `None` for a file that is not one.
pub(crate) fn decoded(png: &[u8]) -> Option<ColorImage> {
    let img = craft_image_codecs::decode_as(craft_image_codecs::Format::Png, png).ok()?;
    Some(ColorImage::from_rgba_unmultiplied([img.width() as usize, img.height() as usize], &img.to_rgba8()))
}

/// The brand mark's image, decoded on first use.
pub(crate) fn image() -> Arc<ColorImage> {
    static IMAGE: OnceLock<Arc<ColorImage>> = OnceLock::new();
    IMAGE.get_or_init(|| Arc::new(decode(ICON_PNG))).clone()
}

/// The square `image` scaled to `side` pixels a side, each pixel a weighted average of the area around it.
fn scaled(image: &ColorImage, side: u32) -> ColorImage {
    let [w, h] = image.size;
    let Some(source) = image::RgbaImage::from_raw(w as u32, h as u32, image.as_raw().to_vec()) else { return image.clone() };
    // The pixels are premultiplied, so the transparent ground does not darken the edges.
    let small = image::imageops::resize(&source, side, side, image::imageops::FilterType::Triangle);
    ColorImage::from_rgba_premultiplied([side as usize, side as usize], &small)
}

/// The brand mark's image at `side` pixels a side, for a `Picture` drawn at that size: its texture has no mipmaps.
pub(crate) fn image_at(side: usize) -> ColorImage {
    scaled(&image(), side as u32)
}

/// The ArtCraft mark as the icon of a button on the title bar. The bar's color picks the supplied
/// mark; hover and press leave it as it is, and it never flips. Its texture has one texel for each pixel it covers, because textures have no mipmaps.
#[derive(MemoProps)]
pub(crate) struct ArtcraftMark;

/// The mark the title bar's button shows.
pub(crate) static ARTCRAFT_MARK: ArtcraftMark = ArtcraftMark;

impl Glyph for ArtcraftMark {
    fn paint(&self, painter: &Painter, tokens: &UiTokens, rect: Rect, _color: Color32, _mirrored: bool) {
        let per_point = painter.pixels_per_point();
        let side = (rect.width().min(rect.height()) * per_point).round().max(1.0);
        let corner = (rect.center() * per_point - Vec2::splat(side / 2.0)).round();
        let place = Rect::from_min_size(Pos2::new(corner.x / per_point, corner.y / per_point), Vec2::splat(side / per_point));
        let color = MarkColor::on(tokens.color.surface.background);
        let store = TextureStore::<(MarkColor, u32)>::in_context(painter.ctx(), ARTCRAFT_MARK_STORE, TextureStoreOptions::default());
        let texture = store.get_or_put(painter.ctx(), (color, side as u32), Revision::default(), || scaled(&decode(color.png()), side as u32));
        painter.image(texture.id, place, texture.uv(), Color32::WHITE);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A broken or replaced asset falls back to one transparent pixel, and the bar and About lose
    /// their mark.
    #[test]
    fn the_icon_is_not_the_transparent_fallback() {
        let img = image();
        let [w, h] = img.size;
        assert!(w > 1 && h > 1, "{:?}", img.size);
        let centre = img.pixels[(h / 2) * w + w / 2].a();
        assert_eq!(centre, 255, "the centre is opaque");
        assert!(img.pixels[0].a() < centre, "the rounded corner is more transparent than the centre");
    }

    /// At the title bar's size the icon has the asked side, and averages the pixels it covers: its mean color is the
    /// full image's, which a sample of single pixels misses.
    #[test]
    fn the_icon_scaled_for_the_bar_keeps_its_mean_color() {
        let mean = |image: &ColorImage| {
            let sums =
                image.pixels.iter().fold([0.0_f64; 3], |sum, p| [sum[0] + f64::from(p.r()), sum[1] + f64::from(p.g()), sum[2] + f64::from(p.b())]);
            sums.map(|sum| sum / image.pixels.len() as f64)
        };
        let small = image_at(16);
        assert_eq!(small.size, [16, 16]);
        let (full, small) = (mean(&image()), mean(&small));
        let largest = full.iter().zip(small).map(|(a, b)| (a - b).abs()).fold(0.0, f64::max);
        assert!(largest < 1.5, "{full:?} became {small:?}");
    }

    /// At a size the title bar draws, each supplied mark is still a solid shape in its own color on a clear ground: not
    /// the transparent fallback, and not faded by the scaling.
    #[test]
    fn the_scaled_artcraft_mark_keeps_its_color_and_clear_ground() {
        for color in [MarkColor::Blue, MarkColor::Black] {
            let small = scaled(&decode(color.png()), 40);
            assert_eq!(small.size, [40, 40]);
            assert_eq!(small.pixels[0].a(), 0, "the corner is clear");
            let ink = color.ink();
            let near = |p: &Color32| p.a() == 255 && p.to_array().iter().zip(ink.0).all(|(a, b)| a.abs_diff(b) <= 2);
            assert!(small.pixels.iter().any(near), "{color:?}: no solid pixel in {ink:?}");
        }
    }

    /// The mark is blue on dark and near-white bars, and black on the light gray bars where blue is hard to see. On a
    /// mid gray, where neither reaches a control's contrast, it is the one that contrasts more.
    #[test]
    fn the_artcraft_mark_turns_black_where_blue_is_hard_to_see() {
        let gray = |level| MarkColor::on(Rgba::rgb(level, level, level));
        assert_eq!(gray(0x1e), MarkColor::Blue);
        assert_eq!(gray(0xf4), MarkColor::Blue);
        assert_eq!(gray(0xa8), MarkColor::Black);
        assert_eq!(gray(0x42), MarkColor::Blue);
    }
}
