use std::io::Cursor;

use serde_json::{Value, json};
use vectorcraft_doc::NodeKind;

use super::*;
use crate::cmd::parse_range;

fn session(width: f64, height: f64, artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height, "artboards": artboards})).unwrap();
    s
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-fileio-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn open(s: &mut Session, name: &str, bytes: &[u8]) -> Value {
    s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)}))
        .unwrap_or_else(|e| panic!("{name}: {e}"))
}

/// A `w`×`h` image of one colour in `format`.
fn image_bytes(w: u32, h: u32, format: image::ImageFormat) -> Vec<u8> {
    let rgba = image::RgbaImage::from_pixel(w, h, image::Rgba([200, 30, 40, 255]));
    let img = if format == image::ImageFormat::Jpeg {
        image::DynamicImage::ImageRgb8(image::DynamicImage::ImageRgba8(rgba).to_rgb8())
    } else {
        rgba.into()
    };
    let mut out = Vec::new();
    img.write_to(&mut Cursor::new(&mut out), format).unwrap();
    out
}

fn image_of(s: &Session) -> vectorcraft_doc::ImageObject {
    let doc = &s.doc().unwrap().doc;
    match &doc.layers[0].children().unwrap()[0].kind {
        NodeKind::Image(im) => (**im).clone(),
        other => panic!("expected an image, got {other:?}"),
    }
}

/// A path outside a confined request's read roots shows as its file name, after the last `/` or `\`
/// on every platform; one that ends in no name shows as nothing. Without roots it shows whole.
#[test]
fn a_hidden_path_shows_as_its_file_name_on_every_platform() {
    let windows = "C:\\Users\\someone\\art\\red.png";
    crate::file_access::confine(Some(&crate::file_access::AutomationRoots::none()), || {
        for (path, name) in [("/home/someone/art/red.png", "red.png"), (windows, "red.png"), ("/home/someone/..", ""), ("C:\\Users\\someone\\", "")] {
            assert_eq!(shown_path(path), name, "{path}");
        }
    });
    assert_eq!(shown_path(windows), windows);
}

#[test]
fn opens_every_readable_format() {
    let mut s = session(200.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    let native = b64(&s.execute("document.serialize", &json!({})).unwrap());
    let svg = s.execute("document.serialize", &json!({"format": "svg"})).unwrap()["text"].as_str().unwrap().to_string();
    let pdf = b64(&s.execute("document.serialize", &json!({"format": "pdf"})).unwrap());
    let svgz = vectorcraft_svg::compress(&svg);

    for (name, bytes, format) in [
        ("a.vectorcraft", native.clone(), "vectorcraft"),
        ("a.drawcraft", native, "vectorcraft"),
        ("a.svg", svg.into_bytes(), "svg"),
        ("a.svgz", svgz, "svgz"),
        ("a.pdf", pdf.clone(), "pdf"),
        ("a.ai", pdf, "ai"),
    ] {
        let r = open(&mut s, name, &bytes);
        assert_eq!(r["format"], format, "{name}");
        assert_eq!(r["title"], if format == "vectorcraft" { "Untitled-1" } else { name }, "{name}");
        assert!(s.doc().unwrap().doc.node_count() >= 2, "{name}: the rectangle came through");
    }
    for (name, kind) in [
        ("p.png", image::ImageFormat::Png),
        ("p.jpg", image::ImageFormat::Jpeg),
        ("p.gif", image::ImageFormat::Gif),
        ("p.webp", image::ImageFormat::WebP),
        ("p.tif", image::ImageFormat::Tiff),
        ("p.bmp", image::ImageFormat::Bmp),
    ] {
        let r = open(&mut s, name, &image_bytes(5, 4, kind));
        assert_eq!(r["format"], format(name.rsplit('.').next().unwrap()).unwrap().id, "{name}");
        let im = image_of(&s);
        assert_eq!((im.width, im.height), (5, 4), "{name}");
        let doc = &s.doc().unwrap().doc;
        assert_eq!((doc.artboards[0].rect.width(), doc.artboards[0].rect.height()), (5.0, 4.0));
        // Browser-safe formats keep their bytes; TIFF and BMP are stored as PNG.
        let mime = &doc.images[&im.key].mime;
        assert_eq!(mime, if name.ends_with("tif") || name.ends_with("bmp") { "image/png" } else { format_for_name(name).unwrap().mime });
    }
    assert!(s.execute("document.open", &json!({"name": "x.xyz", "dataBase64": "aGVsbG8="})).is_err());
}

#[test]
fn webp_opens_at_its_pixel_size() {
    let mut s = Session::new();
    open(&mut s, "tiny.webp", &image_bytes(3, 2, image::ImageFormat::WebP));
    let im = image_of(&s);
    assert_eq!((im.width, im.height), (3, 2));
    let ab = s.doc().unwrap().doc.artboards[0].rect;
    assert_eq!((ab.width(), ab.height()), (3.0, 2.0));
    let r = raster_image(&image_bytes(3, 2, image::ImageFormat::WebP)).unwrap();
    assert_eq!((r.width, r.height, r.blob.mime.as_str()), (3, 2, "image/webp"));
}

#[test]
fn cmyk_tiffs_keep_their_inks_and_other_tiffs_become_png() {
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 1, vec![0, 102, 255, 0, 10, 20, 30, 40]).unwrap();
    let tiff = vectorcraft_doc::ImageBlob::cmyk_tiff(&inks).unwrap();
    let r = raster_image(&tiff.bytes).unwrap();
    assert_eq!((r.width, r.height, r.blob.mime.as_str()), (2, 1, "image/tiff"));
    assert_eq!(r.blob.cmyk(), Some(inks));
    let rgb = raster_image(&image_bytes(2, 1, image::ImageFormat::Tiff)).unwrap();
    assert_eq!(rgb.blob.mime, "image/png");
}

/// A 3 × 2 TIFF at 150 ppi of `channels` (`extra`: their ExtraSamples values), 8 or 16 `bits` a
/// sample, chunky or `planar`.
fn hand_tiff(photometric: u16, bits: u16, extra: &[u16], planar: bool, channels: &[Vec<u16>]) -> Vec<u8> {
    let t = vectorcraft_testkit::tiff::Tiff { width: 3, height: 2, photometric, bits, extra, planar, ppi: Some(150), channels };
    vectorcraft_testkit::tiff::tiff(&t)
}

/// What Place keeps of TIFF `bytes`: the ink amounts, when it keeps them, and the pixels any image
/// reader decodes from the stored image, as RGBA.
fn kept(what: &str, bytes: &[u8]) -> (Option<Vec<u8>>, Vec<u8>) {
    let r = raster_image(bytes).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!((r.width, r.height, r.ppi), (3, 2, Some((150.0, 150.0))), "{what}");
    assert_eq!(super::ppi::resolution(&r.blob.bytes), Some((150.0, 150.0)), "{what}: the stored image keeps the resolution");
    let rgba = image::load_from_memory(&r.blob.bytes).unwrap_or_else(|e| panic!("{what}: {e}")).to_rgba8().into_raw();
    (r.blob.cmyk().map(|i| i.data), rgba)
}

/// TIFFs that store one plane per channel (PlanarConfiguration 2) read as their chunky versions do:
/// grayscale and RGB with extra channels, and CMYK with and without them (#1466).
#[test]
fn planar_tiffs_read_as_their_chunky_versions() {
    let ch = |v: [u16; 6]| v.to_vec();
    let (gray, alpha, spot) = (ch([0, 51, 102, 153, 204, 255]), ch([255, 128, 0, 255, 64, 255]), ch([9, 8, 7, 6, 5, 4]));
    let (r, g, b) = (ch([255, 0, 0, 10, 20, 30]), ch([0, 255, 0, 40, 50, 60]), ch([0, 0, 255, 70, 80, 90]));
    let (c, m, y, k) = (ch([255, 0, 0, 0, 12, 200]), ch([0, 255, 0, 0, 34, 100]), ch([0, 0, 255, 0, 56, 50]), ch([0, 0, 0, 255, 78, 0]));
    // Pixel by pixel, the samples of `px`.
    let interleave = |px: &[&Vec<u16>]| -> Vec<u8> { (0..6).flat_map(|i| px.iter().map(move |v| v[i] as u8)).collect() };
    let opaque = ch([255; 6]);
    let inks = interleave(&[&c, &m, &y, &k]);
    // (photometric, ExtraSamples, channels, the RGBA pixels when the color is gray or RGB, the inks when it is CMYK)
    type Case = (u16, Vec<u16>, Vec<Vec<u16>>, Option<Vec<u8>>, Option<Vec<u8>>);
    let cases: Vec<Case> = vec![
        (1, vec![2], vec![gray.clone(), alpha.clone()], Some(interleave(&[&gray, &gray, &gray, &alpha])), None),
        (1, vec![2, 0], vec![gray.clone(), alpha.clone(), spot.clone()], Some(interleave(&[&gray, &gray, &gray, &alpha])), None),
        (2, vec![0], vec![r.clone(), g.clone(), b.clone(), spot.clone()], Some(interleave(&[&r, &g, &b, &opaque])), None),
        (2, vec![2, 0], vec![r.clone(), g.clone(), b.clone(), alpha.clone(), spot.clone()], Some(interleave(&[&r, &g, &b, &alpha])), None),
        (5, vec![], vec![c.clone(), m.clone(), y.clone(), k.clone()], None, Some(inks.clone())),
        (5, vec![0], vec![c.clone(), m.clone(), y.clone(), k.clone(), spot.clone()], None, Some(inks.clone())),
        (5, vec![2], vec![c.clone(), m.clone(), y.clone(), k.clone(), alpha.clone()], None, None),
    ];
    for (photometric, extra, channels, want_rgba, want_inks) in cases {
        for bits in [8, 16] {
            let wide: Vec<Vec<u16>> = channels.iter().map(|ch| ch.iter().map(|v| if bits == 16 { v * 257 } else { *v }).collect()).collect();
            let what = format!("photometric {photometric}, extra samples {extra:?}, {bits} bits");
            let chunky = kept(&format!("{what}, chunky"), &hand_tiff(photometric, bits, &extra, false, &wide));
            let planar = kept(&format!("{what}, planar"), &hand_tiff(photometric, bits, &extra, true, &wide));
            assert_eq!(planar.0, chunky.0, "{what}: planar keeps the inks chunky keeps");
            assert_eq!(planar.0, want_inks, "{what}: the inks");
            // A 16-bit chunky CMYK file is stored as it is, and a planar one is written again with
            // its 8-bit inks: their RGB pixels may be a level apart.
            let close = planar.1.len() == chunky.1.len() && planar.1.iter().zip(&chunky.1).all(|(a, b)| a.abs_diff(*b) <= 1);
            assert!(close, "{what}: planar reads as chunky: {:?} against {:?}", planar.1, chunky.1);
            if let Some(want) = &want_rgba {
                assert_eq!(&planar.1, want, "{what}: the pixels");
            }
        }
    }
}

/// A 16-bit CMYK TIFF with alpha places with its alpha rounded from 16 bits, planar as chunky.
#[test]
fn a_16_bit_cmyk_tiff_with_alpha_places_at_16_bits() {
    let none = vec![0u16; 6];
    let cyan = vec![129u16, 0, 300, 0, 128, 65535];
    let alpha = vec![65535u16, 129, 386, 0, 256, 65535];
    for extra in [1u16, 2] {
        let channels = [cyan.clone(), none.clone(), none.clone(), none.clone(), alpha.clone()];
        let chunky = kept(&format!("extra samples {extra}, chunky"), &hand_tiff(5, 16, &[extra], false, &channels));
        let planar = kept(&format!("extra samples {extra}, planar"), &hand_tiff(5, 16, &[extra], true, &channels));
        assert_eq!(planar, chunky, "extra samples {extra}: planar reads as chunky");
        let alphas: Vec<u8> = chunky.1.iter().skip(3).step_by(4).copied().collect();
        assert_eq!(alphas, [255, 1, 2, 0, 1, 255], "extra samples {extra}: the alpha, rounded from 16 bits");
    }
}

