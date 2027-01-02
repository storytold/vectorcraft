//! CMYK images are written in sRGB with the colors the canvas shows; other images are written as
//! their files are.

use std::sync::Arc;

use craft_geom::Affine;
use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image, SampleType};
use vectorcraft_color::cms::{self, Cms, ColorSettings};
use vectorcraft_doc::cmyk::{jpeg_components, jpeg_with_icc, with_image_room};
use vectorcraft_doc::{ColorMode, Document, ImageBlob, ImageObject, LinkInfo, Node, NodeKind};
use vectorcraft_render::{RenderOptions, Renderer};
use vectorcraft_svg::{CMYK_IMAGES, CMYK_NO_MEMORY, ExportOptions, ImageMode, export_full, import};

/// Pixels a side of one flat area of [`file`].
const AREA: u32 = 16;
/// The inks of the areas, from left to right.
const INKS: [[u8; 4]; 4] = [[255, 0, 0, 0], [0, 255, 0, 0], [40, 120, 200, 30], [0, 0, 0, 255]];

/// An image file of the areas side by side.
fn file(format: Format) -> Vec<u8> {
    let row = INKS.map(|inks| inks.repeat(AREA as usize)).concat();
    let img = Image::from_raw(AREA * 4, AREA, ChannelLayout::Cmyk, SampleType::U8, row.repeat(AREA as usize)).unwrap();
    craft_image_codecs::encode(&img, format, &EncodeOptions { jpeg_quality: 100, ..Default::default() }).unwrap()
}

/// The areas as an uncompressed CMYK TIFF with an unnamed extra sample and an alpha of 128 after
/// the inks: one the document keeps as inks, with its alpha.
fn tiff_with_alpha() -> Vec<u8> {
    let row = INKS.map(|[c, m, y, k]| [c, m, y, k, 9, 128].repeat(AREA as usize)).concat();
    let data = row.repeat(AREA as usize);
    let size = u32::try_from(data.len()).unwrap();
    let bits = 8 + size;
    let entries: [(u16, u16, u32, u32); 10] = [
        (256, 4, 1, AREA * 4),
        (257, 4, 1, AREA),
        (258, 3, 6, bits),
        (259, 3, 1, 1),
        (262, 3, 1, 5),
        (273, 4, 1, 8),
        (277, 3, 1, 6),
        (278, 4, 1, AREA),
        (279, 4, 1, size),
        // ExtraSamples: 0 (unnamed), 2 (alpha that doesn't multiply the inks).
        (338, 3, 2, 2 << 16),
    ];
    let mut f = [b"II*\0".as_slice(), &(bits + 12).to_le_bytes(), &data, &[8, 0].repeat(6), &10u16.to_le_bytes()].concat();
    for (tag, ty, count, value) in entries {
        f.extend([tag.to_le_bytes(), ty.to_le_bytes()].concat());
        f.extend([count.to_le_bytes(), value.to_le_bytes()].concat());
    }
    f.extend([0; 4]);
    f
}

fn blob(format: Format, bytes: Vec<u8>) -> ImageBlob {
    ImageBlob::new(if format == Format::Jpeg { "image/jpeg" } else { "image/tiff" }, bytes)
}

