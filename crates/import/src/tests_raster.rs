//! Images opened as the pixels the image crate reads.

/// File › Open's raster path reads images through craft-image-codecs (#778) as it read them with
/// the image crate: each format the image crate decoded for it (BMP, TGA, TIFF at 8 and 16 bits,
/// gray and color, with and without alpha; a PNG, JPEG, GIF and WebP stored as they are) gives
/// the same size, sample depth and pixels.
#[test]
fn opened_rasters_are_the_pixels_the_image_crate_read() {
    use image::{DynamicImage as D, ImageFormat as F};
    let rgba = image::RgbaImage::from_fn(11, 6, |x, y| image::Rgba([(x * 23) as u8, (y * 41) as u8, ((x ^ y) * 13) as u8, 255 - (x * y * 3) as u8]));
    let deep = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(11, 6, |x, y| {
        image::Rgba([(x * 5_003) as u16, (y * 9_011) as u16, 77, 65_535 - (x * y) as u16])
    });
    let images = [
        D::ImageRgba8(rgba.clone()),
        D::ImageRgb8(D::ImageRgba8(rgba.clone()).to_rgb8()),
        D::ImageLuma8(D::ImageRgba8(rgba.clone()).to_luma8()),
        D::ImageLumaA8(D::ImageRgba8(rgba).to_luma_alpha8()),
        D::ImageRgba16(deep.clone()),
        D::ImageRgb16(D::ImageRgba16(deep.clone()).to_rgb16()),
        D::ImageLuma16(D::ImageRgba16(deep).to_luma16()),
    ];
    let mut checked = 0;
    for img in &images {
        for f in [F::Bmp, F::Tga, F::Tiff, F::Png, F::Jpeg, F::Gif, F::WebP] {
            let mut bytes = Vec::new();
            if img.write_to(&mut std::io::Cursor::new(&mut bytes), f).is_err() {
                continue;
            }
            let what = format!("{f:?} {:?}", img.color());
            let mut want = image::load_from_memory_with_format(&bytes, f).unwrap();
            let opened = super::load::raster_image(&bytes).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!((opened.width, opened.height), (want.width(), want.height()), "{what}");
            if opened.blob.mime != "image/png" {
                // Stored as they are: the file's own bytes.
                assert_eq!(opened.blob.bytes.as_slice(), bytes.as_slice(), "{what}");
                checked += 1;
                continue;
            }
            if f == F::Tga {
                let mut px = want.to_rgba8();
                super::tgaread::fix_alpha(vectorcraft_doc::source::Source::Borrowed(&bytes), &mut px).unwrap();
                want = D::ImageRgba8(px);
            }
            let got = image::load_from_memory_with_format(&opened.blob.bytes, F::Png).unwrap();
            let deep_samples = |c: image::ColorType| c.bytes_per_pixel() > c.channel_count();
            assert_eq!(deep_samples(got.color()), deep_samples(want.color()), "{what}: {:?} {:?}", got.color(), want.color());
            assert_eq!(got.to_rgba16().as_raw(), want.to_rgba16().as_raw(), "{what}");
            checked += 1;
        }
    }
    assert!(checked >= 25, "{checked}");
}

/// An image large enough to be written a band of rows at a time keeps its 16-bit samples, its ICC
/// profile and its resolution, as a small one does.
#[test]
fn a_large_image_keeps_its_samples_profile_and_resolution() {
    use image::ImageDecoder as _;
    let deep = image::ImageBuffer::<image::Rgb<u16>, _>::from_fn(2_401, 2_331, |x, y| {
        image::Rgb([(x * 53) as u16, (y * 91) as u16, ((x * y) % 65_521) as u16])
    });
    let img = image::DynamicImage::ImageRgb16(deep);
    assert!(img.as_bytes().len() > vectorcraft_doc::png_rows::LARGE_IMAGE_BYTES);
    let stored = super::load::as_png(img.clone(), Some(b"a profile".to_vec()), Some((300.0, 150.0))).unwrap();
    assert_eq!((stored.width, stored.height), (2_401, 2_331));
    assert_eq!(super::ppi::resolution(&stored.blob.bytes), Some((300.0, 150.0)));
    let mut png = image::codecs::png::PngDecoder::new(std::io::Cursor::new(&stored.blob.bytes[..])).unwrap();
    assert_eq!(png.icc_profile().unwrap().as_deref(), Some(b"a profile".as_slice()));
    assert!(image::DynamicImage::from_decoder(png).unwrap() == img);
}