#[test]
fn mesh_create_keeps_the_transparency_of_a_placed_cmyk_tiff() {
    let bytes = hand_tiff(5, 8, &[2], false, &[vec![204; 6], vec![0; 6], vec![0; 6], vec![0; 6], vec![64; 6]]);
    let mut s = session(200.0, 200.0, 1);
    let placed = s.execute("file.place", &json!({"name": "inks.tiff", "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
    let id = vectorcraft_doc::NodeId(placed["ids"][0].as_u64().unwrap());
    let state = s.doc().unwrap();
    let NodeKind::Image(image) = &state.doc.node(id).unwrap().kind else { panic!("Place did not create an image") };
    assert_eq!(state.doc.images[&image.key].mime, "image/png", "Place stores this TIFF as RGB");

    s.execute("object.mesh.create", &json!({"ids": [id.0], "rows": 1, "cols": 1})).unwrap();
    let NodeKind::Mesh(mesh) = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("Create Gradient Mesh did not create a mesh") };
    assert_eq!(mesh.points.len(), 4);
    for point in &mesh.points {
        assert!(matches!(point.color, vectorcraft_color::Color::Rgb { .. }));
        assert!((point.opacity - 64.0 / 255.0).abs() < f32::EPSILON, "the mesh keeps the imported opacity");
    }
}

/// An opaque 16-bit CMYK TIFF's inks are rounded to the nearest 8-bit level, chunky and planar, and
/// the stored image keeps its 16-bit samples.
#[test]
fn an_opaque_16_bit_cmyk_tiffs_inks_are_rounded_to_8_bits() {
    let c = vec![0u16, 200, 0x80FF, 0x8100, 65535, 32896];
    let m = vec![511u16, 65535, 0, 128, 129, 0];
    let none = vec![0u16; 6];
    let channels = [c, m, none.clone(), none];
    let want: Vec<u8> = [[0, 2, 0, 0], [1, 255, 0, 0], [128, 0, 0, 0], [128, 0, 0, 0], [255, 1, 0, 0], [128, 0, 0, 0]].concat();
    let chunky_bytes = hand_tiff(5, 16, &[], false, &channels);
    let chunky = raster_image(&chunky_bytes).unwrap();
    assert_eq!(chunky.blob.cmyk().map(|i| i.data), Some(want.clone()), "chunky: the inks");
    assert_eq!(*chunky.blob.bytes, chunky_bytes, "chunky: the file is stored as it is");
    let planar = raster_image(&hand_tiff(5, 16, &[], true, &channels)).unwrap();
    assert_eq!(planar.blob.cmyk().map(|i| i.data), Some(want), "planar: the inks");
    let stored = image::load_from_memory(&planar.blob.bytes).unwrap();
    assert_eq!(stored.color(), image::ColorType::Rgb16, "planar: the stored image keeps 16-bit samples");
}

/// A CMYK or grayscale TIFF whose alpha follows another extra sample opens and places with that
/// alpha, at 8 and 16 bits, chunky and planar; a CMYK one is not kept as inks. A CMYK one with two
/// more samples than its ExtraSamples values count does too.
#[test]
fn a_tiff_with_alpha_after_another_extra_sample_places_with_its_alpha() {
    let none = vec![0u16; 6];
    let full = vec![255u16; 6];
    let other = vec![9u16, 8, 7, 6, 5, 4];
    let alpha = vec![255u16, 128, 0, 255, 64, 1];
    let inks = [full.clone(), none.clone(), none.clone(), none.clone()];
    let cases = [
        ("CMYK", 5, vec![full.clone(), none.clone(), none.clone(), none.clone(), other.clone(), alpha.clone()]),
        ("CMYK, two more samples", 5, [&inks[..], &[other.clone(), alpha.clone(), other.clone(), full.clone()]].concat()),
        ("gray", 1, vec![full.clone(), other.clone(), alpha.clone()]),
    ];
    for (what, photometric, channels) in cases {
        for bits in [8, 16] {
            let wide: Vec<Vec<u16>> = channels.iter().map(|ch| ch.iter().map(|v| if bits == 16 { v * 257 } else { *v }).collect()).collect();
            for planar in [false, true] {
                let what = format!("{what}, {bits} bits, planar {planar}");
                let file = hand_tiff(photometric, bits, &[0, 2], planar, &wide);
                let (inks, rgba) = kept(&what, &file);
                assert_eq!(inks, None, "{what}: shown as RGB with its alpha");
                let alphas: Vec<u8> = rgba.iter().skip(3).step_by(4).copied().collect();
                assert_eq!(alphas, [255, 128, 0, 255, 64, 1], "{what}: the alpha is the second extra sample");
                let mut s = session(100.0, 100.0, 1);
                s.execute("file.place", &json!({"name": "a.tif", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
                let blob = &s.doc().unwrap().doc.images[&image_of(&s).key];
                let placed = image::load_from_memory(&blob.bytes).unwrap().to_rgba8().into_raw();
                assert_eq!(placed, rgba, "{what}: Place reads it as Open does");
            }
        }
    }
}

/// A TIFF whose first directory is a reduced copy with alpha opens and places as the full image
/// after it, at that image's resolution and the way its orientation turns it.
#[test]
fn a_tiff_after_a_reduced_copy_with_alpha_places_as_the_full_image() {
    use tiff::encoder::{Rational, TiffEncoder, colortype};
    use tiff::tags::{ResolutionUnit, Tag};
    let mut out = std::io::Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut out).unwrap();
    let mut copy = enc.new_image::<colortype::CMYKA8>(1, 1).unwrap();
    copy.encoder().write_tag(Tag::NewSubfileType, 1u32).unwrap();
    copy.encoder().write_tag(Tag::ExtraSamples, &[2u16][..]).unwrap();
    copy.resolution(ResolutionUnit::Inch, Rational { n: 72, d: 1 });
    copy.write_data(&[0, 200, 0, 0, 128]).unwrap();
    let mut full = enc.new_image::<colortype::RGB8>(3, 1).unwrap();
    full.encoder().write_tag(Tag::Orientation, 3u16).unwrap();
    full.resolution(ResolutionUnit::Inch, Rational { n: 300, d: 1 });
    full.write_data(&[255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap();
    let img = raster_image(&out.into_inner()).unwrap();
    assert_eq!((img.width, img.height, img.ppi), (3, 1, Some((300.0, 300.0))));
    let rgba = image::load_from_memory(&img.blob.bytes).unwrap().to_rgba8().into_raw();
    assert_eq!(rgba, [0, 0, 255, 255, 0, 255, 0, 255, 255, 0, 0, 255], "opaque, turned by half");
}

/// A BigTIFF opens and places at the resolution of the image it shows and the way that image's
/// orientation turns it, not as the reduced copy before it says.
#[test]
fn a_bigtiff_places_at_the_resolution_and_orientation_of_the_image_it_shows() {
    use tiff::encoder::{Rational, TiffEncoder, colortype::RGB8};
    use tiff::tags::{ResolutionUnit, Tag};
    let mut out = std::io::Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new_big(&mut out).unwrap();
    let mut copy = enc.new_image::<RGB8>(1, 1).unwrap();
    copy.encoder().write_tag(Tag::NewSubfileType, 1u32).unwrap();
    copy.encoder().write_tag(Tag::Orientation, 3u16).unwrap();
    copy.resolution(ResolutionUnit::Inch, Rational { n: 72, d: 1 });
    copy.write_data(&[9, 9, 9]).unwrap();
    let mut full = enc.new_image::<RGB8>(3, 1).unwrap();
    full.encoder().write_tag(Tag::Orientation, 8u16).unwrap();
    full.resolution(ResolutionUnit::Inch, Rational { n: 300, d: 1 });
    full.write_data(&[255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap();
    let img = raster_image(&out.into_inner()).unwrap();
    assert_eq!((img.width, img.height, img.ppi), (1, 3, Some((300.0, 300.0))));
    let rgb = image::load_from_memory(&img.blob.bytes).unwrap().to_rgb8().into_raw();
    assert_eq!(rgb, [0, 0, 255, 0, 255, 0, 255, 0, 0], "a quarter turn counterclockwise");
}

/// A CMYK TIFF written again as the full image after a reduced copy keeps that image's clipping
/// path, not the copy's.
#[test]
fn a_cmyk_tiff_after_a_reduced_copy_keeps_its_clipping_path() {
    use tiff::encoder::{TiffEncoder, colortype::CMYK8};
    use tiff::tags::Tag;
    let clip = |x: f64| craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, x, 1.0));
    let marker = |x: f64| format!("VectorCraft clip\n{}", serde_json::to_string(&clip(x)).unwrap());
    let mut out = std::io::Cursor::new(Vec::new());
    let mut enc = TiffEncoder::new(&mut out).unwrap();
    let mut copy = enc.new_image::<CMYK8>(1, 1).unwrap();
    copy.encoder().write_tag(Tag::NewSubfileType, 1u32).unwrap();
    copy.encoder().write_tag(Tag::ImageDescription, marker(1.0).as_str()).unwrap();
    copy.write_data(&[0, 200, 0, 0]).unwrap();
    let mut full = enc.new_image::<CMYK8>(3, 1).unwrap();
    full.encoder().write_tag(Tag::ImageDescription, marker(2.0).as_str()).unwrap();
    full.write_data(&[10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120]).unwrap();
    let img = raster_image(&out.into_inner()).unwrap();
    assert_eq!((img.width, img.height), (3, 1));
    assert!(img.blob.is_cmyk(), "its inks are kept");
    assert_eq!(img.clip, Some((clip(2.0), craft_geom::FillRule::EvenOdd)));
}

/// A planar TIFF whose header claims more strips than the decoder can count (here 2^31 + 1 rows
/// a strip each, times 5 planes) is refused as too large to draw, without a panic.
#[test]
fn planar_tiffs_with_more_strips_than_can_be_counted_are_too_large() {
    let plane = |v: u16| vec![v; 6];
    let mut file = hand_tiff(5, 8, &[0], true, &[plane(200), plane(40), plane(10), plane(0), plane(90)]);
    // ImageLength (the directory's second entry, its value at offset 30) and RowsPerStrip (the
    // eighth, at offset 102).
    file[30..34].copy_from_slice(&(1u32 << 31 | 1).to_le_bytes());
    file[102..106].copy_from_slice(&1u32.to_le_bytes());
    let e = raster_image(&file).err().expect("refused");
    assert!(e.to_string().contains("an image of 3 × 2147483649 pixels is too large to draw"), "{e}");
    assert!(load::too_large_note(&file).is_some());
    assert_eq!(vectorcraft_doc::cmyk::oversized_tiff(&file), Some((3, 1 << 31 | 1)));
}

/// A 16-bit RGB TIFF whose samples need more than the allowance (6 bytes a pixel), though its RGBA
/// pixels would fit, is refused as too large to draw before it is decoded.
#[test]
fn tiffs_whose_samples_pass_the_allowance_are_too_large() {
    let plane = |v: u16| vec![v; 6];
    let mut file = hand_tiff(2, 16, &[], false, &[plane(9000), plane(30_000), plane(60_000)]);
    // The loop sets ImageWidth, ImageLength and RowsPerStrip (the first, second and eighth entries) to `side`.
    let side = 20_000u32;
    assert!(u64::from(side * side) * 6 > MAX_RASTER_ALLOC && u64::from(side * side) * 4 <= MAX_RASTER_ALLOC);
    for at in [18, 30, 102] {
        file[at..at + 4].copy_from_slice(&side.to_le_bytes());
    }
    let e = raster_image(&file).err().expect("refused");
    assert_eq!(e.to_string(), "an image of 20000 × 20000 pixels is too large to draw");
}

/// A planar CMYK TIFF opens and places with its ink amounts, stored as a TIFF the image decoder
/// reads (#1466).
#[test]
fn planar_cmyk_tiffs_open_and_place_with_their_inks() {
    let inks = [vec![255u16, 0, 12, 0, 40, 9], vec![0, 255, 34, 0, 50, 8], vec![0, 0, 56, 0, 60, 7], vec![0, 0, 78, 255, 70, 6]];
    let file = hand_tiff(5, 8, &[], true, &inks);
    let want: Vec<u8> = (0..6).flat_map(|i| inks.iter().map(move |v| v[i] as u8)).collect();
    assert!(image::load_from_memory(&file).is_err(), "the image decoder reads planar CMYK now");
    let mut s = Session::new();
    open(&mut s, "planar.tif", &file);
    let blob = &s.doc().unwrap().doc.images[&image_of(&s).key];
    assert_eq!(blob.cmyk().map(|i| i.data), Some(want.clone()), "Open keeps the inks");
    let mut s = session(100.0, 100.0, 1);
    s.execute("file.place", &json!({"name": "planar.tif", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
    let blob = &s.doc().unwrap().doc.images[&image_of(&s).key];
    assert_eq!(blob.cmyk().map(|i| i.data), Some(want), "Place keeps the inks");
    assert!(image::load_from_memory(&blob.bytes).is_ok(), "the image decoder reads the stored image");
}

/// A CMYK TIFF is refused as too large when there isn't enough memory for its samples: it isn't
/// placed as RGB, without its inks. So are its bytes, stored as they are, and the samples of one
/// with alpha. With the memory each needs, it opens.
#[test]
fn a_cmyk_tiff_without_the_memory_for_its_inks_is_refused() {
    use vectorcraft_doc::cmyk::with_image_room;
    let channels = [vec![255u16, 0, 12, 0, 40, 9], vec![0, 255, 34, 0, 50, 8], vec![0, 0, 56, 0, 60, 7], vec![0, 0, 78, 255, 70, 6], vec![128; 6]];
    let inks = |planar| hand_tiff(5, 8, &[], planar, &channels[..4]);
    let alpha = |planar| hand_tiff(5, 8, &[2], planar, &channels);
    let turned = |planar| tiff_oriented(&inks(planar), 6, false, None);
    let whole = inks(false).len();
    // (what, the file, the bytes of its largest buffer, are its inks kept?): 6 pixels of 4 inks, or of
    // 4 inks and alpha.
    let cases = [
        ("chunky", inks(false), whole, true),
        ("planar", inks(true), 24, true),
        ("chunky, turned", turned(false), 24, true),
        ("planar, turned", turned(true), 24, true),
        ("chunky, alpha", alpha(false), 30, false),
        ("planar, alpha", alpha(true), 30, false),
    ];
    for (what, file, need, kept) in cases {
        for room in [need - 1, 1] {
            let e = with_image_room(room, || raster_image(&file)).err().unwrap_or_else(|| panic!("{what}: read with {room} bytes"));
            assert_eq!(e.to_string(), "the image is too large to read", "{what}: {room} bytes");
        }
        let read = with_image_room(need, || raster_image(&file)).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(read.blob.is_cmyk(), kept, "{what}: its inks");
    }
}

/// A fax TIFF is refused as too large to draw when there isn't enough memory for its gray or its
/// RGBA pixels.
#[test]
fn a_fax_tiff_without_the_memory_for_its_pixels_is_too_large() {
    use vectorcraft_doc::cmyk::with_image_room;
    let file = group3_tiff(2, 0, 7);
    let (gray, rgba) = (70 * 7, 70 * 7 * 4);
    for room in [gray - 1, rgba - 1] {
        let e = with_image_room(room, || raster_image(&file)).err().expect("refused");
        assert_eq!(e.to_string(), "an image of 70 × 7 pixels is too large to draw", "{room} bytes");
    }
    assert!(with_image_room(rgba, || raster_image(&file)).is_ok());
}

/// A 70 × 7 picture, `true` for black: a white row and a black row (runs past 63 take a make-up
/// code), then runs of several lengths.
fn fax_picture() -> Vec<Vec<bool>> {
    (0..7).map(|y| (0..70).map(|x| if y < 2 { y == 1 } else { (x * (y + 2) / 5 + y) % 3 == 0 }).collect()).collect()
}

/// The first `rows` rows of [`fax_picture`] as a TIFF compressed with CCITT Group 3 in one strip:
/// `compression` 2 or 3 with `t4_options`, white is zero, the highest bit of each byte first.
fn group3_tiff(compression: u16, t4_options: u32, rows: usize) -> Vec<u8> {
    let rows = &fax_picture()[..rows];
    let g =
        vectorcraft_testkit::tiff::Group3 { rows, compression, t4_options, photometric: 0, fill_order: 1, rows_per_strip: 7, tile: None, rtc: false };
    vectorcraft_testkit::tiff::group3(&g)
}

/// 1-bit TIFFs compressed with CCITT Group 3 open and place with their pixels (#1466): Compression
/// 2 (modified Huffman) and Compression 3 (ITU-T T.4) with one-dimensional rows or two-dimensional
/// ones (T4Options bit 0), with and without fill bits (bit 2) and six EOLs at the end, in one strip,
/// three strips or three 32 × 16 tiles, each byte's highest or lowest bit first (FillOrder 1 and 2),
/// white or black as zero.
#[test]
fn ccitt_group3_tiffs_open_and_place_with_their_pixels() {
    let rows = fax_picture();
    let mut s = Session::new();
    for (compression, t4_options, rtc) in [(2, 0, false), (3, 0, false), (3, 4, true), (3, 1, false), (3, 5, true)] {
        for (rows_per_strip, tile) in [(7, None), (3, None), (7, Some((32, 16)))] {
            for fill_order in [1, 2] {
                for photometric in [0, 1] {
                    let what = format!(
                        "Compression {compression}, T4Options {t4_options}, {rows_per_strip} rows a strip, tiles {tile:?}, FillOrder {fill_order}, photometric {photometric}"
                    );
                    let g = vectorcraft_testkit::tiff::Group3 {
                        rows: &rows,
                        compression,
                        t4_options,
                        photometric,
                        fill_order,
                        rows_per_strip,
                        tile,
                        rtc,
                    };
                    let file = vectorcraft_testkit::tiff::group3(&g);
                    assert!(image::load_from_memory(&file).is_err(), "{what}: the image decoder reads Group 3 now");
                    // A black run's pixels are 1 bits, which show as black when white is zero.
                    let want: Vec<u8> = rows.concat().iter().map(|&black| if black == (photometric == 0) { 0 } else { 255 }).collect();
                    let pixels = |s: &Session| {
                        let blob = &s.doc().unwrap().doc.images[&image_of(s).key];
                        image::load_from_memory(&blob.bytes).unwrap_or_else(|e| panic!("{what}: {e}")).to_luma8().into_raw()
                    };
                    open(&mut s, "fax.tif", &file);
                    assert_eq!(pixels(&s), want, "{what}: Open");
                    let mut placed = session(100.0, 100.0, 1);
                    placed.execute("file.place", &json!({"name": "fax.tif", "dataBase64": vectorcraft_format::base64_encode(&file)})).unwrap();
                    assert_eq!(pixels(&placed), want, "{what}: Place");
                }
            }
        }
    }
}

/// A Group 3 TIFF whose pixels would take more than the decoding allowance as RGBA is refused as
/// too large to draw, without a panic at 2^31 × 2^31 pixels too. One whose data ends inside a row,
/// or after a whole row before the strip's last, is refused as damaged, and so is one whose tiles
/// are wider than the allowance.
#[test]
fn ccitt_group3_tiffs_too_large_or_cut_short_are_refused() {
    // ImageWidth (the directory's first entry, its value at offset 18), ImageLength (the second, at
    // 30) and RowsPerStrip (the eighth, at 102).
    for (width, height) in [(70u32, 1u32 << 30), (1 << 31, 1 << 31)] {
        let mut big = group3_tiff(3, 1, 7);
        big[18..22].copy_from_slice(&width.to_le_bytes());
        big[30..34].copy_from_slice(&height.to_le_bytes());
        big[102..106].copy_from_slice(&height.to_le_bytes());
        let e = raster_image(&big).err().expect("refused");
        assert!(e.to_string().contains(&format!("an image of {width} × {height} pixels is too large to draw")), "{e}");
    }
    let mut short = group3_tiff(3, 0, 7);
    short.truncate(short.len() - 6);
    let e = raster_image(&short).err().expect("refused");
    assert!(e.to_string().contains("could not decode image: unexpected end of input"), "{e}");
    // Compression 2 rows start at a byte, so the strip of the first six rows is where the strip of
    // seven starts. StripByteCounts (the ninth entry, its value at offset 114) gives the six rows'.
    let (mut seven, six) = (group3_tiff(2, 0, 7), group3_tiff(2, 0, 6));
    seven[114..118].copy_from_slice(&six[114..118]);
    assert_eq!(seven[30..34], 7u32.to_le_bytes(), "ImageLength");
    assert_eq!(seven[78..82], six[78..82], "StripOffsets (the sixth entry, at offset 78)");
    let e = raster_image(&seven).err().expect("refused");
    assert!(e.to_string().contains("could not decode image: unexpected end of input"), "{e}");
    // A tile wider than the allowance: TileWidth (the eighth entry, its value at offset 102).
    let rows = fax_picture();
    let g = vectorcraft_testkit::tiff::Group3 {
        rows: &rows,
        compression: 3,
        t4_options: 1,
        photometric: 0,
        fill_order: 1,
        rows_per_strip: 7,
        tile: Some((80, 16)),
        rtc: false,
    };
    let mut wide = vectorcraft_testkit::tiff::group3(&g);
    assert_eq!(wide[102..106], 80u32.to_le_bytes(), "TileWidth");
    wide[102..106].copy_from_slice(&u32::MAX.to_le_bytes());
    let e = raster_image(&wide).err().expect("refused");
    assert!(e.to_string().contains("could not decode image: arithmetic overflow"), "{e}");
}

#[test]
fn content_beats_a_wrong_extension() {
    let png = image_bytes(2, 2, image::ImageFormat::Png);
    assert_eq!(detect("photo.jpg", &png).unwrap().id, "png");
    assert_eq!(detect("noext", b"<?xml version=\"1.0\"?><svg xmlns=\"http://www.w3.org/2000/svg\"/>").unwrap().id, "svg");
    assert_eq!(detect("x.ait", b"%PDF-1.7").unwrap().id, "ait");
    assert_eq!(detect("x.bin", b"%PDF-1.7").unwrap().id, "pdf");
    assert!(detect("x.bin", b"nothing").is_none());
}

#[test]
fn templates_open_untitled() {
    let mut s = session(100.0, 100.0, 1);
    let dir = tmp_dir("tpl");
    let path = dir.join("t.vectorcraft").to_string_lossy().to_string();
    // A template under a native file name still opens untitled.
    std::fs::write(&path, b64(&s.execute("file.saveAsTemplate", &json!({})).unwrap())).unwrap();
    let r = s.execute("document.open", &json!({"path": path})).unwrap();
    assert!(r["title"].as_str().unwrap().starts_with("Untitled-"), "{r}");
    assert_eq!(s.doc().unwrap().path, None);
    assert!(!s.doc().unwrap().doc.template);

    let pdf = b64(&s.execute("document.serialize", &json!({"format": "pdf"})).unwrap());
    let ait = dir.join("t.ait").to_string_lossy().to_string();
    std::fs::write(&ait, pdf).unwrap();
    let r = s.execute("document.open", &json!({"path": ait})).unwrap();
    assert_eq!(r["format"], "ait");
    assert!(r["title"].as_str().unwrap().starts_with("Untitled-"), "{r}");
    assert_eq!(s.doc().unwrap().path, None);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn open_exts_cover_every_readable_format() {
    for f in FORMATS.iter().filter(|f| f.read) {
        for e in read_extensions(f) {
            assert!(OPEN_EXTS.contains(e), "OPEN_EXTS lacks .{e} ({})", f.label);
        }
    }
    for e in open_exts() {
        assert!(readable_format(e).is_some(), ".{e} in open_exts() is no readable format");
    }
    assert!(readable_format("txt").is_none(), "text documents open through their own reader, not a graphic format");
    let filters: Vec<_> = open_filters().collect();
    assert_eq!(filters[0], ("All readable files", &[open_exts(), TEXT_DOCUMENT_EXTS].concat()[..]));
    assert_eq!(
        filters.len(),
        16 + FORMATS.iter().filter(|f| formats::reads(f)).count(),
        "and text, RTF and Word, swatch and graphic style libraries, libraries, flattener, PDF, print, perspective grid and export \
         presets, composite fonts, shortcut sets, scripts, plug-ins"
    );
    let at = |label: &str| filters.iter().position(|f| f.0 == label).unwrap_or_else(|| panic!("File › Open has no {label} filter"));
    let styles: &[&str] = &[vectorcraft_doc::style_libs::STYLES_EXT];
    assert_eq!(filters[at("Graphic Style Libraries")].1, styles, "File › Open opens graphic style libraries");
    assert_eq!(filters[at("Perspective grid presets")].1, crate::cmd::perspgrid::PRESET_EXTS, "File › Open imports perspective grid presets");
    for e in [vectorcraft_doc::style_libs::STYLES_EXT].iter().chain(crate::cmd::perspgrid::PRESET_EXTS) {
        assert!(!filters[0].1.contains(e), "All readable files lists documents only, not .{e}");
    }
    assert!(filters.contains(&("Export presets", SCREEN_EXPORT_PRESET_EXTS)), "File › Open imports export presets");
    assert!(filters.contains(&("Scripts", crate::cmd::scripts::EXTS)), "File › Open checks scripts");
    assert!(filters.contains(&("Plug-ins", crate::cmd::plugin::EXTS)), "File › Open installs plug-ins");
}

/// Whether `filters` are in alphabetical order by name, ignoring letter case.
fn by_name(filters: &[DialogFilter]) -> bool {
    filters.iter().map(|f| f.0.to_lowercase()).is_sorted()
}

/// The open dialogs list "All readable files", VectorCraft, the other documents by name, then the
/// files that are not documents by name, the caller's own among them.
#[test]
fn open_filters_list_vectorcraft_first_and_the_others_by_name() {
    let others = |filter: &DialogFilter| filter.0 == "3D materials" || filter.1.iter().any(|e| opens_as_other(e));
    let materials: DialogFilter = ("3D materials", &["mtlx"]);
    for (filters, all, lists_others) in [
        (open_filters_with([materials]).collect::<Vec<_>>(), "All readable files", true),
        (builtin_open_filters().collect(), "All readable files", true),
        (place_filters().collect(), "All placeable files", false),
        (place_dialog_filters().collect(), "All placeable files", false),
    ] {
        let labels: Vec<_> = filters.iter().map(|f| f.0).collect();
        assert_eq!(labels[..2], [all, "VectorCraft"], "{labels:?}");
        let documents = filters[2..].iter().take_while(|f| !others(f)).count();
        let (documents, rest) = filters[2..].split_at(documents);
        assert!(by_name(documents) && by_name(rest), "{labels:?}");
        assert_eq!(!rest.is_empty(), lists_others, "{labels:?}");
        assert_eq!(rest.iter().find(|f| !others(f)), None, "the documents come before the other files: {labels:?}");
        // Formats added to `FORMATS` late are sorted in among the early ones, and case is ignored.
        let at = |label: &str| labels.iter().position(|l| *l == label).unwrap_or_else(|| panic!("no {label} filter: {labels:?}"));
        assert!(at("Affinity") < at("BMP") && at("PCX") < at("PDF") && at("Pixar") < at("PNG") && at("WebP") < at("WMF"), "{labels:?}");
        assert!(at("VectorCraft Template") > at("TIFF"), "only the native format is moved to the front: {labels:?}");
    }
    let open: Vec<_> = open_filters_with([materials]).map(|f| f.0).collect();
    let at = |label: &str| open.iter().position(|l| *l == label);
    assert!(at("3D materials").is_some() && at("3D materials") < at("Composite fonts"), "{open:?}");
}

/// Letter case does not change the order, and a plug-in named like the native format is sorted by
/// name: only the native format comes first.
#[test]
fn dialog_order_puts_only_the_native_format_first() {
    let filters: [DialogFilter; 4] =
        [("VectorCraft", &["xyz"]), ("SVG", &["svg"]), ("VectorCraft", &["vectorcraft", "drawcraft"]), ("cut file", &["cut"])];
    let sorted = formats::in_dialog_order(filters);
    assert_eq!(sorted.iter().map(|f| f.1[0]).collect::<Vec<_>>(), ["vectorcraft", "cut", "svg", "xyz"]);
}

#[test]
fn file_open_lists_javascript_and_module_files_in_the_scripts_filter() {
    let (_, extensions) = open_filters().find(|(label, _)| *label == "Scripts").expect("File › Open offers a Scripts filter");
    assert!(extensions.contains(&"js"), "the Scripts filter shows JavaScript files");
    assert!(extensions.contains(&"mjs"), "the Scripts filter shows JavaScript module files");
}

#[test]
fn library_open_filters_list_library_formats_first() {
    let filters: Vec<_> = library_open_filters("Swatch libraries", crate::cmd::swatchlib::LIBRARY_EXTS).collect();
    assert_eq!(filters[0], ("Swatch libraries", crate::cmd::swatchlib::LIBRARY_EXTS));
    assert!(filters[0].1.contains(&"ase"));
    assert_eq!(filters[1], ("All readable files", open_exts()));
    assert_eq!(filters[2].0, "VectorCraft");
    let styles: &'static [&'static str] = std::slice::from_ref(&vectorcraft_doc::style_libs::STYLES_EXT);
    for (label, exts) in [("Swatch libraries", crate::cmd::swatchlib::LIBRARY_EXTS), ("Graphic Style Libraries", styles)] {
        let filters: Vec<_> = library_open_filters(label, exts).collect();
        assert_eq!(filters.iter().filter(|f| f.0 == label).count(), 1, "{label} is listed once");
    }
}

/// Other Library…'s Swatch Libraries filter lists the `.ai` and `.eps` documents whose swatches load
/// as a library, and it is the only filter of that label.
#[test]
fn the_swatch_library_filter_lists_ai_and_eps_files() {
    let filters: Vec<_> = library_open_filters("Swatch libraries", crate::cmd::swatchlib::LIBRARY_PICK_EXTS).collect();
    for ext in ["ai", "ait", "eps", "epsf", "ase", "gpl", "acb", "vcswatches"] {
        assert!(filters[0].1.contains(&ext), "{ext}: {:?}", filters[0]);
    }
    assert_eq!(filters.iter().filter(|f| f.0 == "Swatch libraries").count(), 1, "{filters:?}");
    // File › Open still opens a `.ai` as a document, not as a swatch library.
    assert!(!crate::cmd::swatchlib::LIBRARY_EXTS.contains(&"ai") && !opens_as_other("ai"));
}

/// The extensions usage texts list for export: one per writable format, each picking that format
/// (`.png` picks PNG; PNG-8 is asked for by `format`).
#[test]
fn export_extensions_name_every_writable_format() {
    let exts = export_extensions();
    assert_eq!(
        exts,
        [
            "vectorcraft",
            "svg",
            "svgz",
            "pdf",
            "ai",
            "png",
            "jpg",
            "gif",
            "webp",
            "tif",
            "bmp",
            "vctemplate",
            "txt",
            "dxf",
            "eps",
            "emf",
            "wmf",
            "plt",
            "tga",
            "psd",
            "cmx",
            "pct",
            "dwg"
        ]
    );
    for e in exts {
        assert!(format_for_name(&format!("x.{e}")).is_some_and(|f| f.write), "{e}");
    }
}

#[test]
fn formats_query_lists_readers_writers_and_options() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let ids = |k: &str| r[k].as_array().unwrap().iter().map(|v| v.as_str().unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!(
        ids("writable"),
        [
            "vectorcraft",
            "svg",
            "svgz",
            "pdf",
            "ai",
            "png",
            "jpg",
            "gif",
            "webp",
            "tiff",
            "bmp",
            "template",
            "png8",
            "txt",
            "dxf",
            "eps",
            "emf",
            "wmf",
            "hpgl",
            "tga",
            "psd",
            "cmx",
            "pict",
            "dwg"
        ]
    );
    assert!(ids("readable").contains(&"tiff".to_string()) && ids("readable").contains(&"ait".to_string()));
    let png = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "png").unwrap();
    assert_eq!(png["options"]["scale"]["default"], Value::Null);
    assert_eq!(r["openExtensions"].as_array().unwrap().len(), open_exts().len());
}

/// The format ids `command`'s params text lists for `format` (`a|b (default)|c (…)`, up to the
/// first comma), sorted.
fn listed_formats(command: &str) -> Vec<String> {
    let params = crate::cmd::find_command(command).unwrap().params;
    let (_, rest) = params.split_once("format?: ").unwrap_or_else(|| panic!("{command} lists no formats"));
    let list = rest.split(',').next().unwrap_or_default();
    let mut ids: Vec<String> = list.split('|').filter_map(|f| f.split_whitespace().next()).map(str::to_string).collect();
    ids.sort();
    ids
}

/// The params texts of the commands that take any writable format list exactly the formats each
/// command writes (.ai among them).
#[test]
fn export_params_list_every_format_the_command_writes() {
    // DWG export converts in a worker process, or in this one once allowed. Allowing it here gives
    // the same result whether or not another test in this process allowed it first.
    vectorcraft_cad::dwg::allow_in_process();
    let mut s = session(100.0, 80.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 40})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    for command in ["document.serialize", "document.export", "document.exportSelection"] {
        let mut refused = vec![];
        let mut written: Vec<String> = FORMATS
            .iter()
            .filter(|f| s.execute(command, &json!({"format": f.id})).map_err(|e| refused.push(format!("{}: {e}", f.id))).is_ok())
            .map(|f| f.id.to_string())
            .collect();
        written.sort();
        let mut listed = listed_formats(command);
        // Builds without a DWG decoder (web, FreeBSD on aarch64) refuse DWG.
        if !vectorcraft_cad::dwg::DECODES {
            assert!(refused.iter().any(|r| r.starts_with("dwg: ")), "{command} wrote DWG: {written:?}");
            listed.retain(|f| f != "dwg");
        }
        assert_eq!(listed, written, "{command}; refused: {refused:?}");
    }
}

#[test]
fn ranges_parse_one_based() {
    assert_eq!(parse_range("1-3, 5", 5).unwrap(), [0, 1, 2, 4]);
    assert_eq!(parse_range("3-, 1", 4).unwrap(), [2, 3, 0]);
    assert_eq!(parse_range("-2", 4).unwrap(), [0, 1]);
    assert_eq!(parse_range("2,2,1\u{2013}2", 4).unwrap(), [1, 0]);
    for bad in ["", "0", "6", "3-1", "a", "-", "1-9"] {
        assert!(parse_range(bad, 5).is_err(), "{bad:?}");
    }
}

/// Pages in a PDF, counted by importing it (one artboard per page).
fn pdf_pages(bytes: &[u8]) -> usize {
    vectorcraft_pdf::import(bytes).unwrap().artboards.len()
}

#[test]
fn pdf_export_honours_artboard_and_range() {
    let mut s = session(100.0, 80.0, 3);
    let pages = |s: &mut Session, p: Value| pdf_pages(&b64(&s.execute("document.export", &p).unwrap()));
    assert_eq!(pages(&mut s, json!({"format": "pdf"})), 3);
    assert_eq!(pages(&mut s, json!({"format": "pdf", "artboard": 1})), 1);
    assert_eq!(pages(&mut s, json!({"format": "pdf", "artboards": [0, 2]})), 2);
    assert_eq!(pages(&mut s, json!({"format": "pdf", "range": "2-3"})), 2);
    assert_eq!(pdf_pages(&b64(&s.execute("document.serialize", &json!({"format": "pdf", "artboard": 2})).unwrap())), 1);
    assert!(s.execute("document.export", &json!({"format": "pdf", "artboard": 3})).is_err());
    assert!(s.execute("document.export", &json!({"format": "pdf", "range": "1-4"})).is_err());
    // Single-image formats take one artboard.
    assert!(s.execute("document.export", &json!({"format": "png", "range": "1-2"})).is_err());
    let png = b64(&s.execute("document.export", &json!({"format": "png", "range": "2", "scale": 0.5})).unwrap());
    assert_eq!(image::load_from_memory(&png).unwrap().width(), 50);
    assert!(s.execute("document.export", &json!({"format": "png", "scale": "big"})).is_err(), "typed options reject a bad type");
}

#[test]
fn export_without_path_returns_bytes_and_never_retargets() {
    let mut s = session(100.0, 100.0, 1);
    let dir = tmp_dir("retarget");
    let doc_path = dir.join("doc.vectorcraft").to_string_lossy().to_string();
    s.execute("document.save", &json!({"path": doc_path})).unwrap();
    let copy = dir.join("copy.vectorcraft").to_string_lossy().to_string();
    let r = s.execute("document.export", &json!({"path": copy})).unwrap();
    assert_eq!(r["format"], "vectorcraft");
    assert!(vectorcraft_format::sniff(&std::fs::read(&copy).unwrap()));
    assert_eq!(s.doc().unwrap().path.as_deref(), Some(doc_path.as_str()), "exporting the native format keeps the document's path");
    let r = s.execute("document.export", &json!({"format": "jpg"})).unwrap();
    assert_eq!(&b64(&r)[..2], [0xFF, 0xD8]);
    assert!(r.get("path").is_none());
    assert!(s.execute("document.export", &json!({"path": dir.join("x.pmd").to_string_lossy()})).is_err(), "PageMaker can't be written");
    // A never-saved document hands its native bytes back.
    let mut s = session(10.0, 10.0, 1);
    let r = s.execute("document.save", &json!({})).unwrap();
    assert!(vectorcraft_format::sniff(&b64(&r)));
    assert_eq!(s.doc().unwrap().path, None);
    let _ = std::fs::remove_dir_all(dir);
}

/// A red square on a template layer and a blue one on a normal layer above it.
fn template_doc() -> (Session, u64, u64) {
    let mut s = session(100.0, 100.0, 1);
    let template = s.doc().unwrap().doc.layers[0].id.0;
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let red = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let blue = s.execute("shape.rectangle", &json!({"x": 50, "y": 0, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setProps", &json!({"id": template, "template": true})).unwrap();
    (s, red, blue)
}

fn has_red(png: &[u8]) -> bool {
    image::load_from_memory(png).unwrap().to_rgba8().pixels().any(|p| p[0] > 200 && p[2] < 80 && p[3] > 0)
}

#[test]
fn raster_exports_leave_template_layers_out() {
    let (mut s, red, blue) = template_doc();
    let png = b64(&s.execute("document.export", &json!({"format": "png"})).unwrap());
    assert!(!has_red(&png), "no red pixels from the template layer");
    assert!(image::load_from_memory(&png).unwrap().to_rgba8().get_pixel(75, 50)[2] > 200, "the normal layer is exported");
    s.execute("select.set", &json!({"ids": [red, blue]})).unwrap();
    let r = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap();
    assert!(!has_red(&b64(&r)));
    assert!(r["bounds"][0].as_f64().unwrap() > 40.0, "only the blue square (and its stroke) is exported: {}", r["bounds"]);
}

#[test]
fn export_for_screens_one_page_per_pdf_unique_names() {
    let mut s = session(100.0, 80.0, 3);
    s.execute("artboard.setProps", &json!({"index": 0, "name": "Icon"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "Icon"})).unwrap();
    let dir = tmp_dir("screens");
    let folder = dir.to_string_lossy().to_string();
    let r = s
        .execute(
            "document.exportForScreens",
            &json!({"folder": folder, "formats": [{"format": "pdf"}, {"format": "svg", "scale": 2}, {"format": "svg", "scale": 3}, {"format": "png", "scale": 2}]}),
        )
        .unwrap();
    let files: Vec<String> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap().to_string()).collect();
    let names: Vec<&str> = files.iter().map(|f| f.rsplit('/').next().unwrap()).collect();
    assert_eq!(
        names,
        ["Icon.pdf", "Icon.svg", "Icon@2x.png", "Icon-2.pdf", "Icon-2.svg", "Icon-2@2x.png", "Artboard-3.pdf", "Artboard-3.svg", "Artboard-3@2x.png"]
    );
    for f in files.iter().filter(|f| f.ends_with(".pdf")) {
        assert_eq!(pdf_pages(&std::fs::read(f).unwrap()), 1, "{f}");
    }
    // No folder: the files come back as bytes.
    let r = s.execute("document.exportForScreens", &json!({"range": "3", "formats": [{"format": "jpg", "scale": 0.5}]})).unwrap();
    assert_eq!(r["files"][0]["name"], "Artboard-3@0.5x.jpg");
    assert_eq!(image::load_from_memory(&b64(&r["files"][0])).unwrap().width(), 50);
    // A native row: each artboard as a document of its own to edit.
    let r = s.execute("document.exportForScreens", &json!({"range": "1", "formats": [{"format": "vectorcraft"}]})).unwrap();
    assert!(r["files"][0]["name"].as_str().unwrap().ends_with(".vectorcraft"), "{r}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn template_sublayers_are_left_out_too() {
    let mut s = session(100.0, 100.0, 1);
    let sub = s.execute("layer.newSublayer", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setCurrent", &json!({"id": sub})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let red = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 100})).unwrap()["id"].as_u64().unwrap();
    assert_eq!(s.doc().unwrap().doc.ancestry(vectorcraft_doc::NodeId(red)).unwrap().len(), 3, "the square is on a sublayer");
    assert!(has_red(&b64(&s.execute("document.export", &json!({"format": "png"})).unwrap())));
    s.execute("layer.setProps", &json!({"id": sub, "template": true})).unwrap();
    assert!(!has_red(&b64(&s.execute("document.export", &json!({"format": "png"})).unwrap())), "a template sublayer is left out");
    s.execute("select.set", &json!({"ids": [red]})).unwrap();
    assert!(s.execute("document.exportSelection", &json!({"format": "png"})).is_err(), "nothing but template art is selected");
}

/// What the sublayer of [`dressed_layer`] is.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Sublayer {
    /// An ordinary layer that holds a blue square.
    Art,
    /// A template layer that holds the blue square.
    Template,
    /// A template layer that holds nothing.
    EmptyTemplate,
}

/// A 100×80 pt page with one layer dressed by `look`, a fill or an effect of its own. It holds a
/// green square and a sublayer. → the document, the layer and the blue square.
fn dressed_layer(look: &str, sublayer: Sublayer) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, Effect, LayerColor, Node, NodeKind};

    let mut doc = Document::new(100.0, 80.0);
    let square = |doc: &mut Document, r: Rect, c: Color| {
        Node::path(doc.alloc_id(), shapes::rectangle(r), Appearance::basic(Paint::solid(c), Paint::None, 0.0))
    };
    let green = square(&mut doc, Rect::new(10.0, 10.0, 30.0, 30.0), Color::rgb(0.0, 1.0, 0.0));
    let blue = square(&mut doc, Rect::new(60.0, 40.0, 80.0, 60.0), Color::rgb(0.0, 0.0, 1.0));
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    let mut art = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
    let ids = (art.id, blue.id);
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = sublayer != Sublayer::Art;
        if sublayer != Sublayer::EmptyTemplate {
            children.push(std::sync::Arc::new(blue));
        }
    }
    *art.children_mut().unwrap() = vec![std::sync::Arc::new(green), std::sync::Arc::new(notes)];
    if look == "fill" {
        art.appearance.set_fill(Paint::solid(Color::rgb(1.0, 0.0, 0.0)));
    } else {
        // Scales about the center of all the art it reads.
        art.appearance.effects.push(Effect { id: look.into(), params: json!({"scaleH": 50, "scaleV": 50}), visible: true });
    }
    doc.layers = vec![std::sync::Arc::new(art)];
    (doc, ids.0, ids.1)
}

/// The looks of [`dressed_layer`]: a fill, which paints the shapes of its sublayers, and a geometry
/// effect, which measures them.
const LOOKS: [&str; 2] = ["fill", "distort.transform"];

/// The formats [`drawn_file`] is compared in: those that only draw the art, and EPS and SVG.
const DRAWN_FORMATS: [&str; 12] = ["png", "jpg", "tiff", "psd", "svg", "eps", "emf", "wmf", "pict", "dxf", "hpgl", "cmx"];

/// The bytes of `doc` as a `format` file that draw the page. In an EPS those are the preview and the
/// PostScript without its comments, which hold the dates and the document. A plot is HP-GL/2, which
/// holds the pens' colors; HP-GL holds only their numbers.
fn drawn_file(doc: &vectorcraft_doc::Document, format: &str) -> Vec<u8> {
    let params = if format == "hpgl" { json!({"hpglVersion": "hpgl2"}) } else { json!({}) };
    let bytes = super::encode::encode(doc, format, &params).unwrap_or_else(|e| panic!("{format}: {e}"));
    if format != "eps" {
        return bytes;
    }
    let (ps, preview) = vectorcraft_eps::sections(&bytes).unwrap();
    let mut drawn: Vec<u8> = ps.split_inclusive(|b| *b == b'\n').filter(|l| !l.starts_with(b"%")).flatten().copied().collect();
    drawn.extend_from_slice(preview.expect("a preview"));
    drawn
}

/// A layer's own fill and geometry effect draw the same file whether or not a template sublayer
/// holds art, in every format that only draws the art and on the page of an EPS and SVG.
#[test]
fn a_layers_appearance_leaves_out_its_template_sublayers() {
    let mut wrong = vec![];
    for look in LOOKS {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_layer(look, s).0);
        for format in DRAWN_FORMATS {
            let without = drawn_file(&empty, format);
            if drawn_file(&template, format) != without {
                wrong.push((look, format, "draws the template"));
            }
            if drawn_file(&art, format) == without {
                wrong.push((look, format, "leaves out an ordinary sublayer"));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// A 100×80 pt page with a rectangle filled with a pattern. The tile's one object is a layer that
/// holds a sublayer, with a blue square in the middle of the tile, below two green squares in
/// opposite corners, so the tile's art has the same bounds with and without the blue one.
fn patterned_doc(sublayer: Sublayer) -> vectorcraft_doc::Document {
    use craft_geom::{Rect, shapes};
    use std::sync::Arc;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Document, LayerColor, Node, PatternDef, pattern::pattern_paint};

    let mut doc = Document::new(100.0, 80.0);
    let square = |doc: &mut Document, at: f64, c: Color| {
        let path = shapes::rectangle(Rect::new(at, at, at + 5.0, at + 5.0));
        Arc::new(Node::path(doc.alloc_id(), path, Appearance::basic(Paint::solid(c), Paint::None, 0.0)))
    };
    let mut notes = Node::layer(doc.alloc_id(), "Notes", LayerColor::Preset(1));
    let blue = square(&mut doc, 8.0, Color::rgb(0.0, 0.0, 1.0));
    if let NodeKind::Layer { children, template, .. } = &mut notes.kind {
        *template = sublayer != Sublayer::Art;
        if sublayer != Sublayer::EmptyTemplate {
            children.push(blue);
        }
    }
    let mut art = Node::layer(doc.alloc_id(), "Art", LayerColor::Preset(0));
    let greens = [0.0, 15.0].map(|at| square(&mut doc, at, Color::rgb(0.0, 1.0, 0.0)));
    *art.children_mut().unwrap() = std::iter::once(Arc::new(notes)).chain(greens).collect();
    let tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    doc.patterns.push(PatternDef { tile, ..PatternDef::new("Tile", vec![Arc::new(art)]) });
    let page = shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 80.0));
    let filled = Node::path(doc.alloc_id(), page, Appearance::basic(pattern_paint("Tile"), Paint::None, 0.0));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), 0, filled).unwrap();
    doc
}

/// A pattern draws the same file whether or not a template layer in its art holds anything: in its
/// tiles, and in the one color that stands for it in the formats without tiles.
#[test]
fn pattern_tiles_leave_out_their_template_layers() {
    let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(patterned_doc);
    let mut wrong = vec![];
    for format in DRAWN_FORMATS {
        let without = drawn_file(&empty, format);
        if drawn_file(&template, format) != without {
            wrong.push((format, "draws the template"));
        }
        if drawn_file(&art, format) == without {
            wrong.push((format, "leaves out an ordinary sublayer"));
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// The one color that stands for a pattern in a format without tiles is one its art paints: a fill
/// that is hidden or at 0% opacity, or that a guide holds, is passed over.
#[test]
fn the_one_color_of_a_pattern_is_a_fill_its_art_paints() {
    use std::sync::Arc;
    use vectorcraft_doc::Node;

    /// Changes the tile's blue square so that it paints nothing.
    type Unpaint = fn(&mut Node);
    let unpainted: [(&str, Unpaint); 5] = [
        ("a hidden object", |n| n.visible = false),
        ("an object at 0% opacity", |n| n.opacity = 0.0),
        ("a hidden fill", |n| n.appearance.fill_mut().unwrap().visible = false),
        ("a fill at 0% opacity", |n| n.appearance.fill_mut().unwrap().opacity = 0.0),
        ("a guide", |n| {
            if let NodeKind::Path { guide, .. } = &mut n.kind {
                *guide = true;
            }
        }),
    ];
    let green = patterned_doc(Sublayer::EmptyTemplate);
    let mut wrong = vec![];
    for (what, change) in unpainted {
        let mut doc = patterned_doc(Sublayer::Art);
        let art = Arc::make_mut(&mut doc.patterns[0].art[0]);
        let notes = Arc::make_mut(&mut art.children_mut().unwrap()[0]);
        change(Arc::make_mut(&mut notes.children_mut().unwrap()[0]));
        for format in ["wmf", "pict", "dxf", "hpgl", "cmx"] {
            if drawn_file(&doc, format) != drawn_file(&green, format) {
                wrong.push((format, what));
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:?}");
}

/// Save for Web, the pictures drawn as a PNG export draws them, the embedded preview, the bounds of
/// the art and the crop of a selection leave template sublayers out of a layer's own appearance too.
#[test]
fn pictures_and_bounds_leave_template_sublayers_out_of_a_layers_appearance() {
    use crate::cmd::{rasterfx::with_png_export_warnings, webexport};

    for look in LOOKS {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_layer(look, s));
        let web = |doc: &vectorcraft_doc::Document| webexport::render(doc, &webexport::WebSettings::default(), false).unwrap().rgba;
        assert_eq!(web(&template.0), web(&empty.0), "{look}: Save for Web");
        let preview = |doc: &vectorcraft_doc::Document| vectorcraft_render::encode::first_artboard(doc, 100).unwrap().pixels;
        assert_eq!(preview(&template.0), preview(&empty.0), "{look}: embedded preview");
        let holds = |doc: &vectorcraft_doc::Document| with_png_export_warnings(doc, 0, |d| d.node(template.2).is_some()).0;
        assert!(!holds(&template.0) && holds(&art.0), "{look}: a picture drawn as a PNG export");
        let bounds = |doc: &vectorcraft_doc::Document| super::encode::export_art_bounds(doc, "png");
        assert_eq!(bounds(&template.0), bounds(&empty.0), "{look}: bounds of the art");
        let crop = |doc: &vectorcraft_doc::Document| super::export::export_crop(doc, &[template.1]);
        assert_eq!(crop(&template.0), crop(&empty.0), "{look}: crop of a selection");
        assert_ne!(crop(&art.0), crop(&empty.0), "{look}: an ordinary sublayer counts");
        // The crops that CSS rules use, of the layer and of an object of the template.
        for id in [template.1, template.2] {
            let drawn = template.0.without_template_sublayers();
            let expected = super::export::export_crop(&template.0, &[id]);
            assert!(expected.is_some(), "{look}: {id:?}");
            let crop = super::export::ObjectCrops::new(&template.0, &drawn).get(id, false).map(|(crop, _)| crop);
            assert_eq!(crop, expected, "{look}: {id:?}");
        }
        let exported = |doc: &vectorcraft_doc::Document, id| super::isolated(doc, &[id], "Part").unwrap().0;
        assert!(exported(&template.0, template.1).node(template.2).is_some(), "{look}: the layer keeps its template for editing");
        assert!(exported(&template.0, template.2).node(template.2).is_some(), "{look}: an object of the template, chosen itself");
    }
}

/// A session whose document is `doc`.
fn session_of(doc: &vectorcraft_doc::Document) -> Session {
    let mut s = session(100.0, 80.0, 1);
    s.edit("Art", |d, _| {
        *d = doc.clone();
        Ok(())
    })
    .unwrap();
    s
}

/// Fit to Artwork Bounds measures a layer's appearance without its template sublayers.
#[test]
fn fit_to_artwork_bounds_leaves_template_sublayers_out_of_a_layers_appearance() {
    for look in LOOKS.into_iter().chain(["pathfinder.add"]) {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|sublayer| {
            let mut s = session_of(&dressed_layer(look, sublayer).0);
            s.execute("artboard.fitToArt", &json!({"index": 0})).unwrap();
            s.doc().unwrap().doc.artboards[0].rect
        });
        assert_eq!(template, empty, "{look}: a template sublayer is left out");
        assert_ne!(art, empty, "{look}: an ordinary sublayer counts");
    }
}

/// The page of the art's bounds, which a legacy version 7 `.ai` file is written from, is measured
/// without the template sublayers of a layer with an appearance.
#[test]
fn a_page_of_the_arts_bounds_measures_no_template_sublayers() {
    for look in LOOKS {
        let page = |sublayer| {
            let doc = dressed_layer(look, sublayer).0;
            super::encode::art_page("document.export", "ai", &doc, &json!({"useArtboards": false}), false, |_| false).unwrap().unwrap().0.artboards[0]
                .rect
        };
        assert_eq!(page(Sublayer::Template), page(Sublayer::EmptyTemplate), "{look}: a template sublayer is left out");
        assert_ne!(page(Sublayer::Template), page(Sublayer::Art), "{look}: an ordinary sublayer counts");
    }
}

/// A path that [`file_paths`] reads: its sRGB color, its bounds and whether it is visible.
type FilePath = ([u8; 3], craft_geom::Rect, bool);

/// Whether a path is the blue square of [`dressed_layer`].
fn is_blue((color, _, _): &FilePath) -> bool {
    color[2] > 100 && color[2] > color[0] && color[2] > color[1]
}

/// The filled paths and the images that the legacy version 7 `.ai` file `bytes` holds, the paths
/// back to front, with their bounds on its page.
fn file_paths(bytes: &[u8]) -> (Vec<FilePath>, Vec<Vec<u8>>) {
    use vectorcraft_color::Paint;

    let read = vectorcraft_eps::import(bytes).unwrap().document;
    let mut paths = vec![];
    read.walk(|n| {
        if let (NodeKind::Path { path, .. }, Some(Paint::Solid { color, .. })) = (&n.kind, n.appearance.fill().map(|f| &f.paint)) {
            let [r, g, b, _] = color.to_rgba8(1.0);
            paths.push(([r, g, b], path.bounds().unwrap(), read.is_visible(n.id)));
        }
    });
    let mut images: Vec<_> = read.images.values().map(|blob| blob.bytes.to_vec()).collect();
    images.sort();
    (paths, images)
}

/// The paths of [`file_paths`] in a legacy version 7 `.ai` file of the artboard of `doc`.
fn legacy_paths(doc: &vectorcraft_doc::Document) -> Vec<FilePath> {
    file_paths(&super::encode::encode(doc, "ai", &json!({"aiVersion": "7"})).unwrap()).0
}

/// A legacy version 7 `.ai` file of the art's bounds, from Export and from Full Document in Export
/// for Screens, holds the art of a template sublayer that touches those bounds and leaves out
/// template art that is off them.
#[test]
fn a_legacy_file_of_the_arts_bounds_leaves_out_template_art_off_its_page() {
    use craft_geom::Rect;

    for look in LOOKS {
        for (at, held) in [(Rect::new(60.0, 40.0, 80.0, 60.0), false), (Rect::new(20.0, 20.0, 40.0, 40.0), true)] {
            let (mut doc, _, blue) = dressed_layer(look, Sublayer::Template);
            if let NodeKind::Path { path, .. } = &mut doc.node_mut(blue).unwrap().kind {
                *path = craft_geom::shapes::rectangle(at);
            }
            let mut s = session_of(&doc);
            let direct = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false})).unwrap();
            let screens = json!({"fullDocument": true, "formats": [{"format": "ai", "aiVersion": "7"}]});
            let screens = s.execute("document.exportForScreens", &screens).unwrap();
            for file in [&direct, &screens["files"][0]] {
                let paths = file_paths(&b64(file)).0;
                assert_eq!(paths.iter().any(is_blue), held, "{look}: {at:?} {paths:?}");
                assert!(!paths.iter().all(is_blue), "{look}: the art of the layer");
            }
        }
    }
}

/// A legacy version 7 `.ai` file of the art's bounds holds the art that a Transform effect of its
/// own or of its layer moves onto the page, with and without art in a template sublayer.
#[test]
fn a_legacy_file_of_the_arts_bounds_holds_art_that_an_effect_moves_onto_its_page() {
    for on_layer in [true, false] {
        for sublayer in [Sublayer::Template, Sublayer::EmptyTemplate] {
            let (mut doc, layer, _) = dressed_layer("distort.transform", sublayer);
            let art = doc.node_mut(layer).unwrap();
            let mut effect = art.appearance.effects.pop().unwrap();
            effect.params = json!({"moveH": 100});
            let green = art.children().unwrap()[0].id;
            let moved = if on_layer { layer } else { green };
            doc.node_mut(moved).unwrap().appearance.effects.push(effect);
            let options = json!({"format": "ai", "aiVersion": "7", "useArtboards": false});
            let paths = file_paths(&b64(&session_of(&doc).execute("document.export", &options).unwrap())).0;
            let [path] = paths.as_slice() else { panic!("layer {on_layer}: one path: {paths:?}") };
            assert!(!is_blue(path), "layer {on_layer}: the green square");
            assert!((path.1.width() - 20.0).abs() < 0.01 && (path.1.height() - 20.0).abs() < 0.01, "layer {on_layer}: {:?}", path.1);
        }
    }
}

/// A legacy version 7 `.ai` file of the art's bounds holds a group that its Transform effect moves
/// onto the page, where the effect puts it without the art of the template sublayer in the group.
#[test]
fn a_legacy_file_of_the_arts_bounds_holds_a_moved_group_with_a_template_sublayer() {
    let (mut doc, layer, _) = dressed_layer("distort.transform", Sublayer::Template);
    let art = doc.node_mut(layer).unwrap();
    let mut effect = art.appearance.effects.pop().unwrap();
    // About the center of the green square alone it lands left of where both squares put it.
    effect.params = json!({"scaleH": 50, "scaleV": 50, "moveH": 200});
    let children = std::mem::take(art.children_mut().unwrap());
    let mut group = vectorcraft_doc::Node::group(doc.alloc_id(), children);
    group.appearance.effects.push(effect);
    doc.node_mut(layer).unwrap().children_mut().unwrap().push(std::sync::Arc::new(group));
    let options = json!({"format": "ai", "aiVersion": "7", "useArtboards": false});
    let paths = file_paths(&b64(&session_of(&doc).execute("document.export", &options).unwrap())).0;
    let green: Vec<_> = paths.iter().filter(|p| !is_blue(p)).collect();
    let [path] = green.as_slice() else { panic!("one green square: {paths:?}") };
    assert!((path.1.width() - 10.0).abs() < 0.01 && (path.1.height() - 10.0).abs() < 0.01, "{:?}", path.1);
}

/// A legacy version 7 `.ai` file leaves out the art of a template sublayer that the sublayer's own
/// Transform effect moves off the page, and holds it where the effect leaves it on the page.
#[test]
fn a_legacy_file_leaves_out_template_art_that_its_own_effect_moves_off_the_page() {
    for (dx, held) in [(5, true), (100, false)] {
        let (mut doc, _, blue) = dressed_layer("fill", Sublayer::Template);
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": dx}), visible: true };
        let template = doc.parent_of(blue).unwrap();
        doc.node_mut(template).unwrap().appearance.effects.push(effect);
        let paths = legacy_paths(&doc);
        assert_eq!(paths.iter().any(is_blue), held, "moved by {dx}: {paths:?}");
        assert!(!paths.iter().all(is_blue), "moved by {dx}: the art of the layer");
    }
}

/// How the layer of [`dressed_layer`] is held in a document.
#[derive(Clone, Copy, Debug)]
enum Held {
    /// A top-level layer.
    Alone,
    /// A top-level template layer.
    Template,
    /// A template sublayer of a layer with a fill of its own and a green square.
    InFilledLayer,
}

/// A legacy version 7 `.ai` file holds the art of a template sublayer as the document holds it, and
/// the own fill or effect of the layer around it is expanded as if the sublayer were empty, also
/// when that layer is a template itself.
#[test]
fn a_legacy_file_expands_a_layers_appearance_without_its_template_sublayers() {
    let looks = [
        ("fill", json!({})),
        ("distort.transform", json!({"scaleH": 50, "scaleV": 50})),
        ("distort.transform", json!({"moveH": 5, "copies": 1})),
        ("pathfinder.add", json!({})),
        ("stylize.feather", json!({"radius": 2})),
    ];
    let blue = craft_geom::Rect::new(60.0, 40.0, 80.0, 60.0);
    for (look, params) in looks {
        for held in [Held::Alone, Held::Template, Held::InFilledLayer] {
            let file = |sublayer| {
                let (mut doc, layer, _) = dressed_layer(look, sublayer);
                let dressed = doc.node_mut(layer).unwrap();
                if let Some(effect) = dressed.appearance.effects.first_mut() {
                    effect.params = params.clone();
                }
                if let NodeKind::Layer { template, .. } = &mut dressed.kind {
                    *template = !matches!(held, Held::Alone);
                }
                if matches!(held, Held::InFilledLayer) {
                    let mut around = dressed_layer("fill", Sublayer::EmptyTemplate).0.layers.remove(0);
                    let around = std::sync::Arc::make_mut(&mut around);
                    // New ids beside those of the layer it holds.
                    around.id = doc.alloc_id();
                    let children = around.children_mut().unwrap();
                    std::sync::Arc::make_mut(&mut children[0]).id = doc.alloc_id();
                    children[1] = doc.layers.remove(0);
                    doc.layers = vec![std::sync::Arc::new(around.clone())];
                }
                file_paths(&super::encode::encode(&doc, "ai", &json!({"aiVersion": "7"})).unwrap())
            };
            let (paths, images) = file(Sublayer::Template);
            let (template, rest): (Vec<_>, Vec<_>) = paths.into_iter().partition(is_blue);
            let [(_, bounds, true)] = template.as_slice() else { panic!("{look} {params} {held:?}: {template:?}") };
            let moved = [bounds.x0 - blue.x0, bounds.y0 - blue.y0, bounds.x1 - blue.x1, bounds.y1 - blue.y1];
            assert!(moved.iter().all(|d| d.abs() < 0.01), "{look} {params} {held:?}: {bounds:?}");
            if matches!(held, Held::Alone) {
                assert_eq!(images.is_empty(), look != "stylize.feather", "{look} {params}: an image of the layer");
            }
            assert_eq!((rest, images), file(Sublayer::EmptyTemplate), "{look} {params} {held:?}: the rest of the layer");
        }
    }
}

/// A template sublayer of a clipping layer that an effect makes into an image stays clipped, and
/// one in a hidden sublayer stays hidden.
#[test]
fn a_legacy_file_keeps_the_clip_and_visibility_of_template_sublayers() {
    use vectorcraft_doc::{Appearance, Effect, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
    let clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::default());
    let art = doc.node_mut(layer).unwrap();
    art.appearance = Default::default();
    art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
    art.set_clips(true);
    let written = |doc: &vectorcraft_doc::Document| {
        let mut d = doc.clone();
        super::legacy_ai::expand_appearances(&mut d, Default::default());
        d
    };
    let shown = written(&doc);
    let around = shown.ancestry(blue).unwrap();
    assert!(!shown.node(layer).unwrap().clips(), "the layer holds the image");
    assert!(around.iter().any(|id| shown.node(*id).unwrap().clips()), "the template is clipped");
    assert!(shown.is_visible(blue));

    let mut hidden = Node::layer(doc.alloc_id(), "Hidden", LayerColor::Preset(2));
    hidden.visible = false;
    let notes = doc.node_mut(layer).unwrap().children_mut().unwrap().pop().unwrap();
    *hidden.children_mut().unwrap() = vec![notes];
    doc.insert(Some(layer), usize::MAX, hidden).unwrap();
    let out = written(&doc);
    assert!(out.node(blue).is_some() && !out.is_visible(blue));
}

fn assert_bounds(actual: craft_geom::Rect, expected: craft_geom::Rect) {
    let delta = [actual.x0 - expected.x0, actual.y0 - expected.y0, actual.x1 - expected.x1, actual.y1 - expected.y1];
    assert!(delta.iter().all(|d| d.abs() < 0.01), "{actual:?}, expected {expected:?}");
}

fn clips(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> Vec<craft_geom::Rect> {
    use craft_geom::Shape;

    doc.ancestry(id)
        .unwrap()
        .iter()
        .filter_map(|id| doc.node(*id))
        .filter(|n| n.clips())
        .map(|n| {
            let (outline, _) = vectorcraft_render::effects::clip_outline(&n.children().unwrap()[0]).unwrap();
            outline.bounding_box()
        })
        .collect()
}

/// A template sublayer keeps its original clipping region and stacking order when its layer's effect moves the clip.
#[test]
fn a_legacy_file_keeps_the_original_clip_of_template_sublayers() {
    use craft_geom::Rect;
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let original_clip = Rect::new(0.0, 0.0, 70.0, 80.0);
    for look in LOOKS {
        let (mut doc, layer, blue) = dressed_layer(look, Sublayer::Template);
        let clip = Node::path(doc.alloc_id(), craft_geom::shapes::rectangle(original_clip), Appearance::default());
        let red = Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(Rect::new(50.0, 30.0, 75.0, 55.0)),
            Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        let red_id = red.id;
        let art = doc.node_mut(layer).unwrap();
        if let Some(effect) = art.appearance.effects.first_mut() {
            effect.params = json!({"moveH": 5});
        }
        let green = art.children().unwrap()[0].id;
        art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
        if look == "distort.transform" {
            art.children_mut().unwrap().push(std::sync::Arc::new(red));
        }
        art.set_clips(true);
        let ancestry = doc.ancestry(blue).unwrap();
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let NodeKind::Path { path, .. } = &doc.node(blue).unwrap().kind else { panic!("the blue square") };
        assert_bounds(path.bounds().unwrap(), Rect::new(60.0, 40.0, 80.0, 60.0));
        assert!(doc.is_visible(blue));
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1);
        assert_bounds(template_clips[0], original_clip);
        if look == "fill" {
            assert_eq!(doc.ancestry(blue).unwrap(), ancestry);
        } else {
            for id in [green, red_id] {
                assert!(doc.is_visible(id));
                let art_clips = clips(&doc, id);
                assert_eq!(art_clips.len(), 1);
                assert_bounds(art_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
            }
            let members = doc.node(layer).unwrap().children().unwrap();
            let template_ancestry = doc.ancestry(blue).unwrap();
            assert_eq!(template_ancestry[2..], ancestry[1..]);
            assert_eq!(members.len(), 3);
            for (member, id) in members.iter().zip([green, blue, red_id]) {
                assert!(member.clips());
                assert_eq!(doc.ancestry(id).unwrap()[1], member.id);
            }
        }
    }
}

#[test]
fn a_legacy_file_paints_a_released_clip_once_around_template_sublayers() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    let (mut doc, layer, _) = dressed_layer("distort.transform", Sublayer::Template);
    let fill = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let stroke = Paint::solid(Color::rgb(0.0, 0.0, 0.0));
    let mut clip =
        Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::basic(fill.clone(), stroke.clone(), 2.0));
    clip.set_clipping_path(true);
    let red = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(50.0, 30.0, 75.0, 55.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let red_id = red.id;
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let green = art.children().unwrap()[0].id;
    art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
    art.children_mut().unwrap().push(std::sync::Arc::new(red));
    art.set_clips(true);
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    let mut order = vec![];
    let mut fills = vec![];
    let mut strokes = vec![];
    doc.walk(|n| {
        order.push(n.id);
        if n.clips() {
            assert!(!vectorcraft_render::effects::clip_paints(&n.children().unwrap()[0]));
        }
        if n.appearance.fill().is_some_and(|f| f.paint == fill) {
            assert!(!n.is_clipping_path());
            fills.push(n.id);
        }
        if n.appearance.stroke().is_some_and(|s| s.paint == stroke) {
            assert!(!n.is_clipping_path());
            strokes.push(n.id);
        }
    });
    let [fill_id] = fills.as_slice() else { panic!("one fill: {fills:?}") };
    let [stroke_id] = strokes.as_slice() else { panic!("one stroke: {strokes:?}") };
    let at = |id| order.iter().position(|n| *n == id).unwrap();
    assert!(at(*fill_id) < at(green));
    assert!(at(red_id) < at(*stroke_id));
    assert_eq!(clips(&doc, *fill_id).len(), 1);
    assert!(clips(&doc, *stroke_id).is_empty());
}

#[test]
fn a_legacy_file_clips_the_paint_of_a_nested_clip_around_template_sublayers() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let outer = Rect::new(0.0, 0.0, 70.0, 80.0);
    let inner = Rect::new(10.0, 0.0, 90.0, 70.0);
    let fill = Paint::solid(Color::rgb(1.0, 1.0, 0.0));
    let outer_clip = Node::path(doc.alloc_id(), shapes::rectangle(outer), Appearance::default());
    let inner_clip = Node::path(doc.alloc_id(), shapes::rectangle(inner), Appearance::basic(fill.clone(), Paint::None, 0.0));
    let mut sublayer = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let children = art.children_mut().unwrap();
    let members = sublayer.children_mut().unwrap();
    members.push(std::sync::Arc::new(inner_clip));
    members.append(children);
    sublayer.set_clips(true);
    children.extend([std::sync::Arc::new(outer_clip), std::sync::Arc::new(sublayer)]);
    art.set_clips(true);
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    let mut fills = vec![];
    doc.walk(|n| {
        if n.appearance.fill().is_some_and(|f| f.paint == fill) {
            fills.push(n.id);
        }
    });
    let [fill_id] = fills.as_slice() else { panic!("one fill: {fills:?}") };
    let fill_clips = clips(&doc, *fill_id);
    assert_eq!(fill_clips.len(), 2);
    assert_bounds(fill_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
    assert_bounds(fill_clips[1], Rect::new(15.0, 0.0, 95.0, 70.0));
    let template_clips = clips(&doc, blue);
    assert_eq!(template_clips.len(), 2);
    assert_bounds(template_clips[0], outer);
    assert_bounds(template_clips[1], inner);
}

fn feathered_template_container(
    above: bool,
    group: bool,
) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, Effect, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::default());
    let mut inner = if group { Node::group(doc.alloc_id(), vec![]) } else { Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2)) };
    let inner_id = inner.id;
    inner.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let children = art.children_mut().unwrap();
    if above {
        children.swap(0, 1);
    }
    *inner.children_mut().unwrap() = std::mem::take(children);
    children.extend([std::sync::Arc::new(clip), std::sync::Arc::new(inner)]);
    art.set_clips(true);
    (doc, layer, blue, inner_id)
}

#[test]
fn a_legacy_file_restores_template_sublayers_inside_surviving_layers() {
    use craft_geom::Rect;

    for above in [false, true] {
        let (mut doc, layer, blue, inner_id) = feathered_template_container(above, false);
        let outer = Rect::new(0.0, 0.0, 70.0, 80.0);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        assert_eq!(doc.ancestry(inner_id).unwrap(), vec![layer, inner_id]);
        let ancestry = doc.ancestry(blue).unwrap();
        assert_eq!(ancestry[..2], [layer, inner_id]);
        let members = doc.node(inner_id).unwrap().children().unwrap();
        assert_eq!(members.len(), 2);
        assert_eq!(members[usize::from(!above)].id, ancestry[2]);
        let mut images = vec![];
        members[usize::from(above)].walk(&mut |n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(n.id);
            }
        });
        let [image] = images.as_slice() else { panic!("one image: {images:?}") };
        let image_clips = clips(&doc, *image);
        assert_eq!(image_clips.len(), 1);
        assert_bounds(image_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1);
        assert_bounds(template_clips[0], outer);
    }
}

