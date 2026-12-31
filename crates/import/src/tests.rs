//! What the tests of several readers share, and pixels kept as a PNG.

/// Decoded pixels in a buffer longer than they need are kept as the pixels alone.
#[test]
fn pixels_in_a_longer_buffer_are_encoded_without_the_rest() {
    let mut raw: Vec<u8> = (0..24).collect();
    raw.extend([99; 40]);
    let img = image::RgbaImage::from_raw(3, 2, raw).unwrap();
    let stored = crate::load::pixels_png(&image::DynamicImage::ImageRgba8(img)).unwrap();
    let back = image::load_from_memory(&stored.blob.bytes).unwrap().into_rgba8();
    assert_eq!((back.dimensions(), back.into_raw()), ((3, 2), (0..24).collect::<Vec<u8>>()));
}

include!("../../engine/src/tests/support/cmd/fileio/exif_block.rs");
