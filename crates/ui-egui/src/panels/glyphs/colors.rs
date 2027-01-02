//! The cells of glyphs with colors of their own: color bitmaps, COLR layers and SVG documents, drawn
//! as type on the canvas draws them, with the text color where a glyph uses it.

use craft_geom::{Affine, Rect};
use egui::{Color32, ColorImage};
use vectorcraft_color::Color;
use vectorcraft_doc::{Document, Node};
use vectorcraft_text::{ColourContent, FontDb, FontFace, GlyphImage};

/// Glyph `gid` of `face` in its own colors, in a square of `px` pixels: `ink` where it paints with
/// the text color, and all of it in `ink` when its colors do not read and type draws its outline.
pub(super) fn image(face: &FontFace, gid: u32, px: u32, ink: Color32) -> ColorImage {
    let px = px.clamp(1, 1024);
    let at = super::cell_placement(face, gid, px);
    // A document's color has no opacity.
    let [r, g, b, _] = ink.to_srgba_unmultiplied().map(|v| f32::from(v) / 255.0);
    match FontDb::global().colour_content(face, gid, Color::from_display_rgb([r, g, b])) {
        Some(ColourContent::Art(art)) => art_image(&art, art.visual_bounds().map_or(at, |bounds| inside_cell(at, bounds, px)), px),
        Some(ColourContent::Image(image)) => bitmap_image(&image, inside_cell(at, image.xf.transform_rect_bbox(image.rect()), px), px),
        None => super::outline_image(face, gid, px, ink),
    }
}

/// `at` moved, and made smaller where it must be, so that `bounds` (font units) lies in the square of
/// `px` pixels: color art can reach past the font's ascent, descent and advance.
fn inside_cell(at: Affine, bounds: Rect, px: u32) -> Affine {
    let side = f64::from(px);
    let placed = at.transform_rect_bbox(bounds);
    let size = placed.width().max(placed.height());
    if !(placed.is_finite() && size.is_finite()) {
        return at;
    }
    let at = if size > side { Affine::scale_about(side / size, (side / 2.0, side / 2.0)) * at } else { at };
    let placed = at.transform_rect_bbox(bounds);
    let shift = |low: f64, high: f64| if low < 0.0 { -low } else { (side - high).min(0.0) };
    Affine::translate((shift(placed.x0, placed.x1), shift(placed.y0, placed.y1))) * at
}

/// The square of `px` pixels with nothing in it.
fn blank(px: u32) -> ColorImage {
    ColorImage::filled([px as usize, px as usize], Color32::TRANSPARENT)
}

/// `art`, a glyph's art in font units, placed by `at` in a square of `px` pixels.
fn art_image(art: &Node, at: Affine, px: u32) -> ColorImage {
    let side = f64::from(px);
    let mut doc = Document::new(side, side);
    let mut art = art.clone();
    doc.set_fresh_id(&mut art);
    art.transform(at, true);
    let layer = doc.layers.first().map(|l| l.id);
    if doc.insert(layer, 0, art).is_err() {
        return blank(px);
    }
    crate::graphics::art_region(&doc, Rect::new(0.0, 0.0, side, side), 1.0)
}

