//! The part of a black-and-white picture that its box in a FreeHand drawing holds. The box of most of
//! these pictures is that of their black dots, without the white border around them.

use std::cell::OnceCell;

use image::{DynamicImage, ImageBuffer, Pixel, Primitive};
use kurbo::{Affine, Point, Rect};
use vectorcraft_doc::{ImageBlob, decode};
use vectorcraft_freehand::Room;

use crate::pcxread;

/// A black-and-white picture stored in the drawing.
pub(super) struct Bilevel {
    /// The resolution in the axes of the picture as the file stores it.
    ppi: (f64, f64),
    /// The bounds of the dots in the pixels as the file stores them, looked for once.
    dots: OnceCell<Dots>,
}

/// The bounds of the dots of a picture, `None` when it has none, or a warning that says why they are
/// not known.
type Dots = Result<Option<Rect>, &'static str>;

const UNKNOWN: &str = "the black dots of a black-and-white image could not be found, so it can be out of place";

impl Bilevel {
    /// `file`, a gray picture, as a black-and-white one. `None` for a picture of more tones and for
    /// one without a resolution, whose box cannot be compared with its pixels.
    pub(super) fn of(file: &[u8]) -> Option<Self> {
        let one_bit = if pcxread::is_pcx(file) {
            pcxread::is_one_bit(file)
        } else if file.starts_with(b"BM") {
            bmp_bit_count(file) == Some(1)
        } else {
            craft_image_codecs::inspect_raster(file).ok().flatten().is_some_and(|info| info.bits_per_sample == 1)
        };
        let ppi = one_bit.then(|| crate::ppi::resolution(file)).flatten()?;
        Some(Self { ppi, dots: OnceCell::new() })
    }

    /// The part of the picture that a box of `size` points holds, when that is the bounds of its dots
    /// and not the whole picture, both in the unit square of the picture as the file stores it. `blob`
    /// is the picture of `width` by `height` pixels as it is shown, and `turn` goes from it to the stored
    /// one. `room` gives the memory to decode it.
    pub(super) fn boxed_part(&self, size: [f64; 2], blob: &ImageBlob, (width, height): (u32, u32), turn: Affine, room: &mut Room) -> Dots {
        let shown = Affine::scale_non_uniform(f64::from(width), f64::from(height));
        // The turns are quarter turns and reflections, so a rectangle stays one.
        let quarter = turn.as_coeffs()[0].abs() < 0.5;
        let (w, h) = if quarter { (height, width) } else { (width, height) };
        let stored = Affine::scale_non_uniform(f64::from(w), f64::from(h));
        let counted = [size[0] * self.ppi.0 / 72.0, size[1] * self.ppi.1 / 72.0];
        if same(counted[0], f64::from(w)) && same(counted[1], f64::from(h)) {
            return Ok(None);
        }
        let as_stored = |dots| (stored * turn * shown.inverse()).transform_rect_bbox(dots);
        let look = || Ok(dot_bounds(blob, room)?.map(as_stored));
        let dots = (*self.dots.get_or_init(look))?;
        let part = dots.and_then(|dots| counted_dots(counted, dots));
        Ok(part.map(|part| stored.inverse().transform_rect_bbox(part)))
    }
}

/// The stored bit count of a BMP. The core header has 16-bit dimensions and no resolution.
fn bmp_bit_count(file: &[u8]) -> Option<u16> {
    let size = u32::from_le_bytes(file.get(14..18)?.try_into().ok()?);
    let field = match size {
        12 => 24..26,
        40.. => 28..30,
        _ => return None,
    };
    Some(u16::from_le_bytes(file.get(field)?.try_into().ok()?))
}

/// Whether `counted` pixels, computed from points, are `pixels`.
fn same(counted: f64, pixels: f64) -> bool {
    (counted - pixels).abs() <= 0.5
}

/// The pixels that a box of `counted` pixels holds: `dots`, the bounds of the dots, or those bounds up
/// to the end of the byte that holds the last column. `None` when the box is another part.
fn counted_dots(counted: [f64; 2], dots: Rect) -> Option<Rect> {
    if !same(counted[1], dots.height().round()) {
        return None;
    }
    let (left, right) = (dots.x0.round(), dots.x1.round());
    let byte_end = (right / 8.0).ceil() * 8.0;
    let right = [right, byte_end].into_iter().find(|end| same(counted[0], end - left))?;
    Some(Rect::new(left, dots.y0.round(), right, dots.y1.round()))
}