/// A page as large as one image of [`file`], covered by an image object of `blob` for each of
/// `embedded` (whether it shows through the image's own profile), all under one key.
fn page(mode: ColorMode, blob: ImageBlob, embedded: &[bool]) -> Document {
    let mut d = Document::new(f64::from(AREA * 4), f64::from(AREA));
    d.color_mode = mode;
    d.images.insert("pic".into(), blob);
    for &embedded in embedded {
        let im = ImageObject {
            key: "pic".into(),
            width: AREA * 4,
            height: AREA,
            xf: Affine::IDENTITY,
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let mut n = Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
        n.extras_mut().embedded_profile = embedded;
        d.insert(d.default_layer(), usize::MAX, n).unwrap();
    }
    d
}

/// The color in the middle of each area of straight RGBA `pixels`.
fn areas(pixels: &[u8]) -> [[u8; 4]; 4] {
    let at = |i: u32| ((AREA / 2 * AREA * 4 + AREA * i + AREA / 2) * 4) as usize;
    [0, 1, 2, 3].map(|i| pixels[at(i)..at(i) + 4].try_into().unwrap())
}

/// The areas of `d` as the canvas draws them.
fn canvas(d: &Document) -> [[u8; 4]; 4] {
    let opts = RenderOptions { background: None, ..RenderOptions::default() };
    areas(&Renderer::new().render(d, AREA * 4, AREA, Affine::IDENTITY, &opts).to_straight())
}

/// The images `d` is written with, in the order they are drawn, as a program that opens the file
/// gets them, and the export's warnings.
fn written(d: &Document, opts: &ExportOptions) -> (Vec<ImageBlob>, Vec<String>) {
    let out = export_full(d, opts, None);
    let back = import(&out.svg).unwrap();
    let mut images = vec![];
    back.walk(|n| {
        if let NodeKind::Image(im) = &n.kind {
            images.extend(back.image_blob(im).cloned());
        }
    });
    (images, out.warnings)
}

fn near(a: [[u8; 4]; 4], b: [[u8; 4]; 4], by: u8) -> bool {
    a.as_flattened().iter().zip(b.as_flattened()).all(|(a, b)| a.abs_diff(*b) <= by)
}

/// A CMYK JPEG and TIFF are written through the active CMYK profile, as the canvas shows them, in
/// RGB and CMYK documents. One shown through the profile it embeds is written through that one in
/// an RGB document; a CMYK document draws it through its own.
#[test]
fn cmyk_images_are_written_as_the_canvas_shows_them() {
    let fogra = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let coated = Arc::new(Cms::new(&ColorSettings { cmyk: cms::FOGRA51_CMYK.into(), ..Default::default() }).unwrap());
    let default = Arc::new(Cms::default());
    for mode in [ColorMode::Rgb, ColorMode::Cmyk] {
        for format in [Format::Jpeg, Format::Tiff] {
            let d = page(mode, blob(format, file(format)), &[false]);
            let mut shown = vec![];
            for settings in [&default, &coated] {
                cms::with_active(settings.clone(), || {
                    let (images, warnings) = written(&d, &ExportOptions::default());
                    assert_eq!(images.len(), 1);
                    let (.., pixels) = images[0].rgba().unwrap();
                    let (got, want) = (areas(&pixels), canvas(&d));
                    assert!(near(got, want, 3), "{mode:?} {format:?}: {got:?}, the canvas shows {want:?}");
                    // Cyan is far from the plain conversion's #00ffff.
                    assert!(got[0][1] < 215, "{got:?}");
                    // A JPEG stays one, of RGB samples.
                    assert_eq!(jpeg_components(&images[0].bytes), (format == Format::Jpeg).then_some(3));
                    assert!(warnings.iter().any(|w| w.contains("CMYK images are written as sRGB")), "{warnings:?}");
                    shown.push(got);
                });
            }
            assert!(!near(shown[0], shown[1], 5), "each profile shows its own colors: {shown:?}");
        }
        let own = blob(Format::Jpeg, jpeg_with_icc(&file(Format::Jpeg), &fogra).unwrap());
        cms::with_active(default.clone(), || {
            // Two objects of one image, the second shown through the image's profile.
            let (images, _) = written(&page(mode, own.clone(), &[false, true]), &ExportOptions::default());
            assert_eq!(images.len(), 2);
            let got = [0, 1].map(|i| areas(&images[i].rgba().unwrap().2));
            let want = [false, true].map(|embedded| canvas(&page(mode, own.clone(), &[embedded])));
            assert!(near(got[0], want[0], 3) && near(got[1], want[1], 3), "{mode:?}: {got:?}, the canvas shows {want:?}");
            assert_eq!(near(got[0], got[1], 5), mode == ColorMode::Cmyk, "{got:?}");
        });
    }
}

/// A CMYK TIFF with alpha keeps its transparency.
#[test]
fn a_cmyk_image_with_alpha_is_written_with_it() {
    let d = page(ColorMode::Rgb, blob(Format::Tiff, tiff_with_alpha()), &[false]);
    assert!(d.images["pic"].is_cmyk());
    let (images, _) = written(&d, &ExportOptions::default());
    let (got, want) = (areas(&images[0].rgba().unwrap().2), canvas(&d));
    assert_eq!(got.map(|p| p[3]), [128; 4]);
    assert!(near(got, want, 2), "{got:?}, the canvas shows {want:?}");
}

/// Without the memory for a CMYK image's inks a warning says that the image isn't written with the
/// colors the canvas shows, and no warning says that it is. With the memory it is the other way round.
#[test]
fn a_cmyk_image_without_the_memory_for_its_inks_is_reported() {
    for image in [blob(Format::Jpeg, file(Format::Jpeg)), blob(Format::Tiff, file(Format::Tiff)), blob(Format::Tiff, tiff_with_alpha())] {
        let d = page(ColorMode::Cmyk, image, &[false]);
        for (room, lacking) in [(1, true), (usize::MAX, false)] {
            let warnings = with_image_room(room, || export_full(&d, &ExportOptions::default(), None)).warnings;
            let what = &d.images["pic"].mime;
            assert_eq!(warnings.iter().any(|w| w.contains("isn't enough memory for the inks")), lacking, "{what}: {warnings:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("CMYK images are written as sRGB")), !lacking, "{what}: {warnings:?}");
        }
    }
}

#[test]
fn a_cmyk_tiff_read_in_parts_is_reported() {
    let row = INKS.map(|inks| inks.repeat(AREA as usize)).concat();
    let img = Image::from_raw(AREA * 4, AREA, ChannelLayout::Cmyk, SampleType::U8, row.repeat(AREA as usize)).unwrap();
    let opts = EncodeOptions { tiff_compression: craft_image_codecs::TiffCompression::PackBits, ..Default::default() };
    let bytes = craft_image_codecs::encode(&img, Format::Tiff, &opts).unwrap();
    let d = page(ColorMode::Rgb, blob(Format::Tiff, bytes), &[false]);
    vectorcraft_doc::with_max_raster_alloc(2_000, || {
        assert!(vectorcraft_doc::cmyk::InkRows::open(&d.images["pic"].bytes).is_some());
        let warnings = export_full(&d, &ExportOptions::default(), None).warnings;
        assert!(warnings.iter().any(|w| w.contains(CMYK_NO_MEMORY)), "{warnings:?}");
        assert!(!warnings.iter().any(|w| w.contains(CMYK_IMAGES)), "{warnings:?}");
    });
}

/// Export writes an embedded CMYK image beside the SVG in sRGB and warns about CMYK links it keeps.
/// SVG Source reports one warning about the browser limitation for linked CMYK images.
#[test]
fn links_to_cmyk_images_are_reported() {
    let link = ExportOptions { images: ImageMode::Link, ..Default::default() };
    let mut d = page(ColorMode::Rgb, blob(Format::Jpeg, file(Format::Jpeg)), &[false]);
    let beside = export_full(&d, &link, None);
    assert_eq!(beside.linked.len(), 1);
    assert_eq!(jpeg_components(&beside.linked[0].bytes), Some(3));
    assert_eq!(beside.warnings.iter().filter(|w| w.contains("links to CMYK")).count(), 0, "{:?}", beside.warnings);

    let id = d.layers[0].children().unwrap()[0].id;
    let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind else { panic!("an image") };
    im.link = Some(LinkInfo { path: "photo.jpg".into(), ..Default::default() });
    let linked = export_full(&d, &link, None);
    assert!(linked.svg.contains("href=\"photo.jpg\"") && linked.linked.is_empty(), "{}", linked.svg);
    let cmyk_notes = |warnings: &[String]| warnings.iter().filter(|w| w.contains("links to CMYK")).cloned().collect::<Vec<_>>();
    assert_eq!(
        cmyk_notes(&linked.warnings),
        ["SVG links to CMYK images: browsers show them in other colors or not at all. Embed the images to write them as sRGB"]
    );
    let shown = vectorcraft_svg::source::project(&d);
    assert!(shown.source.contains("href=\"photo.jpg\""), "{}", shown.source);
    assert_eq!(cmyk_notes(&shown.warnings), ["SVG links to CMYK images: browsers show them in other colors or not at all"]);
}

/// RGB and gray files are written byte for byte, a profile in them included.
#[test]
fn other_images_are_written_as_their_files() {
    let profile = cms::icc_bytes(cms::PROPHOTO_RGB).unwrap();
    for (layout, samples) in [(ChannelLayout::Rgb, 3), (ChannelLayout::Gray, 1)] {
        let img = Image::from_raw(AREA * 4, AREA, layout, SampleType::U8, vec![90; (AREA * AREA * 4) as usize * samples]).unwrap();
        let mut bytes = craft_image_codecs::encode(&img, Format::Jpeg, &EncodeOptions::default()).unwrap();
        if samples == 3 {
            bytes = jpeg_with_icc(&bytes, &profile).unwrap();
        }
        let (images, warnings) = written(&page(ColorMode::Cmyk, blob(Format::Jpeg, bytes.clone()), &[false]), &ExportOptions::default());
        assert!(*images[0].bytes == bytes, "{layout:?}: the file's own bytes");
        assert!(!warnings.iter().any(|w| w.contains("CMYK images")), "{warnings:?}");
    }
}