#[test]
fn a_legacy_file_restores_template_sublayers_next_to_rasterized_groups() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Node};

    for above in [false, true] {
        let (mut doc, layer, blue, image) = feathered_template_container(above, true);
        let square = |doc: &mut vectorcraft_doc::Document, rect| {
            Node::path(doc.alloc_id(), shapes::rectangle(rect), Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0))
        };
        let before = square(&mut doc, Rect::new(0.0, 0.0, 10.0, 10.0));
        let after = square(&mut doc, Rect::new(40.0, 40.0, 50.0, 50.0));
        let (before_id, after_id) = (before.id, after.id);
        doc.insert(Some(layer), 1, before).unwrap();
        doc.insert(Some(layer), usize::MAX, after).unwrap();
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        assert!(matches!(doc.node(image).unwrap().kind, NodeKind::Image(_)));
        let image_clips = clips(&doc, image);
        assert_eq!(image_clips.len(), 1);
        assert_bounds(image_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1);
        assert_bounds(template_clips[0], Rect::new(0.0, 0.0, 70.0, 80.0));
        let members = doc.node(layer).unwrap().children().unwrap();
        assert_eq!(members.len(), 4);
        let order = if above { [before_id, blue, image, after_id] } else { [before_id, image, blue, after_id] };
        for (member, id) in members.iter().zip(order) {
            assert_eq!(doc.ancestry(id).unwrap()[1], member.id);
        }
    }
}