/// The bounds of the dark pixels of the black-and-white picture `blob`. An error when it cannot be
/// decoded within its allowance.
fn dot_bounds(blob: &ImageBlob, room: &mut Room) -> Dots {
    let bytes = &blob.bytes;
    let format = craft_image_codecs::detect(bytes).ok_or(UNKNOWN)?;
    let (width, height, per_pixel) = decode::decoded_layout(bytes, format).ok_or(UNKNOWN)?;
    let count = u64::from(width) * u64::from(height);
    let allowance = vectorcraft_doc::raster_allowance(bytes);
    // The decode limit covers both the samples and their RGBA size.
    if count.saturating_mul(per_pixel.max(4)) > allowance {
        return Err(UNKNOWN);
    }
    room.take(count.saturating_mul(per_pixel)).map_err(|_| UNKNOWN)?;
    let (pixels, _) = decode::decode_image(format, bytes, allowance).map_err(|_| UNKNOWN)?;
    use DynamicImage as D;
    Ok(match &pixels {
        D::ImageLuma8(pixels) => scan_dots(pixels, 128),
        D::ImageLumaA8(pixels) => scan_dots(pixels, 128),
        D::ImageRgb8(pixels) => scan_dots(pixels, 128),
        D::ImageRgba8(pixels) => scan_dots(pixels, 128),
        D::ImageLuma16(pixels) => scan_dots(pixels, 32768),
        D::ImageLumaA16(pixels) => scan_dots(pixels, 32768),
        D::ImageRgb16(pixels) => scan_dots(pixels, 32768),
        D::ImageRgba16(pixels) => scan_dots(pixels, 32768),
        _ => return Err(UNKNOWN),
    })
}

/// Scan the decoded rows in place, using each pixel's gray level and alpha.
fn scan_dots<P: Pixel>(pixels: &ImageBuffer<P, Vec<P::Subpixel>>, midpoint: P::Subpixel) -> Option<Rect> {
    let dark = |pixel: &P| {
        let [level, alpha] = pixel.to_luma_alpha().0;
        level < midpoint && alpha != P::Subpixel::DEFAULT_MIN_VALUE
    };
    let mut bounds: Option<Rect> = None;
    for (y, mut row) in pixels.rows().enumerate() {
        let Some((first, last)) = row.clone().position(dark).zip(row.rposition(dark)) else { continue };
        let row = Rect::from_points(Point::new(first as f64, y as f64), Point::new((last + 1) as f64, (y + 1) as f64));
        bounds = Some(bounds.map_or(row, |bounds| bounds.union(row)));
    }
    bounds
}

#[cfg(test)]
mod tests {
    use vectorcraft_freehand::Limits;

    use super::*;

    /// The box is the bounds of the dots, to the pixel, or ends with the byte of the last column.
    #[test]
    fn a_box_holds_the_dots_or_the_bytes_up_to_the_last_one() {
        let dots = Rect::new(11.0, 7.0, 21.0, 12.0);
        assert_eq!(counted_dots([10.0, 5.0], dots), Some(dots));
        assert_eq!(counted_dots([10.5, 5.5], dots), Some(dots));
        assert_eq!(counted_dots([13.0, 5.0], dots), Some(Rect { x1: 24.0, ..dots }));
        for other in [[10.6, 5.0], [11.0, 5.0], [9.0, 5.0], [10.0, 6.0], [21.0, 5.0]] {
            assert_eq!(counted_dots(other, dots), None, "{other:?}");
        }
    }

