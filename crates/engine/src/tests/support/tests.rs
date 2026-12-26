// Shared synthetic tagged image fixture for the image-to-vector color guards.
pub(crate) const TAGGED_INK: [u8; 3] = [140, 75, 60];

pub(crate) fn prophoto_png(width: u32, height: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
    use image::ImageEncoder as _;
    use vectorcraft_color::cms;

    let pixels = image::RgbaImage::from_fn(width, height, |x, y| image::Rgba(pixel(x, y)));
    let mut png = Vec::new();
    let mut encoder = image::codecs::png::PngEncoder::new(&mut png);
    encoder.set_icc_profile(cms::icc_bytes(cms::PROPHOTO_RGB).unwrap().to_vec()).unwrap();
    image::DynamicImage::ImageRgba8(pixels).write_with_encoder(encoder).unwrap();
    png
}

pub(crate) fn tagged_working_display(blob: &vectorcraft_doc::ImageBlob) -> [f32; 3] {
    use vectorcraft_color::cms::{self, IccProfile, Intent, ProfileKind};

    let (_, bytes, kind) = blob.grid_samples_with_profile(1, 1).unwrap();
    assert_eq!(kind, ProfileKind::Rgb);
    let bytes = bytes.expect("placement retained the ICC profile");
    assert_eq!(bytes[..], cms::icc_bytes(cms::PROPHOTO_RGB).unwrap()[..]);
    assert!(vectorcraft_doc::cmyk::valid_icc(&bytes, *b"RGB "));
    let source = IccProfile::from_bytes(None, &bytes).unwrap();
    assert_eq!(cms::active().uses_rgb_icc(&source), cms::active_settings().rgb == cms::PROPHOTO_RGB);
    let native = TAGGED_INK.map(|v| f32::from(v) / 255.0);
    let shown = source.to_srgb_into(&native, Intent::RelativeColorimetric).unwrap();
    assert!(shown.iter().zip(native).any(|(a, b)| (a - b).abs() > 5.0 / 255.0));
    shown
}

pub(crate) fn assert_tagged_ink(color: vectorcraft_color::Color, expected: [f32; 3]) {
    use vectorcraft_color::Color;

    let shown = color.to_rgb();
    assert!(shown.iter().zip(expected).all(|(a, b)| (a - b).abs() <= 2.0 / 255.0), "{shown:?} vs {expected:?}");
    let Color::Rgb { r, g, b } = color else { panic!("expected working RGB") };
    if vectorcraft_color::cms::active_settings().rgb == vectorcraft_color::cms::PROPHOTO_RGB {
        let native = TAGGED_INK.map(|v| f32::from(v) / 255.0);
        assert!([r, g, b].iter().zip(native).all(|(a, b)| (a - b).abs() <= 1.0 / 25_500.0), "working RGB: {color:?} vs {native:?}");
    }
}