#[test]
fn a_legacy_file_leaves_out_template_art_hidden_by_an_empty_clip() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_doc::{Appearance, LayerColor, Node};

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let template = doc.parent_of(blue).unwrap();
    let outer = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 90.0, 80.0)), Appearance::default());
    let a = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 80.0)), Appearance::default());
    let b = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(50.0, 0.0, 90.0, 80.0)), Appearance::default());
    let mut clip = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(a), std::sync::Arc::new(b)]);
    clip.extras_mut().clip_intersect = true;
    assert!(vectorcraft_render::effects::clip_outline(&clip).is_none());
    let mut inner = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5});
    let children = art.children_mut().unwrap();
    let members = inner.children_mut().unwrap();
    members.push(std::sync::Arc::new(clip));
    members.append(children);
    inner.set_clips(true);
    children.extend([std::sync::Arc::new(outer), std::sync::Arc::new(inner)]);
    art.set_clips(true);
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    assert!(doc.node(blue).is_none());
    let template = doc.node(template).unwrap();
    assert!(template.is_template());
    assert!(template.visible);
    assert!(template.children().unwrap().is_empty());
}

/// The art of a template sublayer goes above the image that an effect makes of the layer around it
/// when only templates were above it, and below the image when other art was, also art above a
/// container of the template.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_the_art_above_them() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Effect, LayerColor, Node};

    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    for above in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let mut inner = Node::layer(doc.alloc_id(), "Inner", LayerColor::Preset(2));
        let art = doc.node_mut(layer).unwrap();
        // The fill of a layer that holds only a template has no shape to paint.
        inner.appearance = std::mem::take(&mut art.appearance);
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        let children = art.children_mut().unwrap();
        *inner.children_mut().unwrap() = vec![children.pop().unwrap()];
        children.insert(if above { 0 } else { children.len() }, std::sync::Arc::new(inner));
        if !above {
            // A group that holds only a template, hidden art, a path without paint and one with a
            // gradient of clear stops are no art above the first one.
            let bare = Node::path(
                doc.alloc_id(),
                craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 40.0, 70.0, 50.0)),
                vectorcraft_doc::Appearance::default(),
            );
            let mut faded = doc.reid(&bare);
            faded.appearance.set_fill(clear.clone());
            let template = doc.node(doc.parent_of(blue).unwrap()).unwrap().clone();
            let more = doc.reid(&template);
            let group = Node::group(doc.alloc_id(), vec![std::sync::Arc::new(more)]);
            let green = doc.node(layer).unwrap().children().unwrap()[0].clone();
            let mut hidden = doc.reid(&green);
            hidden.visible = false;
            let more = [group, hidden, bare, faded].map(std::sync::Arc::new);
            doc.node_mut(layer).unwrap().children_mut().unwrap().extend(more);
        }
        super::legacy_ai::expand_appearances(&mut doc, Default::default());
        let members = doc.node(layer).unwrap().children().unwrap();
        let notes = doc.ancestry(blue).unwrap()[1];
        let at = members.iter().position(|c| c.id == notes).unwrap();
        assert_eq!((members.len(), at), if above { (2, 0) } else { (3, 1) }, "art above: {above}");
    }
}

/// The art of a template sublayer goes below the image that an effect makes of the layer around it
/// when that layer paints a fill or the stroke of its clipping path over its contents.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_the_paint_of_the_layer_around_them() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    // A gradient with only clear stops paints nothing (`faded`).
    for (fill, stroke, faded) in [(false, false, false), (true, false, false), (false, true, false), (false, false, true)] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let paint = match (stroke, faded) {
            (true, _) => Paint::solid(Color::rgb(0.0, 0.0, 0.0)),
            (false, true) => clear.clone(),
            (false, false) => Paint::None,
        };
        let clip = Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::basic(Paint::None, paint, 2.0));
        let art = doc.node_mut(layer).unwrap();
        if !fill {
            art.appearance = Default::default();
        }
        if faded {
            art.appearance.set_fill(clear.clone());
        }
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
        art.set_clips(true);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let (mut order, mut images) = (vec![], vec![]);
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(order.len());
            }
            order.push(n.id);
        });
        let [image] = images.as_slice() else { panic!("one image: {images:?}") };
        let at = order.iter().position(|id| *id == blue).unwrap();
        assert_eq!(at < *image, fill || stroke, "fill {fill}, stroke {stroke}, faded {faded}");
    }
}

/// Copies of a layer keep its hidden art. A template sublayer goes below them when hidden art was
/// above it and the file shows hidden art (`hiddenObjects`), and above them otherwise.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_hidden_art_in_copies() {
    use vectorcraft_doc::{ImageBlob, ImageObject, Node};
    use vectorcraft_eps::HiddenObjects;

    let shown = [(false, HiddenObjects::Visible), (true, HiddenObjects::Visible), (true, HiddenObjects::Layer)];
    for (above, shown, image) in shown.into_iter().flat_map(|(above, shown)| [false, true].map(|image| (above, shown, image))) {
        let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
        let mut hidden = if image {
            let png = vectorcraft_render::Rendered { width: 2, height: 2, pixels: [90, 90, 90, 255].repeat(4) }.to_png().unwrap();
            doc.images.insert("gray".into(), ImageBlob::new("image/png", png));
            let xf = craft_geom::Affine::scale_non_uniform(10.0, 10.0);
            let image = ImageObject { key: "gray".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
            Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)))
        } else {
            doc.reid(&doc.node(layer).unwrap().children().unwrap()[0].clone())
        };
        hidden.visible = false;
        let art = doc.node_mut(layer).unwrap();
        art.appearance.effects[0].params = json!({"moveH": 5, "copies": 1});
        let children = art.children_mut().unwrap();
        children.insert(if above { children.len() } else { 0 }, std::sync::Arc::new(hidden));
        super::legacy_ai::expand_appearances(&mut doc, shown);

        let members = doc.node(layer).unwrap().children().unwrap();
        let notes = doc.ancestry(blue).unwrap()[1];
        let at = members.iter().position(|c| c.id == notes).unwrap();
        let below = above && shown == HiddenObjects::Visible;
        assert_eq!(at, if below { 0 } else { members.len() - 1 }, "hidden art above: {above}, {shown:?}, image: {image}");
        let mut kept = 0;
        doc.walk(|n| kept += usize::from(!n.visible && !n.is_template()));
        assert!(kept > 0, "the copies hold the hidden art");
    }
}

/// A brush can draw art in its own colors on a stroke whose gradient has only clear stops, so a
/// template sublayer stays below a brushed path.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_a_brush_on_a_clear_gradient() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    let clear = [0.0, 1.0].map(|at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) });
    let clear = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, clear.to_vec()))));
    for brushed in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let mut look = Appearance::basic(Paint::None, clear.clone(), 2.0);
        look.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(60.0, 40.0, 70.0, 50.0));
        let path = Node::path(doc.alloc_id(), square, look);
        let art = doc.node_mut(layer).unwrap();
        art.appearance = Default::default();
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        art.children_mut().unwrap().push(std::sync::Arc::new(path));
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let members = doc.node(layer).unwrap().children().unwrap();
        let notes = doc.ancestry(blue).unwrap()[1];
        let at = members.iter().position(|c| c.id == notes).unwrap();
        assert_eq!((members.len(), at), (2, usize::from(!brushed)), "brushed: {brushed}");
    }
}

/// The image that an effect makes of a hidden group in copies holds none of the group's hidden art,
/// so the template sublayer that was under that art goes above the copies.
#[test]
fn a_legacy_file_keeps_template_sublayers_above_the_images_of_hidden_groups() {
    use vectorcraft_doc::{Effect, Node};
    use vectorcraft_eps::HiddenObjects;

    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let mut hidden = doc.reid(&doc.node(layer).unwrap().children().unwrap()[0].clone());
    hidden.visible = false;
    let id = doc.alloc_id();
    let art = doc.node_mut(layer).unwrap();
    art.appearance.effects[0].params = json!({"moveH": 5, "copies": 1});
    let children = art.children_mut().unwrap();
    let mut group = Node::group(id, std::mem::take(children));
    group.children_mut().unwrap().push(std::sync::Arc::new(hidden));
    group.visible = false;
    group.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
    children.push(std::sync::Arc::new(group));
    super::legacy_ai::expand_appearances(&mut doc, HiddenObjects::Visible);

    let members = doc.node(layer).unwrap().children().unwrap();
    let notes = doc.ancestry(blue).unwrap()[1];
    assert_eq!(members.iter().position(|c| c.id == notes), Some(members.len() - 1));
}

/// A template sublayer stays between the art around it, under the stroke of a clipping path whose
/// own effect expands, also when an effect of the layer moves the clip.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_the_stroke_of_an_expanded_clip() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    for look in LOOKS {
        let (mut doc, layer, blue) = dressed_layer(look, Sublayer::Template);
        let stroke = Paint::solid(Color::rgb(0.0, 0.0, 0.0));
        let mut clip =
            Node::path(doc.alloc_id(), shapes::rectangle(Rect::new(0.0, 0.0, 70.0, 80.0)), Appearance::basic(Paint::None, stroke.clone(), 2.0));
        clip.appearance.effects.push(Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true });
        let red = Node::path(
            doc.alloc_id(),
            shapes::rectangle(Rect::new(50.0, 30.0, 75.0, 55.0)),
            Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
        );
        let red_id = red.id;
        let art = doc.node_mut(layer).unwrap();
        if let Some(effect) = art.appearance.effects.first_mut() {
            effect.params = json!({"moveH": 5});
        }
        let green = art.children().unwrap()[0].id;
        art.children_mut().unwrap().insert(0, std::sync::Arc::new(clip));
        art.children_mut().unwrap().push(std::sync::Arc::new(red));
        art.set_clips(true);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let (mut order, mut strokes) = (vec![], vec![]);
        doc.walk(|n| {
            if n.appearance.stroke().is_some_and(|s| s.paint == stroke) {
                strokes.push(order.len());
            }
            order.push(n.id);
        });
        let [stroke_at] = strokes.as_slice() else { panic!("{look}: one stroke: {strokes:?}") };
        let at = |id| order.iter().position(|n| *n == id).unwrap();
        assert!(at(green) < at(blue) && at(blue) < at(red_id) && at(red_id) < *stroke_at, "{look}: the template keeps its place");
        assert!(doc.is_visible(blue), "{look}");
        let template_clips = clips(&doc, blue);
        assert_eq!(template_clips.len(), 1, "{look}");
        assert_bounds(template_clips[0], Rect::new(5.0, 0.0, 75.0, 80.0));
    }
}