    #[test]
    fn a_full_width_box_can_hold_just_the_dots() {
        let mut png = Vec::new();
        let pixels = image::GrayImage::from_fn(8, 4, |_, y| image::Luma([if y == 1 || y == 2 { 0 } else { 255 }]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let picture = Bilevel { ppi: (72.0, 72.0), dots: OnceCell::new() };
        let mut room = Room::new(&Limits::default());
        let part = picture.boxed_part([8.0, 2.0], &ImageBlob::png(png), (8, 4), Affine::IDENTITY, &mut room);
        assert_eq!(part, Ok(Some(Rect::new(0.0, 0.25, 1.0, 0.75))));
    }

    #[test]
    fn bmp_bit_count_depends_on_the_header_size() {
        let mut bmp = [0; 54];
        bmp[..2].copy_from_slice(b"BM");
        bmp[24..26].copy_from_slice(&1u16.to_le_bytes());
        bmp[28..30].copy_from_slice(&8u16.to_le_bytes());
        for (size, len, expected) in [(12u32, 26, Some(1)), (40, 54, Some(8)), (16, 54, None), (40, 29, None)] {
            bmp[14..18].copy_from_slice(&size.to_le_bytes());
            assert_eq!(bmp_bit_count(&bmp[..len]), expected, "{size}-byte header in {len} bytes");
        }
    }

    #[test]
    fn a_white_picture_has_no_dots() {
        let mut room = Room::new(&Limits::default());
        let mut level = |level: u8| {
            let mut png = Vec::new();
            let pixels = image::GrayImage::from_pixel(3, 2, image::Luma([level]));
            pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
            dot_bounds(&ImageBlob::png(png), &mut room)
        };
        assert_eq!((level(255), level(0)), (Ok(None), Ok(Some(Rect::new(0.0, 0.0, 3.0, 2.0)))));
        assert_eq!(dot_bounds(&ImageBlob::png(vec![1, 2, 3]), &mut room), Err(UNKNOWN));
    }

    #[test]
    fn a_png_with_cut_off_pixels_has_unknown_dots() {
        let mut png = Vec::new();
        let pixels = image::GrayImage::from_pixel(3, 2, image::Luma([0]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let data_start = png.windows(4).position(|kind| kind == b"IDAT").unwrap() + 4;
        png.truncate(data_start + 1);
        let format = craft_image_codecs::detect(&png).unwrap();
        assert_eq!(decode::decoded_layout(&png, format), Some((3, 2, 1)));
        let mut room = Room::new(&Limits::default());
        assert_eq!(dot_bounds(&ImageBlob::png(png), &mut room), Err(UNKNOWN));
    }

    #[test]
    fn transparent_rgba_pixels_are_not_dots() {
        let pixels = image::RgbaImage::from_raw(2, 1, vec![0, 0, 0, 0, 0, 0, 0, 255]).unwrap();
        assert_eq!(scan_dots(&pixels, 128), Some(Rect::new(1.0, 0.0, 2.0, 1.0)));
    }

    #[test]
    fn gray16_dots_are_below_the_midpoint() {
        let pixels = ImageBuffer::<image::Luma<u16>, _>::from_raw(2, 1, vec![32767, 32768]).unwrap();
        assert_eq!(scan_dots(&pixels, 32768), Some(Rect::new(0.0, 0.0, 1.0, 1.0)));
    }

    #[test]
    fn transparent_black_pixels_are_not_dots() {
        let pixels = image::GrayAlphaImage::from_fn(3, 2, |x, y| match (x, y) {
            (1, 0) => image::LumaA([0, 1]),
            (1, 1) => image::LumaA([255, 255]),
            _ => image::LumaA([0, 0]),
        });
        let mut png = Vec::new();
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let blob = ImageBlob::png(png);
        let dots = Some(Rect::new(1.0, 0.0, 2.0, 1.0));
        for (unasked, expected) in [(12, Ok(dots)), (11, Err(UNKNOWN))] {
            let mut room = Room::new(&Limits { unasked, more_memory: |_| false, ..Limits::default() });
            assert_eq!(dot_bounds(&blob, &mut room), expected);
        }
    }

    /// The pixels are looked at only when the box is not the whole picture.
    #[test]
    fn a_picture_that_cannot_be_looked_through_says_so_unless_its_box_is_all_of_it() {
        let picture = Bilevel { ppi: (72.0, 72.0), dots: OnceCell::new() };
        let mut room = Room::new(&Limits::default());
        let mut part = |size| picture.boxed_part(size, &ImageBlob::png(vec![1, 2, 3]), (30, 20), Affine::IDENTITY, &mut room);
        assert_eq!([part([30.0, 20.0]), part([10.0, 5.0]), part([10.0, 5.0])], [Ok(None), Err(UNKNOWN), Err(UNKNOWN)]);
    }

    /// The memory for the pixels is asked for once, before they are decoded.
    #[test]
    fn looking_for_the_dots_needs_the_memory_for_the_pixels() {
        let mut png = Vec::new();
        let pixels = image::GrayImage::from_fn(30, 20, |x, y| image::Luma([if x < 10 && y < 5 { 0 } else { 255 }]));
        pixels.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
        let blob = ImageBlob::png(png);
        vectorcraft_doc::with_max_raster_alloc(2399, || {
            let picture = Bilevel { ppi: (72.0, 72.0), dots: OnceCell::new() };
            let mut room = Room::new(&Limits { unasked: 0, more_memory: |_| false, ..Limits::default() });
            assert_eq!(picture.boxed_part([10.0, 5.0], &blob, (30, 20), Affine::IDENTITY, &mut room), Err(UNKNOWN));
            assert!(room.check().is_ok());
        });
        for (unasked, found) in [(600, Ok(Some(Rect::new(0.0, 0.0, 10.0, 5.0)))), (599, Err(UNKNOWN))] {
            let picture = Bilevel { ppi: (72.0, 72.0), dots: OnceCell::new() };
            let mut room = Room::new(&Limits { unasked, more_memory: |_| false, ..Limits::default() });
            for _ in 0..2 {
                let part = picture.boxed_part([10.0, 5.0], &blob, (30, 20), Affine::IDENTITY, &mut room);
                // The part is in a unit square.
                let pixels = part.map(|part| part.map(|part| Affine::scale_non_uniform(30.0, 20.0).transform_rect_bbox(part).round()));
                assert_eq!(pixels, found, "{unasked}");
            }
            assert_eq!(room.check().is_ok(), found.is_ok(), "{unasked}");
        }
    }

    #[test]
    fn a_bordered_bmp_is_black_and_white_only_at_one_bit() {
        let mut bmp =
            craft_image_codecs::encode_bmp_indexed_with_dpi(3, 3, &[1, 1, 1, 1, 0, 1, 1, 1, 1], &[[0; 3], [255; 3]], Some((72.0, 72.0))).unwrap();
        assert!(Bilevel::of(&bmp).is_none());
        // Both depths use four bytes per row. Pack each row into its first byte.
        let offset = u32::from_le_bytes(bmp[10..14].try_into().unwrap()) as usize;
        bmp[28..30].copy_from_slice(&1u16.to_le_bytes());
        bmp.get_mut(offset..).unwrap().copy_from_slice(&[0xe0, 0, 0, 0, 0xa0, 0, 0, 0, 0xe0, 0, 0, 0]);
        assert!(Bilevel::of(&bmp).is_some());

        let blob = ImageBlob::new("image/bmp", bmp);
        let dots = Some(Rect::new(1.0, 1.0, 2.0, 2.0));
        for (unasked, expected) in [(27, Ok(dots)), (26, Err(UNKNOWN))] {
            let mut room = Room::new(&Limits { unasked, more_memory: |_| false, ..Limits::default() });
            assert_eq!(dot_bounds(&blob, &mut room), expected);
        }
    }

    /// A PCX file of 30 by 20 pixels with `planes` planes of one bit, at 100 by 200 ppi.
    #[test]
    fn a_pcx_file_of_one_plane_of_one_bit_is_black_and_white() {
        let pcx = |planes: u8| {
            let mut file = vec![0; 128];
            file[..16].copy_from_slice(&[0x0a, 5, 1, 1, 0, 0, 0, 0, 29, 0, 19, 0, 100, 0, 200, 0]);
            file[65] = planes;
            file
        };
        assert_eq!(Bilevel::of(&pcx(1)).map(|picture| picture.ppi), Some((100.0, 200.0)));
        assert!(Bilevel::of(&pcx(4)).is_none());
        assert!(!pcxread::is_one_bit(&pcx(1)[..65]));
    }
}