/// `image`, a glyph's bitmap, placed by `at` (font units to pixels) in a square of `px` pixels. The
/// decoded pixels are not kept: a scroll through an emoji font reads thousands of glyphs once each. A
/// bitmap that does not decode leaves the square clear, as type draws nothing for it.
fn bitmap_image(image: &GlyphImage, at: Affine, px: u32) -> ColorImage {
    // The pixels as they are stored, which the glyph's size and place are for.
    let options = craft_image_codecs::DecodeOptions { keep_orientation: true, ..Default::default() };
    let Ok(decoded) = craft_image_codecs::decode_as_with(craft_image_codecs::Format::Png, &image.blob.bytes, &options) else { return blank(px) };
    let (width, height) = (decoded.width() as usize, decoded.height() as usize);
    let pixels = decoded.to_rgba8();
    let pixels = pixels.as_chunks::<4>().0;
    if width == 0 || pixels.len() != width * height {
        return blank(px);
    }
    // A glyph's bitmap is placed upright and never turned, but it can be mirrored left to right.
    let [sx, _, _, sy, left, top] = (at * image.xf).as_coeffs();
    let mut columns = samples(px, width, left.min(left + width as f64 * sx), sx.abs());
    if sx < 0.0 {
        columns.iter_mut().flatten().for_each(|(x, _)| *x = width - 1 - *x);
    }
    let rows = samples(px, height, top, sy);
    let mut out = blank(px);
    for (cell, (row, column)) in out.pixels.iter_mut().zip(rows.iter().flat_map(|row| columns.iter().map(move |column| (row, column)))) {
        // Red, green and blue times alpha, and alpha, so that clear pixels add no color.
        let mut sum = [0.0; 4];
        for (y, down) in row {
            for (x, across) in column {
                let [r, g, b, a] = pixels[y * width + x].map(f64::from);
                let share = down * across;
                for (total, part) in sum.iter_mut().zip([r * a / 255.0, g * a / 255.0, b * a / 255.0, a]) {
                    *total += part * share;
                }
            }
        }
        let [r, g, b, a] = sum.map(|v| v.round().clamp(0.0, 255.0) as u8);
        *cell = Color32::from_rgba_premultiplied(r, g, b, a);
    }
    out
}