/// A template sublayer keeps the opacity and opacity mask of a group around it when an effect of the
/// layer around the group makes an image of it. One without opacity stays out of the file, also with
/// hidden objects written as visible.
#[test]
fn a_legacy_file_keeps_the_transparency_of_a_group_around_template_sublayers() {
    use vectorcraft_doc::{Effect, Node, OpacityMask};

    for opacity in [0.0, 0.5, 1.0] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let template = doc.parent_of(blue).unwrap();
        let mut group = Node::group(doc.alloc_id(), vec![]);
        group.opacity = opacity;
        let mask = (*doc.node(layer).unwrap().children().unwrap()[0]).clone();
        group.extras_mut().mask = Some(Box::new(OpacityMask::new(doc.reid(&mask), false)));
        let art = doc.node_mut(layer).unwrap();
        art.appearance = Default::default();
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        let children = art.children_mut().unwrap();
        *group.children_mut().unwrap() = vec![children.pop().unwrap()];
        children.push(std::sync::Arc::new(group));
        let file = super::encode::encode(&doc, "ai", &json!({"aiVersion": "7", "hiddenObjects": "visible"})).unwrap();
        assert_eq!(file_paths(&file).0.iter().any(is_blue), opacity > 0.0, "opacity {opacity}");
        super::legacy_ai::expand_appearances(&mut doc, Default::default());
        let kept = doc.node(template).unwrap();
        assert_eq!(kept.opacity, opacity);
        assert!(kept.extras().mask.is_some(), "opacity {opacity}");
    }
}

/// A template sublayer keeps the blending mode and opacity mask of each of the two groups around it
/// when an effect of the layer around them makes an image of both.
#[test]
fn a_legacy_file_keeps_the_blending_modes_and_masks_of_nested_groups_around_template_sublayers() {
    use std::sync::Arc;
    use vectorcraft_color::BlendMode;
    use vectorcraft_doc::{Effect, Node, OpacityMask};

    for masked in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let green = doc.node(layer).unwrap().children().unwrap()[0].clone();
        let mut held = doc.node_mut(layer).unwrap().children_mut().unwrap().pop().unwrap();
        for blend in [BlendMode::Multiply, BlendMode::Screen] {
            let mut group = Node::group(doc.alloc_id(), vec![held]);
            if masked {
                group.extras_mut().mask = Some(Box::new(OpacityMask::new(doc.reid(&green), blend == BlendMode::Screen)));
            } else {
                group.blend = blend;
            }
            held = Arc::new(group);
        }
        let art = doc.node_mut(layer).unwrap();
        art.appearance = Default::default();
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        art.children_mut().unwrap().push(held);
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let around: Vec<_> = doc.ancestry(blue).unwrap().into_iter().filter(|id| *id != blue).map(|id| doc.node(id).unwrap()).collect();
        let blends: Vec<_> = around.iter().map(|n| n.blend).filter(|b| *b != BlendMode::Normal).collect();
        assert_eq!(blends, if masked { vec![] } else { vec![BlendMode::Screen, BlendMode::Multiply] });
        let clips: Vec<_> = around.iter().filter_map(|n| n.extras().mask.as_ref().map(|m| m.clip)).collect();
        assert_eq!(clips, if masked { vec![true, false] } else { vec![] });
    }
}

/// A path without opacity still shapes the fill of the group around it: a template sublayer below
/// that group goes below the image made of them, and above it when the group has no fill.
#[test]
fn a_legacy_file_keeps_template_sublayers_under_a_fill_shaped_by_a_path_without_opacity() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, Node};

    for filled in [false, true] {
        let (mut doc, layer, blue) = dressed_layer("fill", Sublayer::Template);
        let art = doc.node_mut(layer).unwrap();
        let appearance = std::mem::take(&mut art.appearance);
        art.appearance.effects.push(Effect { id: "stylize.feather".into(), params: json!({"radius": 2}), visible: true });
        let mut clear = doc.reid(&doc.node(layer).unwrap().children().unwrap()[0].clone());
        clear.opacity = 0.0;
        let mut group = Node::group(doc.alloc_id(), vec![Arc::new(clear)]);
        if filled {
            group.appearance = appearance;
        }
        doc.node_mut(layer).unwrap().children_mut().unwrap().push(Arc::new(group));
        super::legacy_ai::expand_appearances(&mut doc, Default::default());

        let (mut order, mut images) = (vec![], vec![]);
        doc.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                images.push(order.len());
            }
            order.push(n.id);
        });
        let [image] = images.as_slice() else { panic!("one image: {images:?}") };
        let at = order.iter().position(|id| *id == blue).unwrap();
        assert_eq!(at < *image, filled, "filled {filled}");
    }
}

/// Full Document in Export for Screens writes the same legacy `.ai` art as Export does for the art's
/// bounds.
#[test]
fn legacy_full_document_screens_export_draws_the_art_that_export_does() {
    let mut s = session_of(&dressed_layer("distort.transform", Sublayer::Template).0);
    let direct = b64(&s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false})).unwrap());
    let screens = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "ai", "aiVersion": "7"}]})).unwrap();
    let screens = b64(&screens["files"][0]);
    let operators = |bytes: &[u8]| bytes.split(|b| *b == b'\n').filter(|l| !l.starts_with(b"%")).map(<[u8]>::to_vec).collect::<Vec<_>>();
    assert_eq!(operators(&screens), operators(&direct));
    let imported = vectorcraft_eps::import(&screens).unwrap().document;
    let mut has_visible_path = false;
    imported.walk(|n| has_visible_path |= matches!(n.kind, vectorcraft_doc::NodeKind::Path { .. }) && imported.is_visible(n.id));
    assert!(has_visible_path);
}

/// A document whose only art is in a template sublayer has no visible art to measure, whatever the
/// layer around it paints: Full Document and an export of the art's bounds refuse it as a legacy
/// `.ai` file, as they do in the other formats.
#[test]
fn legacy_exports_of_the_arts_bounds_refuse_only_template_art() {
    for look in LOOKS {
        let (mut doc, layer, _) = dressed_layer(look, Sublayer::Template);
        doc.node_mut(layer).unwrap().children_mut().unwrap().remove(0);
        let mut s = session_of(&doc);
        for format in [json!({"format": "ai", "aiVersion": "7"}), json!({"format": "png"})] {
            let screens = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [format]}));
            assert!(screens.unwrap_err().to_string().contains("no visible art"), "{look}: {format}");
        }
        let page = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false}));
        assert!(page.unwrap_err().to_string().contains("no visible art"), "{look}");
    }
}

/// A document whose one object is an instance of a symbol with the art of [`dressed_layer`]. → the
/// document, the instance and the blue square.
fn dressed_instance(look: &str, sublayer: Sublayer) -> (vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId) {
    use vectorcraft_doc::{LayerColor, Node, Symbol};

    let (mut doc, _, blue) = dressed_layer(look, sublayer);
    let art = doc.layers.pop().unwrap();
    doc.symbols.push(Symbol { name: "S".into(), art, dynamic: false });
    let layer = Node::layer(doc.alloc_id(), "Instances", LayerColor::Preset(0));
    let layer_id = layer.id;
    doc.layers.push(std::sync::Arc::new(layer));
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Default::default() });
    let id = instance.id;
    doc.insert(Some(layer_id), 0, instance).unwrap();
    (doc, id, blue)
}

/// A legacy version 7 `.ai` file writes symbol art as the document holds it, template sublayers
/// included. The art that an instance's own effect is expanded into, and an image flattened with the
/// instance under it, are drawn without them.
#[test]
fn a_legacy_file_expands_and_flattens_symbol_art_without_its_template_sublayers() {
    use vectorcraft_doc::{Effect, ImageBlob, ImageObject, Node};

    let blue = craft_geom::Rect::new(60.0, 40.0, 80.0, 60.0);
    let plain = legacy_paths(&dressed_instance("fill", Sublayer::Template).0);
    assert!(plain.iter().any(|(_, r, _)| (r.x0 - blue.x0).abs() < 0.01 && (r.y1 - blue.y1).abs() < 0.01), "{plain:?}");

    let expanded = |sublayer| {
        let (mut doc, id, _) = dressed_instance("fill", sublayer);
        let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        doc.node_mut(id).unwrap().appearance.effects.push(effect);
        legacy_paths(&doc)
    };
    assert_eq!(expanded(Sublayer::Template), expanded(Sublayer::EmptyTemplate));
    assert_ne!(expanded(Sublayer::Art), expanded(Sublayer::EmptyTemplate));

    let flattened = |sublayer| {
        let (mut doc, _, _) = dressed_instance("fill", sublayer);
        let png = vectorcraft_render::Rendered { width: 2, height: 2, pixels: [90, 90, 90, 255].repeat(4) }.to_png().unwrap();
        doc.images.insert("gray".into(), ImageBlob::new("image/png", png));
        let xf = craft_geom::Affine::scale_non_uniform(50.0, 40.0);
        let image = ImageObject { key: "gray".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
        let mut image = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
        image.opacity = 0.5;
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), usize::MAX, image).unwrap();
        let bytes = super::encode::encode(&doc, "ai", &json!({"aiVersion": "7"})).unwrap();
        let read = vectorcraft_eps::import(&bytes).unwrap().document;
        read.images.values().map(|blob| blob.bytes.to_vec()).collect::<Vec<_>>()
    };
    let empty = flattened(Sublayer::EmptyTemplate);
    assert_eq!(empty.len(), 1);
    assert_eq!(flattened(Sublayer::Template), empty);
    assert_ne!(flattened(Sublayer::Art), empty);
}

/// The art that an instance's effect is expanded into leaves out the template sublayers of a symbol
/// that a repeat also shows, whose art keeps them.
#[test]
fn a_legacy_file_expands_an_instance_without_templates_when_a_repeat_shows_its_symbol() {
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Effect, Node, RepeatSpec};

    let (mut doc, id, _) = dressed_instance("fill", Sublayer::Template);
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    let source = doc.reid(&doc.node(id).unwrap().clone());
    let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec::grid(vec![std::sync::Arc::new(source)], 5.0, 5.0)));
    let layer = doc.layers[0].id;
    doc.insert(Some(layer), usize::MAX, repeat).unwrap();
    let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(effect);
    assert!(matches!(doc.with_read_symbols_apart(), std::borrow::Cow::Owned(_)), "the instance and the repeat show the symbol apart");
    super::legacy_ai::expand_appearances(&mut doc, Default::default());

    let filled = |c: Color| {
        let mut found = 0;
        // The repeat is above the instance.
        doc.layers[0].children().unwrap()[0].walk(&mut |n| {
            found += usize::from(matches!(n.appearance.fill_paint(), Paint::Solid { color, .. } if color == c));
        });
        found
    };
    assert_eq!((filled(Color::rgb(0.0, 1.0, 0.0)), filled(Color::rgb(0.0, 0.0, 1.0))), (1, 0), "the green square and no template");
}

/// The guide path that takes the room of a template sublayer in the art of a symbol with 9-slice
/// guides is not in the art that an instance's effect is expanded into.
#[test]
fn a_legacy_file_expands_an_instance_with_nine_slice_guides_without_guide_paths() {
    use vectorcraft_doc::{Effect, SymbolNineSlice};

    let (mut doc, id, _) = dressed_instance("fill", Sublayer::Template);
    doc.set_symbol_nine_slice("S", Some(SymbolNineSlice::default()));
    let effect = Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    doc.node_mut(id).unwrap().appearance.effects.push(effect);
    let mut read = 0;
    doc.without_template_sublayers().symbols[0].art.walk(&mut |n| read += usize::from(n.is_guide()));
    assert_eq!(read, 1, "the art that the effect reads has the guide path");
    super::legacy_ai::expand_appearances(&mut doc, Default::default());
    let mut expanded = 0;
    doc.walk(|n| expanded += usize::from(n.is_guide()));
    assert_eq!(expanded, 0, "guide paths in the expanded art");
}

/// Whether the art of the first symbol of `doc` holds the object `id`.
fn symbol_holds(doc: &vectorcraft_doc::Document, id: vectorcraft_doc::NodeId) -> bool {
    let mut holds = false;
    doc.symbols[0].art.walk(&mut |n| holds |= n.id == id);
    holds
}

/// An exported selection, in Export Selection and in Export for Screens, draws a symbol without its
/// template sublayers, and the document that the file carries for editing keeps their art. A legacy
/// version 7 `.ai` file, which carries no such document, leaves the art out.
#[test]
fn an_exported_selection_keeps_template_sublayers_for_editing_only() {
    for look in LOOKS {
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_instance(look, s));
        let blue = template.2;
        let export = |(doc, instance, _): &(vectorcraft_doc::Document, vectorcraft_doc::NodeId, vectorcraft_doc::NodeId), p: &Value| {
            let mut s = session_of(doc);
            s.execute("select.set", &json!({"ids": [instance.0]})).unwrap();
            let one = b64(&s.execute("document.exportSelection", p).unwrap());
            let screens = s.execute("document.exportForScreens", &json!({"selection": "one", "formats": [p]})).unwrap();
            [one, b64(&screens["files"][0])]
        };
        let native = |bytes: &[u8], format: &str| match format {
            "svg" => vectorcraft_format::base64_decode(&vectorcraft_svg::editing(std::str::from_utf8(bytes).unwrap()).unwrap().data).unwrap(),
            "eps" => vectorcraft_eps::native(bytes).unwrap(),
            _ => bytes.to_vec(),
        };
        for p in [json!({"format": "vectorcraft"}), json!({"format": "svg", "svg": {"preserveEditing": true}}), json!({"format": "eps"})] {
            for bytes in export(&template, &p) {
                let carried = vectorcraft_format::load(&native(&bytes, p["format"].as_str().unwrap())).unwrap();
                assert!(symbol_holds(&carried, blue), "{look}: {p} carries the template");
            }
        }
        let png = json!({"format": "png"});
        assert_eq!(export(&template, &png), export(&empty, &png), "{look}: the picture");
        // The operators of the file, without the comments, which hold the dates.
        let legacy = |part| {
            export(part, &json!({"format": "ai", "aiVersion": "7"}))
                .map(|bytes| bytes.split(|b| *b == b'\n').filter(|l| !l.starts_with(b"%")).map(<[u8]>::to_vec).collect::<Vec<_>>())
        };
        assert_eq!(legacy(&template), legacy(&empty), "{look}: version 7");
        assert_ne!(legacy(&art), legacy(&empty), "{look}: version 7 with an ordinary sublayer");
    }
}

/// Full Document in Export for Screens keeps template sublayers for editing and measures the
/// artboard without them.
#[test]
fn an_exported_full_document_keeps_template_sublayers_for_editing_only() {
    let (doc, _, blue) = dressed_layer("distort.transform", Sublayer::Template);
    let mut s = session_of(&doc);
    let screens = s.execute("document.exportForScreens", &json!({"fullDocument": true, "formats": [{"format": "vectorcraft"}]})).unwrap();
    let carried = vectorcraft_format::load(&b64(&screens["files"][0])).unwrap();
    assert!(carried.node(blue).is_some());
    let held = vectorcraft_render::encode::art_bounds(&dressed_layer("distort.transform", Sublayer::Art).0).unwrap();
    let page = carried.artboards[0].rect;
    assert!(page.width() < held.width() && page.height() < held.height());
}

/// The crop of an exported symbol instance leaves template sublayers out of its symbol art's
/// appearance, and the exported definition keeps them.
#[test]
fn symbol_instance_crops_leave_template_sublayers_out_of_symbol_art() {
    for look in LOOKS {
        let crop = |sublayer| {
            let (doc, id, blue) = dressed_instance(look, sublayer);
            let (exported, _) = super::isolated(&doc, &[id], "Part").unwrap();
            assert_eq!(symbol_holds(&exported, blue), sublayer != Sublayer::EmptyTemplate, "{look}: the exported symbol art");
            super::export::export_crop(&doc, &[id]).unwrap()
        };
        let [art, template, empty] = [Sublayer::Art, Sublayer::Template, Sublayer::EmptyTemplate].map(crop);
        assert_eq!(template, empty, "{look}: template art leaves the crop unchanged");
        assert_ne!(art, empty, "{look}: an ordinary sublayer counts");
    }
}

/// An instance of a symbol whose only art is in a template sublayer has no crop, with and without an
/// appearance that reads the sublayer, so it can't be exported alone, also from a clipping group.
#[test]
fn an_instance_of_template_art_alone_has_no_crop() {
    use std::sync::Arc;
    use vectorcraft_doc::{Appearance, Node};

    for (dressed, clipped) in [(true, false), (false, false), (true, true), (false, true)] {
        for (sublayer, exported) in [(Sublayer::Art, true), (Sublayer::Template, false), (Sublayer::EmptyTemplate, false)] {
            let (mut doc, id, _) = dressed_instance("fill", sublayer);
            let art = Arc::make_mut(&mut doc.symbols[0].art);
            art.children_mut().unwrap().remove(0);
            if !dressed {
                art.appearance = Default::default();
            }
            if clipped {
                let region = craft_geom::shapes::rectangle(craft_geom::Rect::new(50.0, 30.0, 90.0, 70.0));
                let path = Arc::new(Node::path(doc.alloc_id(), region, Appearance::default()));
                let (group, clip) = (doc.alloc_id(), path.id);
                let members = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
                let instance = members.remove(0);
                members.push(Arc::new(Node::new(group, NodeKind::Group { children: vec![path, instance], clip: true })));
                // The clipping path itself has the box of its region, also when it is one of a group.
                let box_of_clip = Some(craft_geom::Rect::new(50.0, 30.0, 90.0, 70.0));
                assert_eq!(super::export::export_crop(&doc, &[clip]), box_of_clip, "{sublayer:?}: the clipping path");
                assert_eq!(super::export::export_crop(&doc, &[clip, id]), box_of_clip, "{sublayer:?}: the clipping path and the instance");
                let mut grouped = doc.clone();
                let mask = grouped.alloc_id();
                let first = grouped.node_mut(group).unwrap().children_mut().unwrap().first_mut().unwrap();
                *first = Arc::new(Node::group(mask, vec![first.clone()]));
                assert_eq!(super::export::export_crop(&grouped, &[clip]), box_of_clip, "{sublayer:?}: a path of the clipping group");
            }
            let what = format!("{sublayer:?}, with a fill: {dressed}, in a clipping group: {clipped}");
            assert_eq!(super::isolated(&doc, &[id], "Part").is_some(), exported, "{what}");

            // CSS has a rule for the instance only when it draws. Alone and without one, it is an error.
            let mut s = session_of(&doc);
            let square = s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
            let picked = json!({"ids": [id.0, square], "rasterize": true, "unnamed": true});
            for p in [json!({"scope": "all", "rasterize": true, "unnamed": true}), picked] {
                let css = s.execute("css.export", &p).unwrap();
                assert_eq!(css["rules"], 1 + usize::from(exported), "{what}: css.export {p}");
            }
            let alone = s.execute("css.export", &json!({"ids": [id.0], "rasterize": true, "unnamed": true}));
            assert_eq!(alone.is_ok(), exported, "{what}: css.export of the instance alone");
        }
    }
}

/// The bleed check measures symbol art without its template sublayers: art that ends at the trim edge
/// is short of the bleed although template art reaches past it, and symbol art that is all template
/// art draws nothing.
#[test]
fn the_bleed_check_measures_symbol_art_as_the_page_draws_it() {
    let short = |doc: &vectorcraft_doc::Document| super::pdf::short_of_bleed(doc, [9.0; 4], None, false);
    for (sublayer, count) in [(Sublayer::Art, 0), (Sublayer::Template, 1), (Sublayer::EmptyTemplate, 1)] {
        let mut doc = dressed_instance("fill", sublayer).0;
        // The green square ends at the right edge, and the blue one is past the bleed.
        doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 30.0, 80.0);
        assert_eq!(short(&doc), count, "{sublayer:?}");
    }
    let mut doc = dressed_instance("fill", Sublayer::Template).0;
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().remove(0);
    // The right edge is at the side of the square that measures an instance without art.
    doc.artboards[0].rect = craft_geom::Rect::new(-100.0, -100.0, vectorcraft_doc::SYMBOL_HALF, 100.0);
    assert_eq!(short(&doc), 0, "symbol art that is all template art");
}

/// 9-slice guides cut the box of all of a symbol's art, template art included. The bleed check
/// measures an instance where those guides place it, without the template art, which can also lie in
/// a symbol that the art shows.
#[test]
fn the_bleed_check_places_9_slice_art_by_the_box_with_the_template_art() {
    use craft_geom::{Affine, Point, Rect};
    use std::sync::Arc;
    use vectorcraft_doc::{Node, Symbol, SymbolNineSlice};

    // The green square lies in the top left cell, which keeps its size.
    let guides = SymbolNineSlice::new(0.3, 0.45, 0.1, 0.1).unwrap();
    for nested in [false, true] {
        for (sublayer, count) in [(Sublayer::Art, 0), (Sublayer::Template, 1)] {
            let (mut doc, id, _) = dressed_instance("fill", sublayer);
            let art = Arc::make_mut(&mut doc.symbols[0].art);
            art.appearance = Default::default();
            if nested {
                let notes = art.children_mut().unwrap().remove(1);
                let (group, inner) = (doc.alloc_id(), doc.alloc_id());
                doc.symbols.push(Symbol { name: "Notes".into(), art: Arc::new(Node::group(group, vec![notes])), dynamic: false });
                let shown = Node::new(inner, NodeKind::SymbolInstance { symbol: "Notes".into(), xf: Affine::IDENTITY });
                Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().push(Arc::new(shown));
            }
            doc.set_symbol_nine_slice("S", Some(guides));
            let wide = Affine::scale_non_uniform(3.0, 1.0);
            if let NodeKind::SymbolInstance { xf, .. } = &mut doc.node_mut(id).unwrap().kind {
                *xf = wide;
            }
            // The right edge of the page is where the page draws that of the green square.
            let edge = doc.symbol_slice_map("S", wide).unwrap().map_point(Point::new(30.0, 20.0)).x;
            assert!((edge - 50.0).abs() < 1e-6, "{sublayer:?}, nested: {nested}: {edge}");
            doc.artboards[0].rect = Rect::new(0.0, 0.0, edge, 80.0);
            assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), count, "{sublayer:?}, nested: {nested}");
        }
    }
}

/// Type in a missing font on a template sublayer, which no page draws, gives no substitution warning.
#[test]
fn template_type_in_a_missing_font_gives_no_substitution_warning() {
    use vectorcraft_doc::{CharStyle, Node, RepeatKind, RepeatSpec, TextObject};

    for look in ["none", "fill", "repeat"] {
        for (sublayer, warned) in [(Sublayer::Art, true), (Sublayer::Template, false)] {
            let (mut doc, layer, blue) = dressed_layer("fill", sublayer);
            if look != "fill" {
                doc.node_mut(layer).unwrap().appearance = Default::default();
            }
            let style = CharStyle { font_family: "No Such Font Family".into(), ..Default::default() };
            let text = TextObject::point(craft_geom::Point::new(40.0, 40.0), "x", style);
            *doc.node_mut(blue).unwrap() = Node::new(blue, NodeKind::Text(Box::new(text)));
            if look == "repeat" {
                // Its box places the copies of the square, so the repeat keeps the template layer.
                let source = std::mem::take(doc.node_mut(layer).unwrap().children_mut().unwrap());
                let center = craft_geom::Point::new(50.0, 40.0);
                let kind = RepeatKind::Radial { instances: 3, radius: 20.0, center, reverse_overlap: false, start_angle: 0.0, end_angle: 360.0 };
                let repeat = Node::new(doc.alloc_id(), NodeKind::Repeat(RepeatSpec { kind, source }));
                doc.insert(Some(layer), 0, repeat).unwrap();
            }
            let named = |warnings: &[String]| warnings.iter().any(|w| w.contains("No Such Font Family"));
            for (format, params) in [("png", json!({})), ("pdf", json!({"preserveEditing": false})), ("eps", json!({}))] {
                let (_, warnings) = super::encode::encode_with_warnings(&doc, format, &params).unwrap();
                assert_eq!(named(&warnings), warned, "{format}, {sublayer:?}, look {look}: {warnings:?}");
            }
            let (_, warnings) = crate::cmd::rasterfx::with_png_export_warnings(&doc, 0, |_| ());
            assert_eq!(named(&warnings), warned, "a picture, {sublayer:?}, look {look}: {warnings:?}");
        }
    }
}

