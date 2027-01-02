//! Images in a format browsers don't show are written as PNG with the ICC profile their samples are
//! in, so a viewer that reads the profile shows the colors of the canvas.

use craft_geom::Affine;
use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
use vectorcraft_color::cms;
use vectorcraft_doc::cmyk::Inks;
use vectorcraft_doc::{Document, ImageBlob, ImageObject, Node, NodeKind};
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_svg::{ExportOptions, ImageMode, base64_encode, export_full};

/// Pixels a side of each image.
const SIDE: u32 = 4;

fn wide_gamut() -> Vec<u8> {
    cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec()
}

/// The built-in gray profile with a gamma of 1.0 for its tone curve.
fn linear_gray() -> Vec<u8> {
    let mut icc = cms::icc_bytes(cms::GRAY).unwrap().to_vec();
    let be = |icc: &[u8], at: usize| u32::from_be_bytes(icc[at..at + 4].try_into().unwrap()) as usize;
    let entry = (0..be(&icc, 128)).map(|i| 132 + i * 12).find(|&i| &icc[i..i + 4] == b"kTRC").unwrap();
    let start = be(&icc, entry + 4);
    assert!(be(&icc, entry + 8) >= 14);
    // A curve of one entry is a gamma in unsigned 8.8 fixed point.
    icc[entry + 8..entry + 12].copy_from_slice(&14u32.to_be_bytes());
    icc[start..start + 14].copy_from_slice(b"curv\0\0\0\0\0\0\0\x01\x01\0");
    icc
}

/// An image whose every pixel is `pixel`, one sample a channel of `layout`, 8 bits deep or with
/// `deep` 16.
fn solid(layout: ChannelLayout, pixel: &[u8], deep: bool) -> Image {
    let data = pixel.repeat((SIDE * SIDE) as usize);
    if deep {
        // The low byte differs from the high one, so a sample cut to 8 bits is another number.
        let data: Vec<u16> = data.iter().map(|v| (u16::from(*v) << 8) | 0x35).collect();
        Image::from_u16(SIDE, SIDE, layout, &data).unwrap()
    } else {
        Image::from_u8(SIDE, SIDE, layout, data).unwrap()
    }
}

/// `img` as a TIFF tagged with `icc`.
fn tiff(img: &Image, icc: Option<&[u8]>) -> ImageBlob {
    let img = img.clone().with_icc(icc.map(<[u8]>::to_vec));
    ImageBlob::new("image/tiff", craft_image_codecs::encode(&img, Format::Tiff, &EncodeOptions::default()).unwrap())
}