/// For each of `px` pixels in a line, the pixels of an image line of `len` pixels it shows and the
/// share of each. The image starts at `start` and each of its pixels is `scale` pixels long. A
/// pixel shows the mean of what it covers, at least one image pixel wide, so an enlarged image
/// blends from pixel to pixel. The shares add up to the part of the pixel that the image covers.
fn samples(px: u32, len: usize, start: f64, scale: f64) -> Vec<Vec<(usize, f64)>> {
    if !(scale.is_finite() && scale > 0.0 && start.is_finite()) {
        return vec![vec![]; px as usize];
    }
    let end = start + len as f64 * scale;
    let reach = (1.0 / scale).max(1.0);
    (0..px)
        .map(|i| {
            let pixel = f64::from(i);
            let covered = (end.min(pixel + 1.0) - start.max(pixel)).max(0.0);
            let middle = (pixel + 0.5 - start) / scale;
            let (from, to) = (middle - reach / 2.0, middle + reach / 2.0);
            // The casts put a place before the image at its first pixel.
            let shown = from.floor() as usize..(to.ceil() as usize).min(len);
            let shares: Vec<_> = shown.map(|at| (at, (to.min(at as f64 + 1.0) - from.max(at as f64)).max(0.0))).collect();
            let total: f64 = shares.iter().map(|share| share.1).sum();
            if covered <= 0.0 || total <= 0.0 {
                return vec![];
            }
            shares.into_iter().map(|(at, share)| (at, share / total * covered)).collect()
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A shrunk line averages what each pixel covers and an enlarged one blends two pixels. The part of
    /// a pixel beside the image is clear, and a scale that is no length shows nothing.
    #[test]
    fn samples_average_when_shrunk_and_blend_when_enlarged() {
        assert_eq!(samples(2, 4, 0.0, 0.5), [vec![(0, 0.5), (1, 0.5)], vec![(2, 0.5), (3, 0.5)]]);
        assert_eq!(samples(4, 2, 0.0, 2.0)[1], [(0, 0.75), (1, 0.25)]);
        assert_eq!(samples(3, 1, 1.5, 1.0), [vec![], vec![(0, 0.5)], vec![(0, 0.5)]]);
        assert_eq!(samples(3, 1, 1.0, 4.0), [vec![], vec![(0, 1.0)], vec![(0, 1.0)]], "nothing shows beside an enlarged image");
        for scale in [0.0, f64::NAN, f64::INFINITY] {
            assert_eq!(samples(2, 4, 0.0, scale), [vec![], vec![]], "{scale}");
        }
    }

    /// Art past the cell's edge is moved into it, larger art is made smaller too, and art that lies in
    /// the cell stays where it is.
    #[test]
    fn art_past_the_cell_is_brought_inside() {
        let at = Affine::translate((4.0, 4.0));
        assert_eq!(inside_cell(at, Rect::new(0.0, 0.0, 6.0, 6.0), 10), at, "inside the cell");
        let moved = inside_cell(at, Rect::new(-5.0, 0.0, 1.0, 8.0), 10).transform_rect_bbox(Rect::new(-5.0, 0.0, 1.0, 8.0));
        assert_eq!(moved, Rect::new(0.0, 2.0, 6.0, 10.0), "moved at its own size");
        let fitted = inside_cell(at, Rect::new(0.0, 0.0, 40.0, 20.0), 10).transform_rect_bbox(Rect::new(0.0, 0.0, 40.0, 20.0));
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        assert!(near(fitted.x0, 0.0) && near(fitted.x1, 10.0) && near(fitted.height(), 5.0), "{fitted:?}");
        assert!(fitted.y0 >= -1e-9 && fitted.y1 <= 10.0 + 1e-9, "{fitted:?}");
    }

    /// Clear pixels of a bitmap add no color to those beside them, and pixels past the cell are cut off.
    #[test]
    fn a_bitmap_is_averaged_by_its_alpha() {
        let half = [vec![200, 100, 50, 255], vec![255, 255, 255, 0]].concat().repeat(2);
        let png = {
            let picture = image::RgbaImage::from_raw(2, 2, half).unwrap();
            let mut bytes = std::io::Cursor::new(Vec::new());
            picture.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
            bytes.into_inner()
        };
        let glyph = GlyphImage { blob: vectorcraft_doc::ImageBlob::png(png), width: 2, height: 2, xf: Affine::IDENTITY, from_other_glyph: false };
        let one = bitmap_image(&glyph, Affine::scale(0.5), 1);
        assert_eq!(one.pixels, [Color32::from_rgba_premultiplied(100, 50, 25, 128)], "half covered in the one color");
        let cut = bitmap_image(&glyph, Affine::translate((-1.0, 0.0)), 2);
        assert_eq!(cut.pixels, [Color32::TRANSPARENT; 4], "the opaque column lies outside the cell");
    }

    /// A PNG glyph keeps its red and blue halves in their stored places even with EXIF orientation 3.
    #[test]
    fn a_bitmap_keeps_its_stored_orientation() {
        use image::ImageEncoder as _;

        let (red, blue) = ([255, 0, 0, 255], [0, 0, 255, 255]);
        let mut png = Vec::new();
        let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
        // A little-endian TIFF directory with one SHORT entry: Orientation (0x0112) = 3.
        let exif = b"II\x2a\0\x08\0\0\0\x01\0\x12\x01\x03\0\x01\0\0\0\x03\0\0\0\0\0\0\0";
        encoder.set_exif_metadata(exif.to_vec()).unwrap();
        encoder.write_image(&[red, blue, red, blue].concat(), 2, 2, image::ExtendedColorType::Rgba8).unwrap();
        let upright = craft_image_codecs::decode_as(craft_image_codecs::Format::Png, &png).unwrap();
        assert_eq!(upright.to_rgba8(), [blue, red, blue, red].concat(), "default decoding swaps the halves");

        let glyph = GlyphImage { blob: vectorcraft_doc::ImageBlob::png(png), width: 2, height: 2, xf: Affine::IDENTITY, from_other_glyph: false };
        let drawn = bitmap_image(&glyph, Affine::IDENTITY, 2);
        assert_eq!(drawn.pixels, [Color32::RED, Color32::BLUE, Color32::RED, Color32::BLUE]);
        let mirrored = bitmap_image(&glyph, Affine::new([-1.0, 0.0, 0.0, 1.0, 2.0, 0.0]), 2);
        assert_eq!(mirrored.pixels, [Color32::BLUE, Color32::RED, Color32::BLUE, Color32::RED], "mirrored in its own box");
    }
}