/// The crop of an exported instance that has an effect leaves the template sublayer of its symbol out,
/// as the file does, also when an instance without one, which isn't exported, shows the symbol, on its
/// own or in a repeat that its box places. The CSS rule of the instance's picture has the crop's size.
#[test]
fn a_symbol_instance_crop_leaves_out_template_art_that_another_instance_keeps() {
    let crop = |sublayer, beside: &str| {
        let (mut doc, id, _) = dressed_instance("fill", sublayer);
        // Nothing in the symbol's art reads its template sublayer.
        std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
        doc.node_mut(id).unwrap().appearance.effects.push(effect);
        if beside != "nothing" {
            let mut other = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "S".into(), xf: Default::default() });
            if beside == "a repeat" {
                let spec = vectorcraft_doc::RepeatSpec::radial(vec![std::sync::Arc::new(other)], 3, Some(40.0));
                other = vectorcraft_doc::Node::new(doc.alloc_id(), NodeKind::Repeat(spec));
            }
            let layer = doc.layers[0].id;
            doc.insert(Some(layer), 0, other).unwrap();
        }
        let css = session_of(&doc).execute("css.selection", &json!({"ids": [id.0], "rasterize": true})).unwrap()["css"].clone();
        (super::export::export_crop(&doc, &[id]).unwrap(), css)
    };
    let (empty, empty_css) = crop(Sublayer::EmptyTemplate, "nothing");
    let (art, art_css) = crop(Sublayer::Art, "nothing");
    assert_ne!(art, empty, "an ordinary sublayer counts");
    assert_ne!(art_css, empty_css, "an ordinary sublayer counts in the CSS rule");
    for beside in ["nothing", "an instance", "a repeat"] {
        let (template, template_css) = crop(Sublayer::Template, beside);
        assert_eq!(template, empty, "beside it: {beside}");
        assert_eq!(template_css, empty_css, "the CSS rule, beside it: {beside}");
    }
}

/// The crop of exported type that shows a symbol as an inline graphic goes by the file, which holds
/// the type alone: an effect on an instance that isn't exported reads the symbol without its template
/// sublayer, but the graphic keeps its place, and so do the letters after it.
#[test]
fn an_inline_graphic_crop_is_the_same_beside_an_instance_with_an_effect() {
    use vectorcraft_doc::{
        CharStyle, Node, TextObject,
        text::{InlineArt, TextRun},
    };

    let (mut doc, beside, _) = dressed_instance("fill", Sublayer::Template);
    // Nothing in the symbol's art reads its template sublayer.
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    let mut text = TextObject::point(craft_geom::Point::new(10.0, 50.0), "A", CharStyle::default());
    let style = text.runs[0].style.clone();
    let after = TextRun { text: "HOME".into(), ..text.runs[0].clone() };
    text.runs.extend([TextRun::inline(InlineArt::new("S"), style), after]);
    let text = Node::new(doc.alloc_id(), NodeKind::Text(Box::new(text)));
    let id = text.id;
    doc.insert(Some(doc.layers[0].id), 0, text).unwrap();
    doc.resolve_inline_art();

    let alone = super::export::export_crop(&doc, &[id]).unwrap();
    let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 5}), visible: true };
    doc.node_mut(beside).unwrap().appearance.effects.push(effect);
    assert_eq!(super::export::export_crop(&doc, &[id]), Some(alone));
}

/// A PDF of the art's bounds draws a layer's own appearance without its template sublayers, as the
/// bounds measure it.
#[test]
fn a_pdf_of_the_arts_bounds_leaves_out_template_sublayers() {
    for look in LOOKS {
        let [template, empty] = [Sublayer::Template, Sublayer::EmptyTemplate].map(|s| dressed_layer(look, s).0);
        let page =
            |doc: &vectorcraft_doc::Document| super::pdf::art_page("document.export", doc, &json!({"useArtboards": false})).unwrap().unwrap().0;
        let (drawn, without) = (page(&template), page(&empty));
        assert_eq!(drawn.artboards[0].rect, without.artboards[0].rect, "{look}");
        assert_eq!(super::encode::encode(&drawn, "png", &json!({})).unwrap(), super::encode::encode(&without, "png", &json!({})).unwrap(), "{look}");
        let notes = drawn.layers[0].children().unwrap()[1].clone();
        assert!(notes.is_template() && notes.children().unwrap().is_empty(), "{look}: the page holds no template art");
    }
}

/// Export As offers a native template file of a document whose only art is in a template sublayer
/// that a layer effect reads, as the file keeps that art, and no format that draws nothing of it.
#[test]
fn only_a_native_template_exports_template_sublayers_alone() {
    let (mut doc, layer, blue) = dressed_layer("distort.transform", Sublayer::Template);
    doc.node_mut(layer).unwrap().children_mut().unwrap().remove(0);
    for (format, exports) in [("template", true), ("png", false), ("svg", false), ("pdf", false)] {
        assert_eq!(super::encode::export_art_bounds(&doc, format).is_some(), exports, "{format}");
    }
    let file = super::encode::encode(&doc, "template", &json!({})).unwrap();
    assert!(vectorcraft_format::load(&file).unwrap().node(blue).is_some());
}

/// The bleed check of a PDF measures a group and symbol art without their template sublayers, which
/// the page does not draw.
#[test]
fn the_bleed_check_leaves_out_template_sublayers() {
    let grouped = |sublayer| {
        let (mut doc, layer, _) = dressed_layer("fill", sublayer);
        let id = doc.alloc_id();
        let layer = doc.node_mut(layer).unwrap();
        layer.appearance = Default::default();
        let held = layer.children_mut().unwrap();
        let group = vectorcraft_doc::Node::group(id, std::mem::take(held));
        held.push(std::sync::Arc::new(group));
        doc
    };
    let placed = |sublayer| dressed_instance("fill", sublayer).0;
    let short = |mut doc: vectorcraft_doc::Document| {
        // The blue square reaches the right edge.
        doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 80.0, 80.0);
        super::pdf::short_of_bleed(&doc, [9.0; 4], None, false)
    };
    assert_eq!([Sublayer::Art, Sublayer::Template].map(|s| short(grouped(s))), [1, 0], "a group");
    assert_eq!([Sublayer::Art, Sublayer::Template].map(|s| short(placed(s))), [1, 0], "symbol art");
    // Symbol art that is all template art draws nothing. The right edge is at the side of the square
    // that measures an instance without art.
    let mut doc = placed(Sublayer::Template);
    std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap().remove(0);
    doc.artboards[0].rect = craft_geom::Rect::new(-100.0, -100.0, vectorcraft_doc::SYMBOL_HALF, 100.0);
    assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), 0, "symbol art that is all template art");
    // The same through another symbol, also when no fill reads the template sublayer.
    let instance = |symbol: &str| NodeKind::SymbolInstance { symbol: symbol.into(), xf: Default::default() };
    let outer = vectorcraft_doc::Node::new(doc.alloc_id(), instance("S"));
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Outer".into(), art: std::sync::Arc::new(outer), dynamic: false });
    let placed = doc.layers[0].children().unwrap()[0].id;
    doc.node_mut(placed).unwrap().kind = instance("Outer");
    for fill in ["with a fill", "without a fill"] {
        // The right edge is at the side of the template art, then at the side of that square.
        for edge in [80.0, vectorcraft_doc::SYMBOL_HALF] {
            doc.artboards[0].rect = craft_geom::Rect::new(-100.0, -100.0, edge, 100.0);
            let short = super::pdf::short_of_bleed(&doc, [9.0; 4], None, false);
            assert_eq!(short, 0, "a symbol of a symbol that is all template art, {fill}, edge at {edge}");
        }
        std::sync::Arc::make_mut(&mut doc.symbols[0].art).appearance = Default::default();
    }
    // An ordinary sublayer that is hidden draws nothing either. Shown, its square reaches the edge.
    let sublayer = std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap();
    if let NodeKind::Layer { template, .. } = &mut std::sync::Arc::make_mut(&mut sublayer[0]).kind {
        *template = false;
    }
    std::sync::Arc::make_mut(&mut sublayer[0]).visible = false;
    assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), 0, "a symbol of a symbol that is all hidden art");
    std::sync::Arc::make_mut(&mut std::sync::Arc::make_mut(&mut doc.symbols[0].art).children_mut().unwrap()[0]).visible = true;
    doc.artboards[0].rect = craft_geom::Rect::new(0.0, 0.0, 80.0, 80.0);
    assert_eq!(super::pdf::short_of_bleed(&doc, [9.0; 4], None, false), 1, "a symbol of a symbol with art");
}

/// The pages of a PDF of the artboards draw a layer's own appearance, on the page and in symbol art,
/// without its template sublayers.
#[test]
fn pdf_pages_leave_out_template_sublayers() {
    for look in LOOKS {
        for dressed in [dressed_layer, dressed_instance] {
            let page = |sublayer| {
                let pdf = super::encode::encode(&dressed(look, sublayer).0, "pdf", &json!({"preserveEditing": false})).unwrap();
                let read = load::load_with("page.pdf", &pdf, &LoadOptions { native: false, ..Default::default() }).unwrap();
                // The PNG file also holds the PDF's creation date, so only its pixels are compared.
                image::load_from_memory(&super::encode::encode(&read.doc, "png", &json!({})).unwrap()).unwrap().to_rgba8()
            };
            let empty = page(Sublayer::EmptyTemplate);
            assert_eq!(page(Sublayer::Template), empty, "{look}");
            assert_ne!(page(Sublayer::Art), empty, "{look}: an ordinary sublayer is drawn");
        }
    }
}

/// The thumbnail that a PDF page carries draws a layer's own appearance, on the page and in symbol
/// art, without its template sublayers.
#[test]
fn pdf_page_thumbnails_leave_out_template_sublayers() {
    for look in LOOKS {
        for dressed in [dressed_layer, dressed_instance] {
            let picture = |sublayer| {
                let doc = dressed(look, sublayer).0;
                let opts = super::pdf::options("document.export", &doc, &json!({})).unwrap();
                super::pdf::thumbnails(&doc, &opts).unwrap().remove(0).rgb
            };
            let empty = picture(Sublayer::EmptyTemplate);
            assert_eq!(picture(Sublayer::Template), empty, "{look}");
            assert_ne!(picture(Sublayer::Art), empty, "{look}: an ordinary sublayer is drawn");
        }
    }
}

/// The document an EPS carries for editing keeps the art of its template sublayers.
#[test]
fn an_eps_carries_its_template_sublayers_for_editing() {
    let (doc, _, blue) = dressed_layer("fill", Sublayer::Template);
    let bytes = super::encode::encode(&doc, "eps", &json!({})).unwrap();
    let carried = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
    let square = carried.node(blue).and_then(|n| n.geometric_bounds());
    assert_eq!(square, Some(craft_geom::Rect::new(60.0, 40.0, 80.0, 60.0)));
}

/// The editing copy of a `.ai` file and an EPS draws a layer's own appearance as the page does,
/// without its template sublayers, which it keeps. The layers of a `.ai` file match its page and are
/// used when they are compared with it.
#[test]
fn an_editing_copy_with_template_sublayers_matches_the_page() {
    use vectorcraft_doc::{Document, Node};

    // The boxes of the paths that print, to a tenth of a point, and those of the paths in the layer
    // `Notes`, which is a template layer.
    fn read(n: &Node, in_notes: bool, boxes: &mut [Vec<[i64; 4]>; 2]) {
        let notes = n.name.as_deref() == Some("Notes");
        assert!(!notes || n.is_template(), "Notes stays a template layer");
        let in_notes = in_notes || notes;
        if let (NodeKind::Path { .. }, Some(b)) = (&n.kind, n.geometric_bounds()) {
            boxes[usize::from(in_notes)].push([b.x0, b.y0, b.x1, b.y1].map(|v| (v * 10.0).round() as i64));
        }
        for c in n.children().into_iter().flatten() {
            read(c, in_notes, boxes);
        }
    }
    let open = |doc: &Document, format: &str| {
        let params = if format == "eps" { json!({"editableEps": true, "cmykPostScript": false}) } else { json!({}) };
        let bytes = super::encode::encode(doc, format, &params).unwrap();
        let (doc, notes) = if format == "eps" {
            let r = vectorcraft_eps::import_trusting(&bytes, true, true).unwrap();
            (r.document, r.warnings)
        } else {
            // With the page's box chosen, the layers are compared with the page.
            let opts = LoadOptions { native: false, explicit_crop_box: true, ..Default::default() };
            let r = load::load_with("a.ai", &bytes, &opts).unwrap();
            (r.doc, r.warnings)
        };
        let mut boxes = [vec![], vec![]];
        doc.layers.iter().for_each(|l| read(l, false, &mut boxes));
        let [printed, held] = boxes;
        (printed, held, notes)
    };
    for look in LOOKS {
        // The green square, which the page scales about its own center, and the template's blue one,
        // which the canvas scales about the center of both, (45, 35).
        let (green, blue) = if look == "fill" { ([100, 100, 300, 300], [600, 400, 800, 600]) } else { ([150, 150, 250, 250], [525, 375, 625, 475]) };
        for format in ["ai", "eps"] {
            let [template, empty] = [Sublayer::Template, Sublayer::EmptyTemplate].map(|s| open(&dressed_layer(look, s).0, format));
            // The layers are used. An EPS can come in on another page origin, so the blue square is
            // measured from the green one.
            let (x, y) = template.0.first().map_or((0, 0), |b| (b[0] - green[0], b[1] - green[1]));
            let held: Vec<_> = template.1.iter().map(|b| [b[0] - x, b[1] - y, b[2] - x, b[3] - y]).collect();
            assert_eq!(held, [blue], "{look}, {format}: the template's art, {:?}", template.2);
            assert_eq!(template.0, empty.0, "{look}, {format}: the art that prints");
            // A note says how much the layers differ from the page.
            assert_eq!(template.2, empty.2, "{look}, {format}: the template adds no difference");
        }
    }
}

#[test]
fn export_for_screens_vector_rows_drop_scale_suffixes_and_names_ignore_case() {
    let mut s = session(100.0, 80.0, 3);
    s.execute("artboard.setProps", &json!({"index": 0, "name": "Icon"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "icon"})).unwrap();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[2].name.clear();
    // The dialog's second row starts as PNG @2x; switched to PDF it keeps that suffix text.
    let formats =
        json!([{"format": "png", "scale": 1, "suffix": ""}, {"format": "pdf", "scale": 2, "suffix": "@2x"}, {"format": "svg", "suffix": "-web"}]);
    let r = s.execute("document.exportForScreens", &json!({"formats": formats})).unwrap();
    let names: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(
        names,
        [
            "Icon.png",
            "Icon.pdf",
            "Icon-web.svg",
            "icon-2.png",
            "icon-2.pdf",
            "icon-2-web.svg",
            "Artboard-3.png",
            "Artboard-3.pdf",
            "Artboard-3-web.svg"
        ]
    );
}

#[test]
fn oversized_raster_exports_are_refused() {
    let mut s = session(2000.0, 2000.0, 1);
    let e = s.execute("document.export", &json!({"format": "webp", "scale": 10})).unwrap_err().to_string();
    assert!(e.contains("too large"), "{e}");
    assert!(s.execute("document.export", &json!({"format": "png", "scale": 40})).is_err(), "80000 px a side");
}

#[test]
fn new_files_never_replace_a_file() {
    let d = tmp_dir("new-file");
    let path = d.join("Brand.ase").to_string_lossy().to_string();
    let _ = std::fs::remove_file(&path);
    write_new_file(&path, b"first").unwrap();
    let e = write_new_file(&path, b"second").unwrap_err().to_string();
    assert!(e.starts_with(&format!("{path}: ")), "{e}");
    assert_eq!(std::fs::read(&path).unwrap(), b"first");
    let _ = std::fs::remove_dir_all(d);
}