/// A page the size of `blob`, which covers it.
fn page(blob: ImageBlob) -> Document {
    let mut d = Document::new(f64::from(SIDE), f64::from(SIDE));
    d.images.insert("pic".into(), blob);
    let im =
        ImageObject { key: "pic".into(), width: SIDE, height: SIDE, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
    d.insert(d.default_layer(), 0, n).unwrap();
    d
}

/// The pixels of `d` as the canvas draws them.
fn canvas(d: &Document) -> Vec<u8> {
    let opts = RenderOptions { background: None, artboards: false, ..Default::default() };
    Renderer::new().render(d, SIDE, SIDE, Affine::IDENTITY, &opts).to_straight()
}

/// The PNG `d`'s image is written as, the same one in the SVG and beside it.
fn written(d: &Document) -> ImageBlob {
    let out = export_full(d, &ExportOptions { images: ImageMode::Link, ..Default::default() }, None);
    assert_eq!(out.linked.len(), 1);
    let bytes = out.linked[0].bytes.to_vec();
    let embedded = export_full(d, &ExportOptions::default(), None).svg;
    assert!(embedded.contains(&format!("data:image/png;base64,{}", base64_encode(&bytes))), "{embedded}");
    ImageBlob::png(bytes)
}

/// Gray and RGB TIFFs in a profile of their own, with and without alpha, 8 and 16 bits deep, keep
/// their samples and the profile, one with a perceptual table alone included.
#[test]
fn a_tiff_with_a_profile_is_written_with_it() {
    use ChannelLayout as L;
    let (wide, linear, perceptual) = (wide_gamut(), linear_gray(), vectorcraft_testkit::icc::linear_rgb(b"A2B0"));
    let cases: [(L, &[u8], &[u8]); 5] = [
        (L::Rgb, &[200, 60, 40], &wide),
        (L::Rgba, &[200, 60, 40, 128], &wide),
        (L::Gray, &[90], &linear),
        (L::GrayA, &[90, 128], &linear),
        (L::Rgb, &[200, 60, 40], &perceptual),
    ];
    for (layout, pixel, icc) in cases {
        for deep in [false, true] {
            let img = solid(layout, pixel, deep);
            let d = page(tiff(&img, Some(icc)));
            let shown = canvas(&d);
            let plain = canvas(&page(tiff(&img, None)));
            let moved = shown.iter().zip(&plain).any(|(a, b)| a.abs_diff(*b) > 8);
            assert!(moved, "{layout:?}: the profile moves the color: {:?}, {:?}", &shown[..4], &plain[..4]);

            let blob = written(&d);
            let png = craft_image_codecs::decode_as(Format::Png, &blob.bytes).unwrap();
            assert_eq!(png.icc.as_deref(), Some(icc), "{layout:?}, deep: {deep}");
            assert_eq!((png.layout(), png.sample_type()), (layout, if deep { SampleType::U16 } else { SampleType::U8 }));
            assert_eq!(png.data(), img.data(), "{layout:?}, deep: {deep}");
            assert_eq!(canvas(&page(blob)), shown, "{layout:?}, deep: {deep}");
        }
    }
}

/// Floating-point gray samples are written with their gray profile, and draw as the image does.
#[test]
fn floating_point_gray_is_written_with_its_profile() {
    let linear = linear_gray();
    let float = Image::from_f32(SIDE, SIDE, ChannelLayout::Gray, &[0.35; (SIDE * SIDE) as usize]).unwrap();
    let d = page(tiff(&float, Some(&linear)));
    let blob = written(&d);
    let png = craft_image_codecs::decode_as(Format::Png, &blob.bytes).unwrap();
    assert_eq!((png.icc.as_deref(), png.layout()), (Some(&linear[..]), ChannelLayout::Gray));
    assert_eq!(canvas(&page(blob)), canvas(&d));
    assert_ne!(canvas(&page(tiff(&float, None))), canvas(&d), "the profile changes the gray");
}

/// An image without a profile, or with one the canvas doesn't convert from (sRGB, cut short or of
/// another color space), is written as its 8-bit RGBA numbers without a profile, and so is a CMYK
/// image, with its colors in RGB.
#[test]
fn only_a_profile_the_canvas_converts_from_is_written() {
    let wide = wide_gamut();
    let rgb = solid(ChannelLayout::Rgb, &[200, 60, 40], false);
    let gray = solid(ChannelLayout::Gray, &[90], false);
    let icc = |blob: &ImageBlob| craft_image_codecs::decode_as(Format::Png, &blob.bytes).unwrap().icc;
    assert_eq!(icc(&written(&page(tiff(&rgb, Some(&wide))))), Some(wide.clone()), "the profile is usable");
    let (srgb, linear) = (cms::icc_bytes(cms::SRGB).unwrap(), linear_gray());
    let cases: [(&Image, &[u8], &str); 4] = [
        (&rgb, &srgb, "sRGB"),
        (&rgb, &wide[..wide.len() / 2], "cut short"),
        (&rgb, &linear, "a gray profile on RGB samples"),
        (&gray, &wide, "an RGB profile on gray samples"),
    ];
    for (img, profile, what) in cases {
        let blob = written(&page(tiff(img, Some(profile))));
        let png = craft_image_codecs::decode_as(Format::Png, &blob.bytes).unwrap();
        assert_eq!((png.icc.as_deref(), png.layout()), (None, ChannelLayout::Rgba), "{what}");
        assert_eq!(png.data(), img.to_rgba8(), "{what}");
        assert_eq!(blob.bytes, written(&page(tiff(img, None))).bytes, "{what}: as without a profile");
    }

    let inks = Inks::new(SIDE, SIDE, [255, 0, 0, 0].repeat((SIDE * SIDE) as usize)).unwrap();
    let press = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let cmyk = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&press)).unwrap();
    assert_eq!(icc(&written(&page(cmyk))), None, "CMYK");
}