#[test]
fn native_save_defaults_ignore_remembered_pdf_and_compression() {
    let dir = tmp_dir("native-save-defaults");
    let mut s = session(200.0, 100.0, 1);
    s.prefs.use_compression = true;
    let original = dir.join("Original.vectorcraft");
    s.execute("document.save", &json!({"path": original, "pdfCompatible": false})).unwrap();
    let save_copy = |s: &mut Session, name: &str, mut params: Value| {
        let path = dir.join(name);
        params["path"] = json!(path);
        s.execute("file.saveCopy", &params).unwrap();
        assert!(std::fs::metadata(&path).unwrap().len() < 1024 * 1024);
        let bytes = std::fs::read(path).unwrap();
        (vectorcraft_format::pdf_content(&bytes).is_some(), bytes.starts_with(&[0x1f, 0x8b]))
    };
    assert_eq!(save_copy(&mut s, "Remembered.vectorcraft", json!({})), (false, true));
    assert_eq!(save_copy(&mut s, "Defaults.vectorcraft", json!({"useRememberedOptions": false})), (true, false));
    assert_eq!(
        save_copy(&mut s, "Explicit.vectorcraft", json!({"useRememberedOptions": false, "pdfCompatible": false, "compress": true})),
        (false, true)
    );
    let defaults = dir.join("DocumentSave.vectorcraft");
    s.execute("document.save", &json!({"path": defaults, "useRememberedOptions": false})).unwrap();
    assert!(std::fs::metadata(&defaults).unwrap().len() < 1024 * 1024);
    let bytes = std::fs::read(defaults).unwrap();
    assert!(vectorcraft_format::pdf_content(&bytes).is_some());
    assert!(!bytes.starts_with(&[0x1f, 0x8b]));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_native_save_streams_the_bytes_the_encoder_makes() {
    let d = tmp_dir("stream");
    let mut s = session(200.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    for (name, compress) in [("a.vectorcraft", false), ("b.vectorcraft", true), ("c.vctemplate", true)] {
        let path = d.join(name).to_string_lossy().to_string();
        // A PDF-compatible file's PDF is dated to the second it is written, so the byte comparison
        // uses files without one.
        let p = json!({"path": path, "compress": compress, "pdfCompatible": false});
        let r = s.execute("file.saveCopy", &p).unwrap();
        let written = std::fs::read(&path).unwrap();
        assert_eq!(r["bytes"], written.len(), "{r}");
        let plan = save_plan(&s, SaveMode::Copy, &p).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        assert!(job.streams());
        assert_eq!(written, job.encode().unwrap().files[0].1, "{name}");
        assert_eq!(vectorcraft_format::load(&written).unwrap().template, name.ends_with("vctemplate"));
    }
    // A save with the default options streams a file that carries its PDF.
    let path = d.join("d.vectorcraft").to_string_lossy().to_string();
    let p = json!({"path": path});
    let r = s.execute("file.saveCopy", &p).unwrap();
    let written = std::fs::read(&path).unwrap();
    assert_eq!(r["bytes"], written.len(), "{r}");
    assert!(vectorcraft_format::pdf_content(&written).is_some());
    let plan = save_plan(&s, SaveMode::Copy, &p).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    assert!(job.streams());
    assert!(vectorcraft_format::pdf_content(&job.encode().unwrap().files[0].1).is_some());
    // A writer that fails: the save fails with its error.
    let plan = save_plan(&s, SaveMode::Copy, &json!({"path": "/x/y.vectorcraft"})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let e = job
        .write_streamed(&mut |_, fill| {
            fill(&mut std::io::sink()).unwrap();
            Err(EngineError::Other("disk full".into()))
        })
        .unwrap_err();
    assert_eq!(e.to_string(), "disk full");
    let _ = std::fs::remove_dir_all(&d);
}

/// An option given beside the path (an SVG option flat or in `svg`) and in `options` with different
/// values is refused before anything is written; a native option beside the path of a format that doesn't read it is named
/// in the warnings.
#[test]
fn a_save_refuses_disagreeing_options_and_names_unread_native_ones() {
    let d = tmp_dir("save-options");
    let mut s = session(200.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let path = d.join("both.vectorcraft").to_string_lossy().to_string();
    for cmd in ["document.save", "file.saveAs", "file.saveCopy", "file.saveAsTemplate"] {
        let e = s.execute(cmd, &json!({"path": path, "compress": true, "options": {"compress": false}})).unwrap_err().to_string();
        assert!(e.contains("`compress: true` and `options.compress: false` disagree") && e.contains(&format!("`{cmd}`")), "{cmd}: {e}");
    }
    assert!(!std::path::Path::new(&path).exists(), "nothing is written");
    assert!(!d.join("both.vctemplate").exists(), "nor a template");
    // An SVG option given in `svg: {…}` or in `options.svg` counts as given there.
    let svg = d.join("a.svg").to_string_lossy().to_string();
    for p in [
        json!({"svg": {"hiddenLayers": false}, "options": {"hiddenLayers": true}}),
        json!({"hiddenLayers": false, "options": {"svg": {"hiddenLayers": true}}}),
        json!({"hiddenLayers": true, "svg": {"hiddenLayers": false}, "options": {"hiddenLayers": true}}),
    ] {
        let mut p = p;
        p["path"] = json!(svg);
        let e = s.execute("file.saveCopy", &p).unwrap_err().to_string();
        assert!(e.contains("`hiddenLayers: false` and `options.hiddenLayers: true` disagree") && e.contains("`file.saveCopy`"), "{p}: {e}");
    }
    assert!(!std::path::Path::new(&svg).exists(), "nothing is written");
    // Agreeing values, or one of them null, save as asked; `3` and `3.0` agree.
    for p in [
        json!({"compress": true, "options": {"compress": true}}),
        json!({"compress": null, "options": {"compress": true}}),
        json!({"compress": true, "version": 3, "options": {"compress": true, "version": 3.0}}),
    ] {
        let mut p = p;
        p["path"] = json!(path);
        let r = s.execute("file.saveCopy", &p).unwrap();
        assert_eq!(r["warnings"], json!([]), "{p}: {r}");
        assert_eq!(std::fs::read(&path).unwrap()[..2], [0x1f, 0x8b], "{p}");
    }
    // An SVG file reads none of the native options; a .ai file reads `compress` only.
    let r = s.execute("file.saveCopy", &json!({"path": svg, "compress": true, "version": 3, "preview": null})).unwrap();
    let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(w.contains(&"`compress` was not used: SVG files don't read it"), "{w:?}");
    assert!(w.contains(&"`version` was not used: SVG files don't read it") && !w.iter().any(|w| w.starts_with("`preview`")), "{w:?}");
    assert!(std::fs::read(&svg).unwrap().starts_with(b"<"), "plain SVG");
    let r = s.execute("file.saveCopy", &json!({"path": d.join("a.ai").to_string_lossy(), "compress": false, "version": 3})).unwrap();
    let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(w.iter().any(|w| w.starts_with("`version` was not used")) && !w.iter().any(|w| w.starts_with("`compress`")), "{w:?}");
    // `precision` is read by native files and templates only.
    for name in ["p.svg", "p.pdf", "p.ai", "p.eps"] {
        let r = s.execute("file.saveCopy", &json!({"path": d.join(name).to_string_lossy(), "precision": 2})).unwrap();
        let w: Vec<&str> = r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
        assert!(w.iter().any(|w| w.starts_with("`precision` was not used:")), "{name}: {w:?}");
    }
    for name in ["p.vectorcraft", "p.vctemplate"] {
        let r = s.execute("file.saveCopy", &json!({"path": d.join(name).to_string_lossy(), "precision": 2})).unwrap();
        assert_eq!(r["warnings"], json!([]), "{name}: {r}");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A native save whose file write fails partway (a full disk) leaves the file as it was, and no
/// temporary file behind.
#[test]
fn a_save_that_fails_while_streaming_leaves_the_file_as_it_was() {
    /// Takes `left` bytes, then fails as a full disk does.
    struct FailAfter<'a> {
        inner: &'a mut dyn std::io::Write,
        left: usize,
    }
    impl std::io::Write for FailAfter<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            if self.left == 0 {
                return Err(std::io::Error::other("disk full"));
            }
            let n = b.len().min(self.left);
            self.left -= n;
            self.inner.write(&b[..n])
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    let d = tmp_dir("stream-fail");
    let mut s = session(2000.0, 2000.0, 1);
    // Enough objects that the file is written in several pieces, the failure in the middle.
    for i in 0..1500 {
        s.execute("shape.rectangle", &json!({"x": i % 100 * 20, "y": i / 100 * 20, "width": 10, "height": 10})).unwrap();
    }
    for compress in [false, true] {
        let path = d.join("a.vectorcraft").to_string_lossy().to_string();
        s.execute("file.saveCopy", &json!({"path": path, "compress": compress})).unwrap();
        let before = std::fs::read(&path).unwrap();
        s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        let plan = save_plan(&s, SaveMode::Copy, &json!({"path": path, "compress": compress})).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        let e = job.write_streamed(&mut |p, fill| super::write_file_with(p, &mut |w| fill(&mut FailAfter { inner: w, left: 10_000 }))).unwrap_err();
        assert!(e.to_string().contains("disk full") || e.to_string().contains("couldn't be encoded"), "{e}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "compress: {compress}");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no temporary file is left");
    }
    let _ = std::fs::remove_dir_all(&d);
}

/// A save canceled (Background Save's Cancel) before it starts, while a native file streams into
/// its temporary file, or after the last byte went into it, fails with `Cancelled` and leaves the
/// file as it was, with no temporary file behind. A file encoded first is never written.
#[test]
fn a_canceled_save_leaves_the_file_as_it_was() {
    /// Passes every write on, and cancels the save after the first one.
    struct CancelAfterFirst<'a> {
        inner: &'a mut dyn std::io::Write,
        token: crate::cancel::CancelToken,
    }
    impl std::io::Write for CancelAfterFirst<'_> {
        fn write(&mut self, b: &[u8]) -> std::io::Result<usize> {
            let n = self.inner.write(b)?;
            self.token.cancel();
            Ok(n)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.inner.flush()
        }
    }
    let d = tmp_dir("stream-cancel");
    // A small document's file goes in one piece; a large one's in several.
    for count in [1, 1500] {
        let mut s = session(2000.0, 2000.0, 1);
        for i in 0..count {
            s.execute("shape.rectangle", &json!({"x": i % 100 * 20, "y": i / 100 * 20, "width": 10, "height": 10})).unwrap();
        }
        let path = d.join("a.vectorcraft").to_string_lossy().to_string();
        s.execute("file.saveCopy", &json!({"path": path})).unwrap();
        let before = std::fs::read(&path).unwrap();
        s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
        let plan = save_plan(&s, SaveMode::Copy, &json!({"path": path})).unwrap();
        let job = save_job(&mut s, plan).unwrap();
        assert!(job.streams());
        let token = crate::cancel::CancelToken::new();
        let r = crate::cancel::scope(&token, None, || {
            job.write_streamed(&mut |p, fill| super::write_file_with(p, &mut |w| fill(&mut CancelAfterFirst { inner: w, token: token.clone() })))
        });
        assert!(matches!(r, Err(EngineError::Cancelled)), "{count}: {r:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "{count} objects");
        assert_eq!(std::fs::read_dir(&d).unwrap().count(), 1, "no temporary file is left");
        // Canceled before it starts: the file isn't opened.
        let mut opened = false;
        let r = crate::cancel::scope(&token, None, || {
            job.write_streamed(&mut |_, _| {
                opened = true;
                Ok(())
            })
        });
        assert!(matches!(r, Err(EngineError::Cancelled)) && !opened, "{r:?}");
    }
    // A file encoded first (SVG): nothing reaches the writer.
    let mut s = session(200.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let plan = save_plan(&s, SaveMode::Copy, &json!({"path": d.join("a.svg").to_string_lossy()})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let token = crate::cancel::CancelToken::new();
    token.cancel();
    let mut writes = 0;
    let r = crate::cancel::scope(&token, None, || {
        job.write_streamed(&mut |_, _| {
            writes += 1;
            Ok(())
        })
    });
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    let r = crate::cancel::scope(&token, None, || {
        job.write(|_, _| {
            writes += 1;
            Ok(())
        })
    });
    assert!(matches!(r, Err(EngineError::Cancelled)) && writes == 0, "{r:?}");
    assert!(!d.join("a.svg").exists());
    let _ = std::fs::remove_dir_all(&d);
}

/// `take_saved_files` lists a document's own file once saved, also when a copy is saved to another
/// file after it or over the document's own file through `..`, and not a copy saved elsewhere.
#[test]
fn take_saved_files_lists_the_saves_of_a_documents_own_file() {
    use sha2::{Digest as _, Sha256};
    let d = tmp_dir("saved-files");
    std::fs::create_dir_all(d.join("sub")).unwrap();
    let at = |p: std::path::PathBuf| p.to_string_lossy().to_string();
    let (own, copy, alias) = (at(d.join("a.vectorcraft")), at(d.join("copy.vectorcraft")), at(d.join("sub").join("..").join("a.vectorcraft")));
    let mut s = session(100.0, 100.0, 1);
    s.execute("document.save", &json!({"path": own})).unwrap();
    let first = s.take_saved_files();
    let digest: [u8; 32] = Sha256::digest(std::fs::read(&own).unwrap()).into();
    let mut paths = |commands: Value| {
        s.execute("command.batch", &json!({"commands": commands})).unwrap();
        s.take_saved_files().into_iter().map(|f| f.path).collect::<Vec<_>>()
    };
    let save = json!({"command": "document.save", "params": {}});
    let save_copy = |path: &str| json!({"command": "file.saveCopy", "params": {"path": path}});
    let then_copied = paths(json!([save, save_copy(&copy)]));
    let copied = paths(json!([save_copy(&copy)]));
    let over_own = paths(json!([save_copy(&alias)]));
    let roots = crate::file_access::AutomationRoots::new(&[&d], &[&d]).unwrap();
    crate::file_access::confine(roots.as_ref(), || s.execute("document.save", &json!({}))).unwrap();
    let confined = s.take_saved_files();
    let _ = std::fs::remove_dir_all(&d);
    assert!(!first[0].scope.is_confined() && confined[0].scope.is_confined(), "each lists the roots it was saved under");
    assert_eq!(first.iter().map(|f| (f.path.as_str(), f.digest)).collect::<Vec<_>>(), [(own.as_str(), digest)]);
    assert_eq!(then_copied, [own.as_str()], "a copy saved to another file leaves the document's own save listed");
    assert!(copied.is_empty(), "a copy saved to another file is not the document's own: {copied:?}");
    assert_eq!(over_own, [own.as_str()], "a copy over the document's own file is listed under the document's path");
}

/// A save that writes several files (EPS with Use Artboards) and is canceled once its first file is
/// in place writes the others too and succeeds: the set is never left half written.
#[test]
fn a_save_canceled_after_its_first_file_writes_them_all() {
    let d = tmp_dir("cancel-files");
    let mut s = session(100.0, 100.0, 2);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let path = d.join("logo.eps").to_string_lossy().to_string();
    let plan = save_plan(&s, SaveMode::Copy, &json!({"path": path, "options": {"useArtboards": true}})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let token = crate::cancel::CancelToken::new();
    let mut written = vec![];
    let r = crate::cancel::scope(&token, None, || {
        job.write(|p, b| {
            super::write_save_file(p, b)?;
            written.push(p.to_string());
            token.cancel();
            Ok(())
        })
    });
    assert!(r.is_ok(), "{r:?}");
    assert_eq!(written.len(), 3, "{written:?}");
    assert!(written.iter().all(|p| std::path::Path::new(p).is_file()), "{written:?}");
    let _ = std::fs::remove_dir_all(&d);
}

/// A save that writes several files, through a writer that does not check the file access in
/// force, writes none of them when that access refuses one: the save refuses it itself.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_save_of_several_files_refused_by_the_file_access_writes_none_through_any_writer() {
    let d = tmp_dir("refused-files");
    let mut s = session(100.0, 100.0, 2);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let path = d.join("logo.eps").to_string_lossy().to_string();
    let plan = save_plan(&s, SaveMode::Copy, &json!({"path": path, "options": {"useArtboards": true}})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let mut written = vec![];
    let r = crate::file_access::confine(Some(&crate::file_access::AutomationRoots::none()), || {
        job.write(|p, b| {
            std::fs::write(p, b).map_err(|e| EngineError::Other(e.to_string()))?;
            written.push(p.to_string());
            Ok(())
        })
    });
    assert!(r.as_ref().is_err_and(|e| e.to_string().contains("write authority is absent")), "{r:?}");
    assert!(written.is_empty(), "{written:?}");
    assert_eq!(std::fs::read_dir(&d).unwrap().count(), 0, "nothing written");
    let _ = std::fs::remove_dir_all(&d);
}

/// A save that fails leaves File Info's dates and the saved state alone; one that works stamps them.
#[test]
fn a_failed_save_does_not_stamp_the_documents_dates() {
    let mut s = session(200.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let before = s.doc().unwrap().doc.metadata.clone();
    let dirty = s.doc().unwrap().is_dirty();
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/y.vectorcraft", "modified": 12345})).unwrap();
    let e = save_with(&mut s, plan, |_, _| Err(EngineError::Other("disk full".into()))).unwrap_err();
    assert_eq!(e.to_string(), "disk full");
    let st = s.doc().unwrap();
    assert_eq!(st.doc.metadata, before);
    assert_eq!(st.is_dirty(), dirty);
    // Options the encoder refuses: the same.
    assert!(s.execute("file.saveAs", &json!({"path": "/x/y.vectorcraft", "version": 99, "modified": 12345})).is_err());
    let st = s.doc().unwrap();
    assert_eq!(st.doc.metadata, before);
    assert_eq!(st.is_dirty(), dirty);
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/y.vectorcraft", "modified": 12345})).unwrap();
    save_with(&mut s, plan, |_, _| Ok(())).unwrap();
    let st = s.doc().unwrap();
    assert_eq!(st.doc.metadata.modified, Some(12345));
    assert!(!st.is_dirty());
    // Edited while the file is written (Background Save): the dates go on once it is, and the
    // edit keeps the document modified.
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": "/x/z.vectorcraft", "modified": 777})).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let uid = s.doc().unwrap().uid;
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(12345));
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap();
    job.write(|_, _| Ok(())).unwrap();
    job.complete(&mut s, uid);
    let st = s.doc().unwrap();
    assert_eq!(st.doc.metadata.modified, Some(777));
    assert_eq!(st.path.as_deref(), Some("/x/z.vectorcraft"));
    assert!(st.is_dirty());
    // Undoing the edit is back at what the file holds.
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!s.doc().unwrap().is_dirty());
}

/// A failed dialog preview opened during a background write shares the saved snapshot after the write finishes.
#[test]
fn a_background_save_keeps_a_document_with_an_unchanged_preview_clean() {
    let dir = vectorcraft_testkit::TempDir::new("background-save-unchanged-preview");
    let path = dir.join("drawing.vectorcraft");
    let mut s = session(200.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    let params = json!({"path": path.to_string_lossy(), "modified": 2_000_000_100, "pdfCompatible": false});
    let plan = save_plan(&s, SaveMode::SaveAs, &params).unwrap();
    let job = save_job(&mut s, plan).unwrap();
    let uid = s.doc().unwrap().uid;
    let (started, writing) = std::sync::mpsc::channel();
    let (resume, wait_for_resume) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        job.write_streamed(&mut |p, fill| {
            started.send(()).unwrap();
            wait_for_resume.recv().unwrap();
            super::write_file_with(p, fill)
        })
        .unwrap();
        job
    });

    writing.recv().unwrap();
    s.begin_interaction("Fill Color").unwrap();
    s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = true;
    assert!(s.preview("paint.setFill", &json!({"color": true})).is_err());
    resume.send(()).unwrap();
    worker.join().unwrap().complete(&mut s, uid);

    let written = vectorcraft_format::load(&std::fs::read(&path).unwrap()).unwrap();
    let st = s.doc().unwrap();
    assert!(!st.is_dirty());
    assert_eq!(written.metadata.modified, Some(2_000_000_100));
    assert_eq!(st.doc.metadata, written.metadata);
    assert!(std::sync::Arc::ptr_eq(&st.doc, &st.interaction.as_ref().unwrap().doc));
}

/// #4284: a photo whose EXIF orientation says the camera was turned places upright: its pixels
/// turned as the orientation says, its width and height swapped. One without keeps its own bytes.
#[test]
fn a_photo_places_the_way_its_exif_orientation_says() {
    // 16 × 8, red on the left half.
    let mut rgb = image::RgbImage::from_pixel(16, 8, image::Rgb([255, 255, 255]));
    for y in 0..8 {
        for x in 0..8 {
            rgb.put_pixel(x, y, image::Rgb([220, 0, 0]));
        }
    }
    let mut jpg = Vec::new();
    image::DynamicImage::ImageRgb8(rgb).write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
    // An EXIF segment with Orientation 6: turn a quarter clockwise to show.
    let exif: Vec<u8> =
        [b"Exif\0\0".as_slice(), b"II", &[0x2a, 0, 8, 0, 0, 0], &[1, 0], &[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0, 0, 0, 0]].concat();
    let mut turned = jpg[..2].to_vec();
    turned.extend([0xff, 0xe1]);
    turned.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    turned.extend(&exif);
    turned.extend(&jpg[2..]);
    let plain = raster_image(&jpg).unwrap();
    assert_eq!((plain.width, plain.height, plain.blob.bytes.as_slice()), (16, 8, jpg.as_slice()), "a photo as taken keeps its bytes");
    let img = raster_image(&turned).unwrap();
    assert_eq!((img.width, img.height), (8, 16), "turned a quarter");
    let px = image::load_from_memory(&img.blob.bytes).unwrap().to_rgb8();
    let red = |p: &image::Rgb<u8>| p[0] > 150 && p[1] < 80;
    assert!(red(px.get_pixel(4, 3)) && !red(px.get_pixel(4, 12)), "the left half is on top");
}

/// Where the first stored pixel shows once EXIF (or TIFF) `orientation` turns the image, as
/// (right, bottom): orientations 1 and 5 keep it at the top left, 2 and 6 put it at the top right,
/// 3 and 7 at the bottom right, 4 and 8 at the bottom left. Values outside 1 to 8 leave it.
fn first_pixel_at(orientation: u16) -> (bool, bool) {
    match orientation {
        2 | 6 => (true, false),
        3 | 7 => (true, true),
        4 | 8 => (false, true),
        _ => (false, false),
    }
}

/// A little-endian EXIF block (a TIFF header and directory, as a PNG `eXIf` chunk or a WebP
/// `EXIF` chunk holds it) with an Orientation of `orientation` and an XResolution and YResolution
/// of `x` and `y` pixels per inch.
pub(super) fn exif_block(orientation: u16, (x, y): (u32, u32)) -> Vec<u8> {
    let entry = |tag: u16, kind: u16, value: u32| [&tag.to_le_bytes()[..], &kind.to_le_bytes(), &1u32.to_le_bytes(), &value.to_le_bytes()].concat();
    // Orientation, XResolution, YResolution, ResolutionUnit inches; the two rationals follow.
    [
        b"II".as_slice(),
        &[0x2a, 0, 8, 0, 0, 0],
        &4u16.to_le_bytes(),
        &entry(0x0112, 3, u32::from(orientation)),
        &entry(0x011a, 5, 62),
        &entry(0x011b, 5, 70),
        &entry(0x0128, 3, 2),
        &[0, 0, 0, 0],
        &[x.to_le_bytes(), 1u32.to_le_bytes(), y.to_le_bytes(), 1u32.to_le_bytes()].concat(),
    ]
    .concat()
}

/// A photo turned a quarter by its EXIF orientation keeps its physical size: the resolution's
/// axes swap with the pixels', in what Place reports and in the stored image. Every orientation
/// puts the first stored pixel in its corner once, and the stored image, read again, is not turned
/// a second time. Values outside 1 to 8 leave the photo as stored.
#[test]
fn a_quarter_turn_swaps_the_resolution_axes() {
    // 48 × 32: the top-left 16 × 16 (one whole JPEG MCU) red, the rest white.
    let rgb = image::RgbImage::from_fn(48, 32, |x, y| if x < 16 && y < 16 { image::Rgb([220, 0, 0]) } else { image::Rgb([255, 255, 255]) });
    let mut jpg = Vec::new();
    image::DynamicImage::ImageRgb8(rgb).write_to(&mut Cursor::new(&mut jpg), image::ImageFormat::Jpeg).unwrap();
    for orientation in [0u16, 1, 2, 3, 4, 5, 6, 7, 8, 9] {
        let exif = [b"Exif\0\0".as_slice(), &exif_block(orientation, (300, 150))].concat();
        // Without a JFIF density the resolution comes from the EXIF block.
        let mut turned = jpg[..2].to_vec();
        turned.extend([0xff, 0xe1]);
        turned.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
        turned.extend(&exif);
        turned.extend(&jpg[2..]);
        let what = format!("orientation {orientation}");
        assert_eq!(super::ppi::resolution(&turned), Some((300.0, 150.0)), "{what}: as stored");
        let quarter = (5..=8).contains(&orientation);
        let (size, ppi) = if quarter { ((32, 48), (150.0, 300.0)) } else { ((48, 32), (300.0, 150.0)) };
        let img = raster_image(&turned).unwrap();
        assert_eq!(((img.width, img.height), img.ppi), (size, Some(ppi)), "{what}");
        assert_eq!(super::ppi::resolution(&img.blob.bytes), Some(ppi), "{what}: the stored image");
        let px = image::load_from_memory(&img.blob.bytes).unwrap().to_rgb8();
        let red = |x: u32, y: u32| px.get_pixel(x, y)[1] < 80;
        let (w, h) = size;
        let corners = [(false, false), (true, false), (true, true), (false, true)];
        let reds: Vec<_> =
            corners.into_iter().filter(|&(right, bottom)| red(if right { w - 4 } else { 4 }, if bottom { h - 4 } else { 4 })).collect();
        assert_eq!(reds, [first_pixel_at(orientation)], "{what}: the first stored pixel's corner");
        let again = raster_image(&img.blob.bytes).unwrap();
        assert_eq!(((again.width, again.height), again.ppi), (size, Some(ppi)), "{what}: read again, it isn't turned again");
    }
}

/// `tiff` (little-endian) with an Orientation tag (274) of `value`, a SHORT or, when `long`, a
/// LONG, and, when `y_ppi` is given, a YResolution (283, which `tiff` must have) of that many
/// pixels per inch: its first directory copied to the end of the file with the tag added in order,
/// and the header pointing there, so that every other offset in the file still holds.
fn tiff_oriented(tiff: &[u8], value: u16, long: bool, y_ppi: Option<u32>) -> Vec<u8> {
    let at = usize::try_from(u32::from_le_bytes(tiff[4..8].try_into().unwrap())).unwrap();
    let n = usize::from(u16::from_le_bytes([tiff[at], tiff[at + 1]]));
    let mut entries: Vec<Vec<u8>> = tiff[at + 2..at + 2 + 12 * n].chunks(12).map(<[u8]>::to_vec).collect();
    let i = entries.iter().position(|e| u16::from_le_bytes([e[0], e[1]]) > 274).unwrap_or(n);
    let (kind, v) = if long { (4u16, u32::from(value).to_le_bytes()) } else { (3, [value.to_le_bytes(), [0, 0]].concat().try_into().unwrap()) };
    entries.insert(i, [&274u16.to_le_bytes()[..], &kind.to_le_bytes(), &1u32.to_le_bytes(), &v].concat());
    let mut out = tiff.to_vec();
    if out.len() % 2 == 1 {
        out.push(0);
    }
    if let Some(y) = y_ppi {
        let rational = u32::try_from(out.len()).unwrap();
        out.extend([y.to_le_bytes(), 1u32.to_le_bytes()].concat());
        let e = entries.iter_mut().find(|e| u16::from_le_bytes([e[0], e[1]]) == 283).unwrap();
        e[8..12].copy_from_slice(&rational.to_le_bytes());
    }
    let ifd = u32::try_from(out.len()).unwrap();
    out[4..8].copy_from_slice(&ifd.to_le_bytes());
    out.extend(u16::try_from(n + 1).unwrap().to_le_bytes());
    out.extend(entries.concat());
    out.extend([0; 4]);
    out
}

/// TIFFs the image decoder can't read, grayscale with an alpha channel and 1-bit ones compressed
/// with CCITT Group 3, turn and flip as their Orientation tag says, as the others do (#4284),
/// whether the tag is a SHORT or a LONG. A quarter turn swaps the resolution's axes.
#[test]
fn tiffs_read_without_the_image_decoder_follow_their_orientation() {
    // 3 × 2 at 150 × 300 ppi, the first pixel black and the rest white, opaque.
    let gray = hand_tiff(1, 8, &[2], false, &[vec![0, 255, 255, 255, 255, 255], vec![255; 6]]);
    let rows: Vec<Vec<bool>> = (0..2).map(|y| (0..3).map(|x| x == 0 && y == 0).collect()).collect();
    let g = vectorcraft_testkit::tiff::Group3 {
        rows: &rows,
        compression: 2,
        t4_options: 0,
        photometric: 0,
        fill_order: 1,
        rows_per_strip: 2,
        tile: None,
        rtc: false,
    };
    let fax = vectorcraft_testkit::tiff::group3(&g);
    // The Group 3 file declares no resolution.
    for (kind, file, y_ppi) in [("Group 3", fax, None), ("gray with alpha", gray, Some(300))] {
        assert!(image::load_from_memory(&file).is_err(), "{kind}: the image decoder reads it now");
        for (orientation, long) in (1..=8).flat_map(|o| [(o, false), (o, true)]) {
            let what = format!("{kind}, orientation {orientation}, LONG {long}");
            let img = raster_image(&tiff_oriented(&file, orientation, long, y_ppi)).unwrap_or_else(|e| panic!("{what}: {e}"));
            let quarter = orientation >= 5;
            let size = if quarter { (2, 3) } else { (3, 2) };
            let ppi = y_ppi.map(|y| if quarter { (f64::from(y), 150.0) } else { (150.0, f64::from(y)) });
            assert_eq!(((img.width, img.height), img.ppi), (size, ppi), "{what}");
            assert_eq!(super::ppi::resolution(&img.blob.bytes), ppi, "{what}: the stored image");
            let px = image::load_from_memory(&img.blob.bytes).unwrap().to_luma8();
            let (right, bottom) = first_pixel_at(orientation);
            let (x, y) = (if right { size.0 - 1 } else { 0 }, if bottom { size.1 - 1 } else { 0 });
            let black: Vec<_> = px.enumerate_pixels().filter(|p| p.2[0] < 128).map(|p| (p.0, p.1)).collect();
            assert_eq!(black, [(x, y)], "{what}: the first stored pixel's corner");
        }
    }
}

/// A CMYK TIFF that its Orientation tag turns or flips keeps its inks, turned, whether it stores
/// them together or one plane per ink, at 8 or 16 bits; a quarter turn swaps the resolution's axes.
/// Read again, the stored image is not turned a second time.
#[test]
fn cmyk_tiffs_turned_by_their_orientation_keep_their_inks() {
    // 3 × 2 at 150 × 300 ppi: the first pixel full cyan, the others 30% black.
    let first: [u8; 4] = [255, 0, 0, 0];
    let other: [u8; 4] = [0, 0, 0, 77];
    let channel = |i: usize| -> Vec<u16> { (0..6).map(|p| u16::from(if p == 0 { first[i] } else { other[i] })).collect() };
    for (bits, planar) in [(8, false), (8, true), (16, false), (16, true)] {
        let channels: Vec<Vec<u16>> = (0..4).map(|i| channel(i).iter().map(|v| if bits == 16 { v * 257 } else { *v }).collect()).collect();
        let file = hand_tiff(5, bits, &[], planar, &channels);
        for orientation in 1..=8 {
            let what = format!("{bits} bits, planar {planar}, orientation {orientation}");
            let img = raster_image(&tiff_oriented(&file, orientation, false, Some(300))).unwrap_or_else(|e| panic!("{what}: {e}"));
            let quarter = orientation >= 5;
            let size = if quarter { (2, 3) } else { (3, 2) };
            let ppi = if quarter { (300.0, 150.0) } else { (150.0, 300.0) };
            assert_eq!(((img.width, img.height), img.ppi, img.blob.mime.as_str()), (size, Some(ppi), "image/tiff"), "{what}");
            assert_eq!(super::ppi::resolution(&img.blob.bytes), Some(ppi), "{what}: the stored image");
            let inks = img.blob.cmyk().unwrap_or_else(|| panic!("{what}: the inks are lost"));
            assert_eq!((inks.width, inks.height), size, "{what}: the inks' size");
            let (right, bottom) = first_pixel_at(orientation);
            let at = (if right { size.0 - 1 } else { 0 }, if bottom { size.1 - 1 } else { 0 });
            for (i, px) in inks.data.chunks(4).enumerate() {
                let (x, y) = (u32::try_from(i).unwrap() % size.0, u32::try_from(i).unwrap() / size.0);
                assert_eq!(px, if (x, y) == at { first } else { other }, "{what}: the inks of pixel ({x}, {y})");
            }
            let again = raster_image(&img.blob.bytes).unwrap();
            assert_eq!(((again.width, again.height), again.blob.cmyk()), (size, Some(inks)), "{what}: read again, it isn't turned again");
        }
    }
}

/// A CMYK JPEG that its EXIF orientation turns or flips keeps its inks, turned, stored as a CMYK
/// TIFF; a quarter turn swaps the resolution's axes. Orientation 1 keeps the JPEG as it is, and
/// the stored image, read again, is not turned a second time.
#[test]
fn cmyk_jpegs_turned_by_their_orientation_keep_their_inks() {
    use vectorcraft_render::encode::jpeg::{self, ColorModel, JpegOptions};
    // 48 × 32: the top-left 16 × 16 (one whole JPEG MCU) full cyan, the rest 30% black.
    let inks: Vec<u8> =
        (0..32u32).flat_map(|y| (0..48u32).flat_map(move |x| if x < 16 && y < 16 { [255, 0, 0, 0] } else { [0, 0, 0, 77] })).collect();
    let o = JpegOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..Default::default() };
    let jpg = jpeg::encode(&inks, 48, 32, 100, None, &o).unwrap();
    for orientation in 1..=8u16 {
        let exif = [b"Exif\0\0".as_slice(), &exif_block(orientation, (300, 150))].concat();
        let mut file = jpg[..2].to_vec();
        file.extend([0xff, 0xe1]);
        file.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
        file.extend(&exif);
        file.extend(&jpg[2..]);
        let what = format!("orientation {orientation}");
        let quarter = orientation >= 5;
        let (size, ppi) = if quarter { ((32, 48), (150.0, 300.0)) } else { ((48, 32), (300.0, 150.0)) };
        let mime = if orientation == 1 { "image/jpeg" } else { "image/tiff" };
        let img = raster_image(&file).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(((img.width, img.height), img.ppi, img.blob.mime.as_str()), (size, Some(ppi), mime), "{what}");
        assert_eq!(super::ppi::resolution(&img.blob.bytes), Some(ppi), "{what}: the stored image");
        let inks = img.blob.cmyk().unwrap_or_else(|| panic!("{what}: the inks are lost"));
        assert_eq!((inks.width, inks.height), size, "{what}: the inks' size");
        let (w, h) = size;
        let at = |x: u32, y: u32| inks.data[usize::try_from((y * w + x) * 4).unwrap()..][..4].to_vec();
        let cyan = |p: &[u8]| p[0] > 200 && p[3] < 40;
        let corners = [(false, false), (true, false), (true, true), (false, true)];
        let cyans: Vec<_> =
            corners.into_iter().filter(|&(right, bottom)| cyan(&at(if right { w - 4 } else { 4 }, if bottom { h - 4 } else { 4 }))).collect();
        assert_eq!(cyans, [first_pixel_at(orientation)], "{what}: the first stored pixel's corner");
        let black = at(w / 2, h / 2);
        assert!(black[0] < 40 && (60..=95).contains(&black[3]), "{what}: the other inks, {black:?}");
        let again = raster_image(&img.blob.bytes).unwrap();
        assert_eq!(((again.width, again.height), again.blob.cmyk()), (size, Some(inks)), "{what}: read again, it isn't turned again");
    }
}

/// A PNG (its `eXIf` chunk and `pHYs` resolution), a WebP (its `EXIF` chunk) and an RGB TIFF read
/// by the image decoder, turned a quarter by their orientation, swap their resolution's axes; a
/// half turn keeps them.
#[test]
fn png_webp_and_rgb_tiff_turned_a_quarter_swap_their_resolution() {
    use image::ImageEncoder as _;
    let rgb = image::RgbImage::from_fn(3, 2, |x, y| image::Rgb(if x == 0 && y == 0 { [0, 0, 0] } else { [255, 255, 255] }));
    for orientation in [3u16, 6, 8] {
        let mut png = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut png);
        enc.set_exif_metadata(exif_block(orientation, (150, 300))).unwrap();
        enc.write_image(rgb.as_raw(), 3, 2, image::ExtendedColorType::Rgb8).unwrap();
        let png = super::ppi::with_png_resolution(&png, (150.0, 300.0));
        let mut webp = Vec::new();
        let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut webp);
        enc.set_exif_metadata(exif_block(orientation, (150, 300))).unwrap();
        enc.write_image(rgb.as_raw(), 3, 2, image::ExtendedColorType::Rgb8).unwrap();
        let channel = |c: usize| -> Vec<u16> { rgb.pixels().map(|p| u16::from(p[c])).collect() };
        let tiff = tiff_oriented(&hand_tiff(2, 8, &[], false, &[channel(0), channel(1), channel(2)]), orientation, false, Some(300));
        for (kind, file) in [("PNG", png), ("WebP", webp), ("TIFF", tiff)] {
            let what = format!("{kind}, orientation {orientation}");
            assert_eq!(super::ppi::resolution(&file), Some((150.0, 300.0)), "{what}: as stored");
            let quarter = orientation >= 5;
            let (size, ppi) = if quarter { ((2, 3), (300.0, 150.0)) } else { ((3, 2), (150.0, 300.0)) };
            let img = raster_image(&file).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!(((img.width, img.height), img.ppi), (size, Some(ppi)), "{what}");
            assert_eq!(super::ppi::resolution(&img.blob.bytes), Some(ppi), "{what}: the stored image");
            let px = image::load_from_memory(&img.blob.bytes).unwrap().to_luma8();
            let (right, bottom) = first_pixel_at(orientation);
            let at = (if right { size.0 - 1 } else { 0 }, if bottom { size.1 - 1 } else { 0 });
            let black: Vec<_> = px.enumerate_pixels().filter(|p| p.2[0] < 128).map(|p| (p.0, p.1)).collect();
            assert_eq!(black, [at], "{what}: the first stored pixel's corner");
        }
    }
}

/// A made-up ICC profile of `len` bytes (at least a header's 128) whose header names the color
/// space `space`; the bytes after the header differ from place to place.
fn icc_profile(space: &[u8; 4], len: usize) -> Vec<u8> {
    let mut icc: Vec<u8> = (0..len).map(|i| (i % 251) as u8).collect();
    icc[..4].copy_from_slice(&u32::try_from(len).unwrap().to_be_bytes());
    icc[12..16].copy_from_slice(b"mntr");
    icc[16..20].copy_from_slice(space);
    icc[36..40].copy_from_slice(b"acsp");
    icc
}

/// `tiff` (little-endian) with an ICCProfile tag (34675, of type UNDEFINED) holding `icc`: its first
/// directory copied to the end of the file with the tag added in order, as [`tiff_oriented`] adds
/// its tag.
fn tiff_with_icc(tiff: &[u8], icc: &[u8]) -> Vec<u8> {
    let at = usize::try_from(u32::from_le_bytes(tiff[4..8].try_into().unwrap())).unwrap();
    let n = usize::from(u16::from_le_bytes([tiff[at], tiff[at + 1]]));
    let mut entries: Vec<Vec<u8>> = tiff[at + 2..at + 2 + 12 * n].chunks(12).map(<[u8]>::to_vec).collect();
    let mut out = tiff.to_vec();
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let data = u32::try_from(out.len()).unwrap();
    out.extend(icc);
    if out.len() % 2 == 1 {
        out.push(0);
    }
    let i = entries.iter().position(|e| u16::from_le_bytes([e[0], e[1]]) > 34675).unwrap_or(n);
    let count = u32::try_from(icc.len()).unwrap();
    entries.insert(i, [&34675u16.to_le_bytes()[..], &7u16.to_le_bytes(), &count.to_le_bytes(), &data.to_le_bytes()].concat());
    let ifd = u32::try_from(out.len()).unwrap();
    out[4..8].copy_from_slice(&ifd.to_le_bytes());
    out.extend(u16::try_from(n + 1).unwrap().to_le_bytes());
    out.extend(entries.concat());
    out.extend([0; 4]);
    out
}

/// A CMYK TIFF with an alpha channel, chunky or planar, converts its inks through the CMYK profile
/// it embeds, and through the active color settings with a damaged one or none.
#[test]
fn cmyk_tiffs_with_alpha_convert_through_their_profile() {
    use super::tests_psdread::{black_ink_only_profile, near};
    let icc = black_ink_only_profile();
    let mut broken = icc.clone();
    broken[36] = b'x';
    // Cyan, then black ink at 128 of 255 (L 49.8, sRGB gray 118), then no ink.
    let none = vec![0; 6];
    let channels = [vec![255, 0, 0, 0, 0, 0], none.clone(), none, vec![0, 128, 0, 0, 0, 0], vec![255, 255, 0, 255, 255, 255]];
    for planar in [false, true] {
        let tiff = hand_tiff(5, 8, &[2], planar, &channels);
        let read = |bytes: &[u8]| {
            let (stored, _, px) = stored_pixels("a CMYK TIFF with alpha", &raster_image(bytes).unwrap());
            assert_eq!(stored, None, "the pixels are sRGB");
            px.to_rgba8()
        };
        let px = read(&tiff_with_icc(&tiff, &icc));
        let [cyan, gray, clear] = [0, 1, 2].map(|x| px.get_pixel(x, 0).0);
        assert!(near(cyan, [255; 4], 1), "planar {planar}: the profile's cyan prints nothing: {cyan:?}");
        assert!(near(gray, [118, 118, 118, 255], 2), "planar {planar}: {gray:?}");
        assert_eq!(clear[3], 0);
        let active = read(&tiff);
        assert!(active.get_pixel(0, 0).0[0] < 128, "cyan in the active settings: {:?}", active.get_pixel(0, 0));
        assert!(read(&tiff_with_icc(&tiff, &broken)) == active, "planar {planar}: a damaged profile");
    }
}

/// The ICC profile and pixels of a stored image, read by the image decoder for its format.
fn stored_pixels(what: &str, img: &RasterImage) -> (Option<Vec<u8>>, image::ExtendedColorType, image::DynamicImage) {
    use image::ImageDecoder as _;
    let bytes = Cursor::new(img.blob.bytes.as_slice());
    let mut d: Box<dyn image::ImageDecoder> = match img.blob.mime.as_str() {
        "image/png" => Box::new(image::codecs::png::PngDecoder::new(bytes).unwrap()),
        "image/tiff" => Box::new(image::codecs::tiff::TiffDecoder::new(bytes).unwrap()),
        other => panic!("{what}: stored as {other}"),
    };
    let icc = d.icc_profile().unwrap();
    let color = d.original_color_type();
    (icc, color, image::DynamicImage::from_decoder(d).unwrap())
}

/// An image turned by its orientation and stored as PNG keeps the gray or RGB ICC profile its file
/// carries, and its 16-bit samples at 16 bits, from a PNG, a JPEG, a WebP and a TIFF; a TIFF the
/// image decoder reads, stored as PNG without a turn, keeps them too. A profile of another color
/// space than the samples' is left out.
#[test]
fn images_stored_as_png_keep_their_icc_profile_and_16_bit_samples() {
    use image::{DynamicImage, ImageEncoder as _};
    let (rgb_icc, gray_icc, cmyk_icc) = (icc_profile(b"RGB ", 600), icc_profile(b"GRAY", 300), icc_profile(b"CMYK", 400));
    // 3 × 2, every sample's low byte different.
    let rgb16 = image::ImageBuffer::from_fn(3, 2, |x, y| {
        let v = u16::try_from(x * 0x1111 + y * 0x2345).unwrap();
        image::Rgb([0x1000 + v, 0x8001 + v, 0xF0F3 - v])
    });
    let rgb16 = DynamicImage::ImageRgb16(rgb16);
    let gray16 = DynamicImage::ImageLuma16(image::ImageBuffer::from_fn(3, 2, |x, y| image::Luma([u16::try_from(x * 0x3001 + y * 0x0107).unwrap()])));
    let rgb8 = DynamicImage::ImageRgb8(image::RgbImage::from_fn(3, 2, |x, y| image::Rgb([u8::try_from(x * 70 + y * 9).unwrap(), 200, 13])));
    let png = |img: &DynamicImage, icc: &[u8], orientation: u16| {
        let mut out = Vec::new();
        let mut enc = image::codecs::png::PngEncoder::new(&mut out);
        enc.set_icc_profile(icc.to_vec()).unwrap();
        enc.set_exif_metadata(exif_block(orientation, (150, 150))).unwrap();
        img.write_with_encoder(enc).unwrap();
        out
    };
    let webp = {
        let mut out = Vec::new();
        let mut enc = image::codecs::webp::WebPEncoder::new_lossless(&mut out);
        enc.set_icc_profile(rgb_icc.clone()).unwrap();
        enc.set_exif_metadata(exif_block(6, (150, 150))).unwrap();
        rgb8.write_with_encoder(enc).unwrap();
        out
    };
    let tiff = |orientation: Option<u16>| {
        let mut out = Vec::new();
        let mut enc = image::codecs::tiff::TiffEncoder::new(Cursor::new(&mut out));
        enc.set_icc_profile(rgb_icc.clone()).unwrap();
        rgb16.write_with_encoder(enc).unwrap();
        match orientation {
            Some(o) => tiff_oriented(&out, o, false, None),
            None => out,
        }
    };
    // (what, file, the ICC profile to keep, the pixels as they show, 16 bits)
    type Case<'a> = (&'a str, Vec<u8>, Option<&'a [u8]>, DynamicImage, bool);
    let cases: Vec<Case> = vec![
        ("16-bit RGB PNG, orientation 6", png(&rgb16, &rgb_icc, 6), Some(&rgb_icc), rgb16.rotate90(), true),
        ("16-bit gray PNG, orientation 8", png(&gray16, &gray_icc, 8), Some(&gray_icc), gray16.rotate270(), true),
        ("8-bit RGB PNG, orientation 3", png(&rgb8, &rgb_icc, 3), Some(&rgb_icc), rgb8.rotate180(), false),
        ("RGB PNG with a CMYK profile, orientation 6", png(&rgb8, &cmyk_icc, 6), None, rgb8.rotate90(), false),
        ("WebP, orientation 6", webp, Some(&rgb_icc), rgb8.rotate90(), false),
        ("16-bit RGB TIFF, not turned", tiff(None), Some(&rgb_icc), rgb16.clone(), true),
        ("16-bit RGB TIFF, orientation 6", tiff(Some(6)), Some(&rgb_icc), rgb16.rotate90(), true),
    ];
    for (what, file, icc, want, wide) in cases {
        let img = raster_image(&file).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!((img.width, img.height, img.blob.mime.as_str()), (want.width(), want.height(), "image/png"), "{what}");
        let (kept, color, px) = stored_pixels(what, &img);
        assert_eq!(kept.as_deref(), icc, "{what}: the ICC profile");
        assert_eq!(color.bits_per_pixel() / u16::from(color.channel_count()), if wide { 16 } else { 8 }, "{what}: the sample depth");
        if wide {
            assert_eq!(px.to_rgb16(), want.to_rgb16(), "{what}: the samples");
        } else {
            assert_eq!(px.to_rgb8(), want.to_rgb8(), "{what}: the samples");
        }
    }
    // A JPEG's samples change in encoding; its profile is kept.
    let mut jpg = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpg, 95);
    enc.set_icc_profile(rgb_icc.clone()).unwrap();
    rgb8.write_with_encoder(enc).unwrap();
    let exif = [b"Exif\0\0".as_slice(), &exif_block(6, (150, 150))].concat();
    let mut turned = jpg[..2].to_vec();
    turned.extend([0xff, 0xe1]);
    turned.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    turned.extend(&exif);
    turned.extend(&jpg[2..]);
    let img = raster_image(&turned).unwrap();
    assert_eq!((img.width, img.height, img.blob.mime.as_str()), (2, 3, "image/png"), "JPEG");
    assert_eq!(stored_pixels("JPEG", &img).0, Some(rgb_icc.clone()), "JPEG: the ICC profile");
    // Not turned, a PNG keeps its own bytes.
    let plain = png(&rgb16, &rgb_icc, 1);
    assert_eq!(raster_image(&plain).unwrap().blob.bytes.as_slice(), plain.as_slice(), "a PNG as taken keeps its bytes");
}

/// A CMYK TIFF stored again, because it stores one plane per ink or because its orientation turns
/// it, keeps its ICC profile as tag 34675 and its 8 or 16 bits a sample, exactly; one that stores
/// its inks together and isn't turned keeps its own bytes.
#[test]
fn cmyk_tiffs_written_again_keep_their_icc_profile_and_depth() {
    use image::DynamicImage;
    let icc = icc_profile(b"CMYK", 900);
    // 3 × 2, no black, every sample's low byte different.
    let ink = |c: usize, p: usize| -> u16 { u16::try_from(0x0101 * (c * 5 + p + 1) + 0x10 * p + c).unwrap() };
    for bits in [8u16, 16] {
        let sample = |c: usize, p: usize| match (c, bits) {
            (3, _) => 0,
            (_, 16) => ink(c, p),
            _ => ink(c, p) & 0xFF,
        };
        let channels: Vec<Vec<u16>> = (0..4).map(|c| (0..6).map(|p| sample(c, p)).collect()).collect();
        // The image decoder shows a CMYK pixel without black as 1 - C, 1 - M, 1 - Y, exactly.
        let full = if bits == 16 { 0xFFFF } else { 0xFF };
        let shown: Vec<u16> = (0..6).flat_map(|p| (0..3).map(|c| full - channels[c][p]).collect::<Vec<_>>()).collect();
        let shown = if bits == 16 {
            DynamicImage::ImageRgb16(image::ImageBuffer::from_raw(3, 2, shown).unwrap())
        } else {
            DynamicImage::ImageRgb8(image::RgbImage::from_raw(3, 2, shown.iter().map(|v| u8::try_from(*v).unwrap()).collect()).unwrap())
        };
        for planar in [false, true] {
            let file = tiff_with_icc(&hand_tiff(5, bits, &[], planar, &channels), &icc);
            for (orientation, want) in [(None, shown.clone()), (Some(6), shown.rotate90()), (Some(3), shown.rotate180())] {
                let what = format!("{bits} bits, planar {planar}, orientation {orientation:?}");
                let file = orientation.map_or_else(|| file.clone(), |o| tiff_oriented(&file, o, false, Some(150)));
                let img = raster_image(&file).unwrap_or_else(|e| panic!("{what}: {e}"));
                if orientation.is_none() && !planar {
                    assert_eq!(img.blob.bytes.as_slice(), file.as_slice(), "{what}: kept as it is");
                }
                let (kept, color, px) = stored_pixels(&what, &img);
                assert_eq!(kept.as_deref(), Some(icc.as_slice()), "{what}: the ICC profile");
                let depth = if bits == 16 { image::ExtendedColorType::Cmyk16 } else { image::ExtendedColorType::Cmyk8 };
                assert_eq!(color, depth, "{what}: the sample depth");
                assert_eq!(px, want, "{what}: the samples");
            }
        }
    }
}

/// A CMYK JPEG turned by its orientation and stored as a CMYK TIFF keeps its whole ICC profile,
/// put together from the two APP2 segments a profile larger than one segment is split into.
#[test]
fn a_turned_cmyk_jpeg_keeps_its_icc_profile_from_every_segment() {
    use vectorcraft_render::encode::jpeg::{self, ColorModel, JpegOptions};
    let icc = icc_profile(b"CMYK", 70_000);
    let inks: Vec<u8> = (0..16u32 * 8).flat_map(|i| [u8::try_from(i).unwrap(), 0, 0, 40]).collect();
    let o = JpegOptions { color_model: ColorModel::Cmyk, embed_icc: false, ..Default::default() };
    let jpg = jpeg::encode(&inks, 16, 8, 100, None, &o).unwrap();
    let exif = [b"Exif\0\0".as_slice(), &exif_block(6, (300, 300))].concat();
    let mut file = jpg[..2].to_vec();
    file.extend([0xff, 0xe1]);
    file.extend(u16::try_from(exif.len() + 2).unwrap().to_be_bytes());
    file.extend(&exif);
    let chunks: Vec<&[u8]> = icc.chunks(65_519).collect();
    assert_eq!(chunks.len(), 2, "the profile takes two segments");
    for (i, chunk) in chunks.iter().enumerate() {
        file.extend([0xff, 0xe2]);
        file.extend(u16::try_from(chunk.len() + 16).unwrap().to_be_bytes());
        file.extend(b"ICC_PROFILE\0");
        file.extend([u8::try_from(i + 1).unwrap(), 2]);
        file.extend(*chunk);
    }
    file.extend(&jpg[2..]);
    let img = raster_image(&file).unwrap();
    assert_eq!((img.width, img.height, img.blob.mime.as_str()), (8, 16, "image/tiff"));
    let (kept, color, _) = stored_pixels("CMYK JPEG", &img);
    assert_eq!(color, image::ExtendedColorType::Cmyk8);
    assert!(kept.as_deref() == Some(icc.as_slice()), "the whole ICC profile: {:?} bytes", kept.map(|k| k.len()));
}

/// With `importer` named, a file up to the importer's limit is read whole and a larger one is an
/// error, whatever its content.
#[test]
fn read_path_for_a_named_importer_stops_at_the_limit() {
    let limit = vectorcraft_plugins::import::MAX_INPUT_BYTES as u64;
    let dir = tmp_dir("read-path-limit");
    let path = dir.join("drawing.tuv");
    let name = path.to_string_lossy().into_owned();
    let named = json!({"importer": "plugin.test.notinstalled"});
    let sized = |len: u64| {
        std::fs::write(&path, b"\x89PNG\r\n\x1a\n").unwrap();
        std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(len).unwrap();
    };
    for len in [8, 64 << 10, 70_000, limit] {
        sized(len);
        assert_eq!(importer::read_path(&name, &named).unwrap().len() as u64, len);
    }
    sized(limit + 1);
    let e = importer::read_path(&name, &named).unwrap_err();
    assert!(e.to_string().contains("larger than") && e.to_string().contains("drawing.tuv"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #3084, #2096: Export for Screens writes JPGs a strict reader opens, in every colour model and at
/// the qualities and scales the reports used. A four-component (CMYK) file has no JFIF segment,
/// which describes only one- and three-component images (#3140); RGB and gray files keep it.
#[test]
fn export_for_screens_jpgs_open_in_every_colour_model() {
    let mut s = session(100.0, 80.0, 1);
    s.execute("paint.setFill", &json!({"color": "#cc3300"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 40})).unwrap();
    for (model, components) in [("rgb", 3), ("cmyk", 4), ("gray", 1)] {
        for quality in [100, 80, 50] {
            let r = s
                .execute(
                    "document.exportForScreens",
                    &json!({"formats": [{"format": "jpg"}, {"format": "jpg", "scale": 2}], "settings": {"jpg": {"colorModel": model, "quality": quality}}}),
                )
                .unwrap();
            let files = r["files"].as_array().unwrap();
            assert_eq!(files.len(), 2, "{model} {quality}: {r}");
            for (f, width) in files.iter().zip([100, 200]) {
                let bytes = b64(f);
                let what = format!("{model} q{quality} {}", f["name"]);
                assert_eq!(bytes.get(..2), Some(&[0xFF, 0xD8][..]), "{what}: starts with SOI");
                let jfif = bytes.get(2..4) == Some(&[0xFF, 0xE0][..]);
                assert_eq!(jfif, components != 4, "{what}: JFIF only on one- and three-component files");
                let image = image::load_from_memory(&bytes).unwrap_or_else(|e| panic!("{what}: {e}"));
                assert_eq!(image.width(), width, "{what}");
            }
        }
    }
}
