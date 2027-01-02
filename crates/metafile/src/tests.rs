//! EMF and WMF output read back record by record: headers, record sizes, paths, pens, brushes,
//! clips, images, and what each format leaves out.

use std::sync::Arc;

use craft_geom::{Affine, PathData, Point, Rect, shapes};
use vectorcraft_color::{Color, Gradient, GradientPaint, GradientStop, Paint, Swatch};
use vectorcraft_doc::{
    Appearance, CharStyle, Dash, Document, ImageBlob, ImageObject, LineCap, LineJoin, Node, NodeId, NodeKind, PatternDef, TextObject,
};

use crate::*;

mod cgm;
mod document_inks;
mod import;
mod invert;
mod pict;
mod pict_export;

/// Add `n` (with a fresh id) on top of `d`'s first layer.
pub(crate) fn add(d: &mut Document, mut n: Node) {
    n.id = d.alloc_id();
    let layer = d.layers[0].id;
    let at = d.layers[0].children().map_or(0, Vec::len);
    d.insert(Some(layer), at, n).unwrap();
}

/// A document of one `w` × `h` artboard holding `nodes` on its layer.
pub(crate) fn doc_with(w: f64, h: f64, nodes: Vec<Node>) -> Document {
    let mut d = Document::new(w, h);
    nodes.into_iter().for_each(|n| add(&mut d, n));
    d
}

pub(crate) fn path(p: PathData, fill: Paint, stroke: Paint, width: f64) -> Node {
    Node::path(NodeId(0), p, Appearance::basic(fill, stroke, width))
}

pub(crate) fn red() -> Paint {
    Paint::solid(Color::rgb8(255, 0, 0))
}

pub(crate) fn blue() -> Paint {
    Paint::solid(Color::rgb8(0, 0, 255))
}

/// A `w` × `h` PNG of `rgba`.
pub(crate) fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = craft_image_codecs::Image::from_raw(
        w,
        h,
        craft_image_codecs::ChannelLayout::Rgba,
        craft_image_codecs::SampleType::U8,
        rgba.repeat((w * h) as usize),
    )
    .unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// CRC-32 of a PNG chunk.
pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 == 1 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A 1 × 1 PNG whose IHDR claims `w` × `h` (and whose CRC matches): its size reads from the header,
/// but its pixel data no longer matches, so decoding it fails.
pub(crate) fn png_claiming(w: u32, h: u32) -> Vec<u8> {
    let mut png = craft_image_codecs::encode(
        &craft_image_codecs::Image::from_raw(1, 1, craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, vec![0]).unwrap(),
        craft_image_codecs::Format::Png,
        &craft_image_codecs::EncodeOptions::default(),
    )
    .unwrap();
    png[16..20].copy_from_slice(&w.to_be_bytes());
    png[20..24].copy_from_slice(&h.to_be_bytes());
    let crc = crc32(&png[12..29]);
    png[29..33].copy_from_slice(&crc.to_be_bytes());
    png
}

/// An image node of `bytes` placed by `xf`, its blob added to `d`.
pub(crate) fn image_node(d: &mut Document, bytes: Vec<u8>, w: u32, h: u32, xf: Affine) -> Node {
    let blob = ImageBlob::new("image/png", bytes);
    let key = blob.content_key();
    d.images.insert(key.clone(), blob);
    Node::new(
        NodeId(0),
        NodeKind::Image(Box::new(ImageObject { key, width: w, height: h, xf, link: None, placement: Default::default(), pixels: None })),
    )
}

pub(crate) fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub(crate) fn i32_at(b: &[u8], at: usize) -> i32 {
    i32::from_le_bytes(b[at..at + 4].try_into().unwrap())
}

pub(crate) fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(b[at..at + 2].try_into().unwrap())
}

/// The EMF's records: (type, the whole record).
pub(crate) fn emf_records(b: &[u8]) -> Vec<(u32, &[u8])> {
    let mut out = vec![];
    let mut at = 0;
    while at < b.len() {
        let size = u32_at(b, at + 4) as usize;
        assert!(size >= 8 && size.is_multiple_of(4), "record size {size} at {at}");
        out.push((u32_at(b, at), &b[at..at + size]));
        at += size;
    }
    assert_eq!(at, b.len(), "records end at the end of the file");
    out
}

/// The WMF's records after both headers: (function, the whole record).
pub(crate) fn wmf_records(b: &[u8]) -> Vec<(u16, &[u8])> {
    let mut out = vec![];
    let mut at = 22 + 18;
    while at < b.len() {
        let words = u32_at(b, at) as usize;
        assert!(words >= 3, "record of {words} words at {at}");
        out.push((u16_at(b, at + 4), &b[at..at + words * 2]));
        at += words * 2;
    }
    assert_eq!(at, b.len());
    out
}

pub(crate) fn emf(d: &Document) -> Output {
    export(d, d.artboards[0].rect, Kind::Emf).unwrap()
}

pub(crate) fn wmf(d: &Document) -> Output {
    export(d, d.artboards[0].rect, Kind::Wmf).unwrap()
}

fn kinds(recs: &[(u32, &[u8])]) -> Vec<u32> {
    recs.iter().map(|r| r.0).collect()
}

fn count(k: &[u32], kind: u32) -> usize {
    k.iter().filter(|x| **x == kind).count()
}

#[test]
fn emf_header_frame_is_the_region_in_hundredths_of_a_millimetre() {
    // 72 × 144 pt is 25.4 × 50.8 mm; a rectangle from (36, 36) to (54, 72) pt.
    let d = doc_with(72.0, 144.0, vec![path(shapes::rectangle(Rect::new(36.0, 36.0, 54.0, 72.0)), red(), Paint::None, 0.0)]);
    let b = &emf(&d).bytes;
    assert_eq!(sniff(b), Some(Kind::Emf));
    assert_eq!(u32_at(b, 0), 1);
    assert_eq!(u32_at(b, 40), 0x464D_4520, "the \" EMF\" signature");
    // rclFrame.
    assert_eq!([i32_at(b, 24), i32_at(b, 28), i32_at(b, 32), i32_at(b, 36)], [0, 0, 2540, 5080]);
    // rclBounds, in device units of 0.01 mm: the rectangle.
    assert_eq!([i32_at(b, 8), i32_at(b, 12), i32_at(b, 16), i32_at(b, 20)], [1270, 1270, 1905, 2540]);
    // The reference device has 100 pixels a millimetre.
    let (dev, mm) = ((i32_at(b, 72), i32_at(b, 76)), (i32_at(b, 80), i32_at(b, 84)));
    assert_eq!(dev, (mm.0 * 100, mm.1 * 100));
    assert_eq!((u32_at(b, 100), u32_at(b, 104)), (mm.0 as u32 * 1000, mm.1 as u32 * 1000), "micrometres");
    // The description names the app.
    let n = u32_at(b, 60) as usize;
    let off = u32_at(b, 64) as usize;
    assert_eq!(off, 108);
    let desc: Vec<u16> = (0..n).map(|i| u16_at(b, off + 2 * i)).collect();
    assert!(String::from_utf16_lossy(&desc).starts_with("VectorCraft\0"));
    // An empty picture has empty bounds.
    let empty = emf(&doc_with(72.0, 72.0, vec![]));
    assert_eq!([i32_at(&empty.bytes, 8), i32_at(&empty.bytes, 16)], [0, -1]);
}

#[test]
fn emf_record_sizes_add_up_to_the_header_totals() {
    let mut d = doc_with(200.0, 100.0, vec![]);
    let img = image_node(&mut d, png(3, 2, [0, 128, 0, 255]), 3, 2, Affine::translate((10.0, 10.0)) * Affine::scale(10.0));
    add(&mut d, img);
    add(&mut d, path(shapes::ellipse(Rect::new(50.0, 10.0, 150.0, 90.0)), red(), blue(), 2.0));
    let b = emf(&d).bytes;
    let recs = emf_records(&b);
    assert_eq!(u32_at(&b, 48) as usize, b.len(), "nBytes");
    assert_eq!(u32_at(&b, 52) as usize, recs.len(), "nRecords");
    assert_eq!(u16_at(&b, 56), 3, "nHandles: the reserved slot, a brush and a pen");
    let (last, eof) = recs.last().copied().unwrap();
    assert_eq!((last, eof.len()), (14, 20), "EMR_EOF ends the file");
    assert_eq!(u32_at(eof, 16), 20, "nSizeLast");
    // Fixed-size records have their fixed sizes.
    for (k, r) in &recs {
        let fixed = match k {
            18 | 19 | 34 | 37 | 40 | 58 | 67 => Some(12),
            27 | 54 => Some(16),
            33 | 59 | 60 | 61 => Some(8),
            39 | 62 | 64 => Some(24),
            35 => Some(32),
            36 => Some(36),
            _ => None,
        };
        if let Some(f) = fixed {
            assert_eq!(r.len(), f, "record {k}");
        }
    }
    // StretchDIBits: its bitmap where its offsets say, 3 × 2 pixels of 24 bits (rows of 12 bytes).
    let sdib = recs.iter().find(|r| r.0 == 81).unwrap().1;
    assert_eq!([u32_at(sdib, 48), u32_at(sdib, 52), u32_at(sdib, 56), u32_at(sdib, 60)], [80, 40, 120, 24]);
    assert_eq!(sdib.len(), 144);
}

#[test]
fn emf_paths_keep_their_curves_brushes_and_pens() {
    let mut e = path(shapes::ellipse(Rect::new(10.0, 10.0, 60.0, 40.0)), red(), blue(), 4.0);
    if let Some(st) = e.appearance.stroke_mut() {
        st.cap = LineCap::Round;
        st.join = LineJoin::Bevel;
    }
    let b = emf(&doc_with(100.0, 100.0, vec![e])).bytes;
    let recs = emf_records(&b);
    let k = kinds(&recs);
    assert!(k.contains(&5), "EMR_POLYBEZIERTO keeps the curves");
    assert!(k.contains(&62) && k.contains(&64), "filled, then stroked");
    let brush = recs.iter().find(|r| r.0 == 39).unwrap().1;
    assert_eq!(u32_at(brush, 16), 0x0000_00ff, "a red COLORREF");
    let pen = recs.iter().find(|r| r.0 == 95).unwrap().1;
    let style = u32_at(pen, 28);
    assert_eq!(style & 0x000f_0000, 0x0001_0000, "geometric");
    assert_eq!(style & 0xf00, 0, "round caps");
    assert_eq!(style & 0xf000, 0x1000, "bevel joins");
    assert_eq!(u32_at(pen, 32), (4.0 * 2540.0 / 72.0f64).round() as u32, "4 pt in 0.01 mm");
    assert_eq!(u32_at(pen, 40), 0x00ff_0000, "a blue COLORREF");
    assert!(recs.iter().any(|r| r.0 == 19 && u32_at(r.1, 8) == 2), "WINDING for non-zero");
    // One brush and one pen for two shapes of the same colours.
    let two = doc_with(
        100.0,
        100.0,
        vec![
            path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), blue(), 1.0),
            path(shapes::rectangle(Rect::new(20.0, 0.0, 30.0, 10.0)), red(), blue(), 1.0),
        ],
    );
    let k = kinds(&emf_records(&emf(&two).bytes));
    assert_eq!((count(&k, 39), count(&k, 95)), (1, 1));
}

#[test]
fn emf_dashes_are_pen_styles() {
    let mut l = path(shapes::line(Point::new(10.0, 10.0), Point::new(90.0, 10.0)), Paint::None, blue(), 2.0);
    l.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 0.0, align_corners: false });
    let b = emf(&doc_with(100.0, 100.0, vec![l.clone()])).bytes;
    let recs = emf_records(&b);
    let pen = recs.iter().find(|r| r.0 == 95).unwrap().1;
    assert_eq!(u32_at(pen, 28) & 0xf, 7, "PS_USERSTYLE");
    assert_eq!(u32_at(pen, 48), 2);
    assert_eq!([u32_at(pen, 52), u32_at(pen, 56)], [(6.0 * 2540.0 / 72.0f64).round() as u32, (3.0 * 2540.0 / 72.0f64).round() as u32]);
    // With an offset, the dashes are separate lines drawn with a solid pen.
    l.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![6.0, 3.0], offset: 2.0, align_corners: false });
    let b = emf(&doc_with(100.0, 100.0, vec![l])).bytes;
    let recs = emf_records(&b);
    assert_eq!(u32_at(recs.iter().find(|r| r.0 == 95).unwrap().1, 28) & 0xf, 0);
    assert!(count(&kinds(&recs), 27) > 5, "a move-to for each dash");
}

#[test]
fn emf_clips_gradients_and_images() {
    let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut d = doc_with(100.0, 100.0, vec![path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 30.0)), g, Paint::None, 0.0)]);
    let opaque = image_node(&mut d, png(4, 4, [10, 20, 30, 255]), 4, 4, Affine::translate((0.0, 50.0)));
    let clear = image_node(&mut d, png(4, 4, [10, 20, 30, 100]), 4, 4, Affine::translate((50.0, 50.0)) * Affine::rotate(0.3));
    add(&mut d, opaque);
    add(&mut d, clear);
    let out = emf(&d);
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
    let recs = emf_records(&out.bytes);
    let k = kinds(&recs);
    // The region's clip, then the gradient's clip around its image.
    assert_eq!(count(&k, 67), 2);
    assert_eq!(count(&k, 33), count(&k, 34), "every save is restored");
    // The (opaque) gradient's image and the opaque image are StretchDIBits; the translucent one
    // AlphaBlend with per-pixel alpha.
    assert_eq!(count(&k, 81), 2);
    let ab = recs.iter().find(|r| r.0 == 114).unwrap().1;
    assert_eq!(&ab[40..44], &[0, 0, 255, 1]);
    // Images are placed by a world transform, reset after each.
    assert_eq!((count(&k, 35), count(&k, 36)), (3, 3));
}

/// An image in an embedded RGB profile is written with the colors it shows, as a metafile has no
/// place for the profile.
#[test]
fn an_image_with_a_profile_is_written_in_srgb() {
    use vectorcraft_color::cms;
    let icc = cms::icc_bytes(cms::WIDE_GAMUT_RGB).unwrap().to_vec();
    let numbers = [200u8, 40, 90, 255];
    let img = craft_image_codecs::Image::from_u8(4, 4, craft_image_codecs::ChannelLayout::Rgba, numbers.repeat(16)).unwrap();
    let img = img.with_icc(Some(icc));
    let shown: [u8; 4] = vectorcraft_doc::source_icc::shown_rgba8(&img)[..4].try_into().unwrap();
    assert_ne!(shown, numbers);
    let tagged = craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap();
    let written = |bytes: Vec<u8>, kind: Kind| {
        let mut d = doc_with(100.0, 100.0, vec![]);
        let n = image_node(&mut d, bytes, 4, 4, Affine::scale(10.0));
        add(&mut d, n);
        export(&d, d.artboards[0].rect, kind).unwrap().bytes
    };
    for kind in [Kind::Emf, Kind::Wmf] {
        assert!(written(tagged.clone(), kind) == written(png(4, 4, shown), kind), "the colors shown");
        assert!(written(tagged.clone(), kind) != written(png(4, 4, numbers), kind), "not the numbers");
    }
}

#[test]
fn emf_reports_the_flat_color_fallback_for_a_contour_gradient() {
    let gradient = Gradient { kind: vectorcraft_color::GradientKind::Contour, ..Gradient::default() };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
    let shape = shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 30.0));
    let out = emf(&doc_with(100.0, 100.0, vec![path(shape, paint, Paint::None, 0.0)]));
    assert!(out.warnings.iter().any(|w| w.contains("contour") && w.contains("one colour")), "{:?}", out.warnings);
    assert_eq!(count(&kinds(&emf_records(&out.bytes)), 81), 0, "a contour is not exported as a linear gradient bitmap");
}

/// The image of a gradient between two spot inks shows them printed over each other, as the canvas
/// draws it; with a process color at one end the two mix evenly.
#[test]
fn a_gradient_between_two_spot_inks_prints_them_over_each_other() {
    let colors = [("Warm", Color::rgb(1.0, 0.3, 0.0)), ("Ink", Color::BLACK)];
    let halfway = |spot| {
        let stops = colors.iter().zip([0.0, 1.0]).map(|((name, c), at)| GradientStop { swatch: Some((*name).into()), ..GradientStop::new(at, *c) });
        let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient { stops: stops.collect(), ..Gradient::default() })));
        let mut d = doc_with(100.0, 100.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), g, Paint::None, 0.0)]);
        d.raster_effects_ppi = 72.0;
        for (name, color) in colors {
            d.swatches.push(Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: spot || name == "Warm" });
        }
        let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        let image = ops.iter().find_map(|o| if let crate::scene::Op::Image { image, .. } = o { Some(image) } else { None }).expect("an image");
        let at = (image.height / 2 * image.width + image.width / 2) as usize * 4;
        [image.rgba[at], image.rgba[at + 1], image.rgba[at + 2]]
    };
    let near = |got: [u8; 3], want: [u8; 3]| got.iter().zip(want).all(|(g, w)| g.abs_diff(w) <= 8);
    // Half of each ink lets half of the red through, 0.65 × 0.5 of the green and 0.5 × 0.5 of the blue.
    let (over, even) = (halfway(true), halfway(false));
    assert!(near(over, [128, 83, 64]), "between spot inks: {over:?}");
    assert!(near(even, [128, 38, 0]), "to a process color: {even:?}");
}

/// Gradient images stop at a budget of pixels in all: the gradients past it are written as one
/// color each, with a warning, and the ones before it keep their images.
#[test]
fn gradients_past_the_pixel_budget_are_written_as_one_color() {
    let g = || Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let rects = (0..3).map(|i| {
        let x = f64::from(i) * 30.0;
        path(shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), g(), Paint::None, 0.0)
    });
    let d = doc_with(100.0, 100.0, rects.collect());
    let images = |ops: &[crate::scene::Op]| ops.iter().filter(|o| matches!(o, crate::scene::Op::Image { .. })).count();
    let fills = |ops: &[crate::scene::Op]| ops.iter().filter(|o| matches!(o, crate::scene::Op::Fill { .. })).count();
    let warned = |w: &[String]| w.iter().any(|w| w.contains("64,000,000 pixels"));
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert_eq!((images(&ops), fills(&ops)), (3, 0));
    assert!(!warned(&warnings), "{warnings:?}");
    // Each gradient's image is 20 × 20 pixels at 72 ppi: room for two.
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_gradient_pixels(2 * 400 + 399).run();
    assert_eq!((images(&ops), fills(&ops)), (2, 1));
    assert!(warned(&warnings), "{warnings:?}");
}

/// An image changed by Perspective Distort is written as the clipped pieces of its mesh where
/// the format clips (EMF), and as one image at the placement nearest its corners, with a warning,
/// where it does not (WMF).
#[test]
fn a_distorted_image_is_its_mesh_with_clips_and_its_nearest_parallelogram_without() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    let img = image_node(&mut d, png(4, 4, [10, 20, 30, 255]), 4, 4, Affine::scale(10.0));
    add(&mut d, img);
    let id = d.layers[0].children().unwrap()[0].id;
    let q = [(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(q).unwrap();
    let images = |ops: &[crate::scene::Op]| ops.iter().filter(|o| matches!(o, crate::scene::Op::Image { .. })).count();
    let warned = |w: &[String]| w.iter().any(|w| w.contains("Perspective Distort or Free Distort"));
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(images(&ops) > 2 && !warned(&warnings), "{} images, {warnings:?}", images(&ops));
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, false).run();
    assert!(images(&ops) == 1 && warned(&warnings), "{} images, {warnings:?}", images(&ops));
    // Without clips, the image is placed by the affine map nearest its corners.
    let near = vectorcraft_doc::image_quad::nearest_affine(d.node(id).unwrap()).unwrap();
    let placed = ops.iter().find_map(|o| match o {
        crate::scene::Op::Image { xf, .. } => Some(*xf),
        _ => None,
    });
    // test-lint: allow all-unguarded an affine transform has 6 coefficients
    assert!(placed.unwrap().as_coeffs().iter().zip(near.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-9), "{placed:?} against {near:?}");
}

/// A 64 × 64 px image whose colors name the place of each pixel.
fn numbered_pixels() -> Vec<u8> {
    let mut pixels = vec![];
    for y in 0..64u8 {
        for x in 0..64u8 {
            pixels.extend_from_slice(&[x * 4, y * 4, 0, 255]);
        }
    }
    let img =
        craft_image_codecs::Image::from_raw(64, 64, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, pixels).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// A hidden object at the top of a tile's art is not drawn, as on the canvas, and does not keep the
/// tiles from being merged.
#[test]
fn a_hidden_object_of_a_tile_is_not_written() {
    let mut hidden = path(shapes::rectangle(Rect::new(0.0, 0.0, 9.0, 9.0)), blue(), Paint::None, 0.0);
    hidden.visible = false;
    let shown = path(shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red(), Paint::None, 0.0);
    for (art, drawn) in [(vec![hidden.clone(), shown.clone()], true), (vec![shown, hidden.clone()], true), (vec![hidden], false)] {
        let mut d = doc_with(40.0, 40.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), pattern("dots"), Paint::None, 0.0)]);
        let mut def = PatternDef::new("dots", art.into_iter().map(Arc::new).collect());
        def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(def);
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        let colors: Vec<[u8; 3]> = fills(&ops).into_iter().map(|(_, rgb)| rgb).collect();
        assert_eq!(colors, if drawn { vec![[255, 0, 0]] } else { vec![] }, "one shape for the merged tiles: {warnings:?}");
    }
}

/// A distorted image drawn upright by a turned tile, whose own art is turned the other way, stores
/// about as many pixels as the same image outside a pattern: each piece is cropped to the box its
/// clips have on the page.
#[test]
fn the_pieces_of_a_distorted_image_in_a_turned_tile_store_the_pixels_they_show() {
    let turn = Affine::rotate_about(std::f64::consts::FRAC_PI_4, Point::new(50.0, 50.0));
    let distorted = |d: &mut Document, placed: Affine| {
        let mut n = image_node(d, numbered_pixels(), 64, 64, Affine::scale(1.5));
        n.set_image_corners([(30.0, 0.0), (66.0, 0.0), (96.0, 96.0), (0.0, 96.0)].map(|(x, y)| placed * Point::new(x, y))).unwrap();
        n
    };
    let stored = |d: &Document| {
        let (ops, _) = crate::scene::Scene::new(d, d.artboards[0].rect, true).run();
        let sizes = ops.iter().filter_map(|o| match o {
            crate::scene::Op::Image { image, .. } => Some(u64::from(image.width) * u64::from(image.height)),
            _ => None,
        });
        sizes.fold((0, 0), |(n, sum), size| (n + 1, sum + size))
    };
    let mut plain = doc_with(100.0, 100.0, vec![]);
    let n = distorted(&mut plain, Affine::IDENTITY);
    add(&mut plain, n);
    let paint = Paint::Pattern { pattern: "turned".into(), xf: turn };
    let mut tiled = doc_with(100.0, 100.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), paint, Paint::None, 0.0)]);
    let n = distorted(&mut tiled, turn.inverse());
    let mut def = PatternDef::new("turned", vec![Arc::new(n)]);
    // An instance is placed with its tile's corner on the pattern's origin.
    def.tile = Rect::new(0.0, 0.0, 1000.0, 1000.0);
    tiled.patterns.push(def);
    let ((pieces, want), (tiles_pieces, got)) = (stored(&plain), stored(&tiled));
    assert!(pieces > 8 && tiles_pieces >= pieces / 2, "{pieces} pieces, {tiles_pieces} in the tile");
    assert!(got * 4 < want * 5, "{got} pixels in the tile, {want} outside it");
}

/// Each piece of a distorted image's mesh in EMF stores the pixels inside its clips, not the
/// whole image, placed where the uncropped piece puts them.
#[test]
fn the_pieces_of_a_distorted_image_store_only_the_pixels_they_show() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    let n = image_node(&mut d, numbered_pixels(), 64, 64, Affine::scale(1.5));
    add(&mut d, n);
    let id = d.layers[0].children().unwrap()[0].id;
    let q = [(30.0, 0.0), (66.0, 0.0), (96.0, 96.0), (0.0, 96.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(q).unwrap();
    let art = vectorcraft_doc::image_quad::distorted_art(d.node(id).unwrap()).unwrap();
    let whole: Vec<Affine> = vectorcraft_doc::image_quad::distorted_pieces(&art)
        .iter()
        .filter_map(|p| match &p.children()?.get(1)?.kind {
            NodeKind::Image(im) => Some(im.xf),
            _ => None,
        })
        .collect();
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    let parts: Vec<(&craft_metafile::write::Image, Affine)> = ops
        .iter()
        .filter_map(|o| match o {
            crate::scene::Op::Image { image, xf, .. } => Some((&**image, *xf)),
            _ => None,
        })
        .collect();
    assert_eq!(parts.len(), whole.len());
    assert!(parts.len() > 8, "{}", parts.len());
    let stored: u64 = parts.iter().map(|(i, _)| u64::from(i.width) * u64::from(i.height)).sum();
    assert!(stored * 4 < 64 * 64 * parts.len() as u64, "{stored} pixels in {} pieces", parts.len());
    for ((part, xf), full) in parts.iter().zip(&whole) {
        // The part's first pixel names where it starts in the image.
        let (x0, y0) = (f64::from(part.rgba[0] / 4), f64::from(part.rgba[1] / 4));
        let want = *full * Affine::translate((x0, y0));
        // test-lint: allow all-unguarded an affine transform has 6 coefficients
        assert!(xf.as_coeffs().iter().zip(want.as_coeffs()).all(|(a, b)| (a - b).abs() < 1e-6), "{xf:?} against {want:?}");
        // Each row runs on from that pixel.
        let last = (part.width as usize - 1) * 4;
        assert_eq!(f64::from(part.rgba[last] / 4), x0 + f64::from(part.width - 1));
    }
}

/// A fill's raster effect is left out with a warning, and a hidden fill's, which draws nothing,
/// without one.
#[test]
fn a_hidden_fills_raster_effect_gives_no_warning() {
    for visible in [true, false] {
        let mut n = path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 30.0)), red(), blue(), 1.0);
        let fill = n.appearance.fill_mut().unwrap();
        fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
        fill.visible = visible;
        let out = emf(&doc_with(100.0, 100.0, vec![n]));
        assert_eq!(out.warnings.iter().any(|w| w.contains("raster effects")), visible, "{:?}", out.warnings);
    }
}

#[test]
fn type_is_written_as_outlines() {
    let t = TextObject::point(Point::new(10.0, 50.0), "Hi", CharStyle { fill: red(), ..CharStyle::default() });
    let d = doc_with(100.0, 100.0, vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]);
    let out = emf(&d);
    let k = kinds(&emf_records(&out.bytes));
    assert!(k.contains(&62), "glyphs are filled paths");
    assert!(!k.contains(&84) && !k.contains(&83), "no text records");
    // Said so (#3850).
    assert!(out.warnings.iter().any(|w| w.contains("type is written as outlines")), "{:?}", out.warnings);
}

/// The fill of stroked type shows where two contours of a letter overlap, alone and under a letter that
/// runs against it, and is open where one contour lies under that letter.
#[test]
fn the_fill_of_stroked_type_follows_the_contours_of_its_font() {
    let style = CharStyle { size: 100.0, fill: red(), stroke: blue(), stroke_width: 1.0, ..CharStyle::default() };
    let t = vectorcraft_text::test_fonts::crossed_type(Point::new(10.0, 80.0), false, style).unwrap();
    let d = doc_with(100.0, 100.0, vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]);
    let ops = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run().0;
    let reds: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            crate::scene::Op::Fill { path, rule, rgb: [255, 0, 0], .. } => Some((path, *rule)),
            _ => None,
        })
        .collect();
    assert_eq!(reds.len(), 1);
    let (path, rule) = reds[0];
    assert_eq!(rule, craft_geom::FillRule::NonZero);
    let shown = |x: f64| kurbo::Shape::winding(path, Point::new(x, 45.0)) != 0;
    // The ends of the crossbar in the left stem, which the bar crosses, and in the right stem, and the
    // crossbar under the bar beside the left stem.
    assert_eq!((shown(29.0), shown(60.0), shown(35.0)), (true, true, false));
}

/// The inline graphics of type are written with its outlines.
#[test]
fn inline_graphics_are_written_with_their_type() {
    let style = CharStyle { fill: red(), ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 50.0), "Hi", style.clone());
    let filled = |t: &TextObject| {
        let mut d = doc_with(100.0, 100.0, vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t.clone())))]);
        let art = path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), blue(), Paint::None, 0.0);
        d.symbols.push(vectorcraft_doc::Symbol { name: "mark".into(), art: Arc::new(art), dynamic: false });
        count(&kinds(&emf_records(&emf(&d).bytes)), 62)
    };
    let letters = filled(&t);
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("mark"), style));
    assert_eq!(filled(&t), letters + 1);
}

/// Type left of the region whose character stroke's miter spike reaches onto it is written, alone
/// and in a group and a symbol. As a clipping path, its stroke is written without the art it clips.
/// Without the stroke, the type is left out.
#[test]
fn type_whose_miter_spike_reaches_the_region_is_written() {
    let mitered_cases = ["type", "group", "symbol", "clip group"].map(|what| (what, true));
    for (what, mitered) in mitered_cases.into_iter().chain(["type", "group", "symbol"].map(|what| (what, false))) {
        let stroke = if mitered { blue() } else { Paint::None };
        let style = CharStyle { fill: red(), stroke, stroke_width: 8.0, stroke_miter_limit: 10.0, ..CharStyle::default() };
        // The wedge's tip is at x = -15 and the spike's point at about x = 13.
        let t = vectorcraft_text::test_fonts::wedge_type(Point::new(-85.0, 60.0), style).unwrap();
        let text = Node::new(NodeId(1), NodeKind::Text(Box::new(t)));
        let mut d = Document::new(100.0, 100.0);
        let n = match what {
            "group" => Node::group(NodeId(0), vec![Arc::new(text)]),
            "clip group" => {
                let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
                let member = path(shapes::rectangle(Rect::new(-80.0, 0.0, 90.0, 100.0)), green, Paint::None, 0.0);
                Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(text), Arc::new(member)], clip: true })
            }
            "symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(text) });
                Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY })
            }
            _ => text,
        };
        add(&mut d, n);
        let art = painted_layers(&d, d.artboards[0].rect).unwrap();
        assert_eq!(art.layers.iter().any(|(_, painted)| !painted.is_empty()), mitered, "{what}: {:?}", art.layers);
        if what == "clip group" {
            for clipping in [true, false] {
                let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
                let fills = fills(&ops);
                assert!(
                    fills.iter().any(|(_, rgb)| *rgb == [0, 0, 255])
                        || ops.iter().any(|op| matches!(op, crate::scene::Op::Stroke { pen, .. } if pen.rgb == [0, 0, 255])),
                    "{ops:?}"
                );
                assert!(fills.iter().all(|(_, rgb)| *rgb == [0, 0, 255]), "{fills:?}");
                assert!(!warnings.iter().any(|w| w.contains("clipping masks")), "{warnings:?}");
            }
        }
    }
}

/// Area type whose frame is right of the region and whose glyphs reach onto it clips a rectangle.
/// Without clips, the note about clipping masks is given when the rectangle is written, and not when
/// it is off the region and left out.
#[test]
fn a_clip_group_whose_clipped_art_is_off_the_region_gives_no_clipping_note() {
    for (left, written) in [(150.0, true), (220.0, false)] {
        let mut d = Document::new(200.0, 100.0);
        let mut t = TextObject::point(Point::new(10.0, 50.0), "Plan A", CharStyle { size: 20.0, fill: blue(), ..CharStyle::default() });
        t.xf = Affine::IDENTITY;
        t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(210.0, 10.0, 300.0, 60.0)) };
        t.para.left_indent = -60.0;
        t.cached_bounds = None;
        let text = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
        let member = path(shapes::rectangle(Rect::new(left, 10.0, 290.0, 60.0)), red(), Paint::None, 0.0);
        add(&mut d, Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(text), Arc::new(member)], clip: true }));
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let fills = fills(&ops);
            assert!(fills.iter().any(|(_, rgb)| *rgb == [0, 0, 255]), "the glyphs' fill, from {left}, clipping={clipping}: {ops:?}");
            assert_eq!(fills.iter().any(|(_, rgb)| *rgb == [255, 0, 0]), written, "from {left}, clipping={clipping}: {ops:?}");
            let noted = warnings.iter().any(|w| w.contains("clipping masks"));
            assert_eq!(noted, written && !clipping, "from {left}, clipping={clipping}: {warnings:?}");
        }
    }
}

/// Make `d`'s first layer clip by its first member.
fn clip_first_layer(d: &mut Document) {
    let id = d.layers[0].id;
    let Some(NodeKind::Layer { clip, .. }) = d.node_mut(id).map(|n| &mut n.kind) else { panic!("a layer") };
    *clip = true;
}

/// A layer's clipping path clips a rectangle that crosses the region. The rectangle is written, with
/// the notes about the layer's blending mode and, without clips, about the clipping mask, when the
/// clipping path is on the region. When the path is left of the region, neither the rectangle nor a
/// note is written.
#[test]
fn what_a_layer_clips_off_the_region_is_left_out() {
    for (left, on) in [(10.0, true), (-60.0, false)] {
        let clip = path(shapes::rectangle(Rect::new(left, 40.0, left + 50.0, 60.0)), Paint::None, Paint::None, 0.0);
        let member = path(shapes::rectangle(Rect::new(-60.0, 40.0, 60.0, 60.0)), red(), Paint::None, 0.0);
        let mut d = doc_with(200.0, 100.0, vec![clip, member]);
        clip_first_layer(&mut d);
        let layer = d.layers[0].id;
        d.node_mut(layer).unwrap().blend = vectorcraft_color::BlendMode::Multiply;
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let case = format!("clip from {left}, clipping={clipping}");
            assert_eq!(fills(&ops).len(), usize::from(on), "{case}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), on && !clipping, "{case}: {warnings:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("blending modes")), on, "{case}: {warnings:?}");
        }
        let art = painted_layers(&d, d.artboards[0].rect).unwrap();
        assert_eq!(art.layers.iter().any(|(_, painted)| !painted.is_empty()), on, "clip from {left}: {:?}", art.layers);
    }
}

/// A clipping path with a 10 pt blue stroke clips a red rectangle that crosses the region, in a
/// layer and in a group. When the path ends 3 pt left of the region, so that only its stroke reaches
/// it, the stroke is written without the rectangle and, in formats without clips, without the note
/// about clipping masks. They are written when the path reaches the region.
#[test]
fn what_a_path_clips_is_left_out_when_only_its_stroke_reaches_the_region() {
    for (right, reaches) in [(-3.0, false), (10.0, true)] {
        for layer in [true, false] {
            let clip = path(shapes::rectangle(Rect::new(-60.0, 40.0, right, 60.0)), Paint::None, blue(), 10.0);
            let member = path(shapes::rectangle(Rect::new(-60.0, 40.0, 60.0, 60.0)), red(), Paint::None, 0.0);
            let d = if layer {
                let mut d = doc_with(200.0, 100.0, vec![clip, member]);
                clip_first_layer(&mut d);
                d
            } else {
                let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
                doc_with(200.0, 100.0, vec![group])
            };
            for clipping in [true, false] {
                let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
                let case = format!("path to {right}, layer={layer}, clipping={clipping}");
                let stroked = fills(&ops).iter().any(|(_, rgb)| *rgb == [0, 0, 255])
                    || ops.iter().any(|op| matches!(op, crate::scene::Op::Stroke { pen, .. } if pen.rgb == [0, 0, 255]));
                assert!(stroked, "{case}: {ops:?}");
                assert_eq!(fills(&ops).iter().any(|(_, rgb)| *rgb == [255, 0, 0]), reaches, "{case}: {ops:?}");
                assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), reaches && !clipping, "{case}: {warnings:?}");
            }
        }
    }
}

/// An unpainted clipping path on the region, with stroke lobes baked into its outline, clips a
/// rectangle. The note about clipping masks (without clips) and the report of the lobes (in EMF) are
/// given when the rectangle is on the region, and not when it is left of the region and left out.
#[test]
fn a_clipping_path_on_the_region_gives_its_notes_only_with_clipped_art() {
    for (right, written) in [(-20.0, false), (60.0, true)] {
        let mut clip = path(shapes::rectangle(Rect::new(-60.0, 40.0, 10.0, 60.0)), Paint::None, Paint::None, 0.0);
        clip.extras_mut().baked_stroke_lobes = true;
        let member = path(shapes::rectangle(Rect::new(-60.0, 40.0, right, 60.0)), red(), Paint::None, 0.0);
        let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        let d = doc_with(200.0, 100.0, vec![group]);
        for clipping in [true, false] {
            let scene = || crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let ((ops, warnings), reported) = vectorcraft_effects::stroke::with_lobe_fallback(scene);
            let case = format!("rectangle to {right}, clipping={clipping}");
            assert_eq!(!fills(&ops).is_empty(), written, "{case}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), written && !clipping, "{case}: {warnings:?}");
            assert_eq!(reported, written && clipping, "{case}");
        }
    }
}

/// A clip group whose clipping path is a group of two rectangles, clipping by their overlap, holds a
/// rectangle on the region. When the two do not overlap they clip to nothing, and the rectangle is
/// left out, with clips and without, as is the note about clipping masks.
#[test]
fn what_a_path_without_an_outline_clips_is_left_out() {
    for (second, overlap) in [(20.0, true), (50.0, false)] {
        let part = |x: f64| Arc::new(path(shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), Paint::None, Paint::None, 0.0));
        let mut clip = Node::group(NodeId(0), vec![part(10.0), part(second)]);
        clip.extras_mut().clip_intersect = true;
        let member = path(shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), red(), Paint::None, 0.0);
        let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        let d = doc_with(200.0, 100.0, vec![group]);
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let case = format!("second from {second}, clipping={clipping}");
            assert_eq!(!fills(&ops).is_empty(), overlap, "{case}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), overlap && !clipping, "{case}: {warnings:?}");
        }
    }
}

/// The strokes of two rectangles that clip by their overlap draw when they overlap. Apart they clip to
/// nothing, and their strokes are left out, with clips and without.
#[test]
fn strokes_of_clipping_pieces_apart_are_left_out() {
    for (second, overlap) in [(20.0, true), (50.0, false)] {
        let part = |x: f64| Arc::new(path(shapes::rectangle(Rect::new(x, 40.0, x + 20.0, 60.0)), Paint::None, blue(), 2.0));
        let mut clip = Node::group(NodeId(0), vec![part(10.0), part(second)]);
        clip.extras_mut().clip_pieces = true;
        clip.extras_mut().clip_intersect = true;
        let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip)], clip: true });
        let d = doc_with(200.0, 100.0, vec![group]);
        for clipping in [true, false] {
            let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let strokes = ops.iter().filter(|op| matches!(op, crate::scene::Op::Stroke { .. })).count();
            assert_eq!(strokes, if overlap { 2 } else { 0 }, "second from {second}, clipping={clipping}: {ops:?}");
        }
    }
}

/// An open clipping path of three points on the region clips a rectangle. With the points on one
/// line the path encloses no area, and the rectangle is left out, with clips and without, as is the
/// note about clipping masks. With a bend it is written.
#[test]
fn what_a_straight_clipping_path_clips_is_left_out() {
    for (middle, bent) in [(50.0, false), (80.0, true)] {
        let mut line = craft_geom::BezPath::new();
        line.move_to((10.0, 40.0));
        line.line_to((50.0, middle));
        line.line_to((90.0, 60.0));
        let clip = path(PathData::from_bezpath(&line), Paint::None, Paint::None, 0.0);
        let member = path(shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), red(), Paint::None, 0.0);
        let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        let d = doc_with(200.0, 100.0, vec![group]);
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let case = format!("middle at {middle}, clipping={clipping}");
            assert_eq!(!fills(&ops).is_empty(), bent, "{case}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), bent && !clipping, "{case}: {warnings:?}");
        }
    }
}

/// A clipping path of two alike rectangles on the region clips a rectangle. By the even-odd rule the
/// two cancel one another, and the rectangle is left out, with clips and without, as is the note
/// about clipping masks. By the nonzero rule it is written.
#[test]
fn what_contours_that_cancel_one_another_clip_is_left_out() {
    use craft_geom::FillRule::{EvenOdd, NonZero};
    for (fill_rule, written) in [(NonZero, true), (EvenOdd, false)] {
        let rectangle = shapes::rectangle(Rect::new(10.0, 40.0, 90.0, 60.0)).subpaths;
        let mut clip = path(PathData::new([rectangle.clone(), rectangle].concat()), Paint::None, Paint::None, 0.0);
        let NodeKind::Path { rule, .. } = &mut clip.kind else { panic!("a path") };
        *rule = fill_rule;
        let member = path(shapes::rectangle(Rect::new(0.0, 40.0, 100.0, 60.0)), red(), Paint::None, 0.0);
        let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
        let d = doc_with(200.0, 100.0, vec![group]);
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let case = format!("{fill_rule:?}, clipping={clipping}");
            assert_eq!(!fills(&ops).is_empty(), written, "{case}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), written && !clipping, "{case}: {warnings:?}");
        }
    }
}

/// A blue path on the region, with a fill and a stroke, clips a red rectangle. The path is written
/// either way. Without clips, the note about clipping masks is given only when the rectangle is
/// written too.
#[test]
fn a_painted_clip_on_the_region_gives_the_clipping_note_only_with_clipped_art() {
    for (left, written) in [(30.0, true), (220.0, false)] {
        let clip = path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), blue(), blue(), 2.0);
        let member = path(shapes::rectangle(Rect::new(left, 10.0, left + 60.0, 60.0)), red(), Paint::None, 0.0);
        let d = doc_with(200.0, 100.0, vec![Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true })]);
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let fills = fills(&ops);
            assert!(fills.iter().any(|(_, rgb)| *rgb == [0, 0, 255]), "the clipping path's fill, from {left}, clipping={clipping}: {ops:?}");
            assert_eq!(fills.iter().any(|(_, rgb)| *rgb == [255, 0, 0]), written, "from {left}, clipping={clipping}: {ops:?}");
            let noted = warnings.iter().any(|w| w.contains("clipping masks"));
            assert_eq!(noted, written && !clipping, "from {left}, clipping={clipping}: {warnings:?}");
        }
    }
}

/// EMF reports the stroke lobes baked into the clipping path of a clip group only when it writes art
/// inside that path. Unpainted area type whose frame is off the region and whose glyphs reach onto it
/// clips a rectangle on the region, or one off it. A brushed path off the region, whose nib stops
/// short of it, clips a rectangle that crosses the region and is left out.
#[test]
fn a_clip_group_off_the_region_reports_baked_lobes_only_when_it_writes_clipped_art() {
    let mut t = TextObject::point(Point::new(10.0, 50.0), "Plan A", CharStyle { size: 20.0, fill: Paint::None, ..CharStyle::default() });
    t.xf = Affine::IDENTITY;
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(210.0, 10.0, 300.0, 60.0)) };
    t.para.left_indent = -60.0;
    t.cached_bounds = None;
    let text = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
    let mut brushed = path(shapes::rectangle(Rect::new(-35.0, 40.0, -15.0, 60.0)), blue(), red(), 1.0);
    brushed.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
    let cases = [
        ("type over the rectangle", &text, Rect::new(150.0, 10.0, 290.0, 60.0), true),
        ("type beside the rectangle", &text, Rect::new(220.0, 10.0, 290.0, 60.0), false),
        ("a brushed path", &brushed, Rect::new(-35.0, 40.0, 150.0, 60.0), false),
    ];
    for (what, clip, member, written) in cases {
        for baked in [true, false] {
            let mut clip = clip.clone();
            clip.extras_mut().baked_stroke_lobes = baked;
            let member = path(shapes::rectangle(member), red(), Paint::None, 0.0);
            let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(member)], clip: true });
            let d = doc_with(200.0, 100.0, vec![group]);
            let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
            assert_eq!(!fills(&ops).is_empty(), written, "{what}: {ops:?}");
            let out = export_regions_with(&d, &[d.artboards[0].rect], Kind::Emf, |_| None, write_region).unwrap().remove(0);
            let reported = out.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES);
            assert_eq!(reported, baked && written, "{what}, baked={baked}: {:?}", out.warnings);
        }
    }
}

/// Area type whose glyphs are outside the region is written when its brush art reaches the region,
/// both alone and as a symbol's art. Where the nib stops short of the region it is left out, without
/// the note that type is written as outlines.
#[test]
fn area_type_whose_brush_art_reaches_the_region_is_written() {
    let mut d = Document::new(200.0, 100.0);
    let mut lib = vectorcraft_brush::library(&d);
    let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
        panic!("the 3 pt. Round brush")
    };
    c.size = 40.0;
    vectorcraft_brush::store(&mut d, &lib);
    let style = CharStyle { size: 20.0, ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(10.0, 50.0), "Plan A", style);
    t.xf = Affine::IDENTITY;
    t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(260.0, 10.0, 350.0, 60.0)) };
    t.para.left_indent = -50.0;
    t.cached_bounds = None;
    let mut n = Node::new(NodeId(0), NodeKind::Text(Box::new(t)));
    n.appearance = Appearance::basic(Paint::None, red(), 1.0).into();
    add(&mut d, n);
    let id = d.layers[0].children().unwrap()[0].id;
    for (left, brushed, written) in [(260.0, true, true), (260.0, false, false), (272.0, true, false)] {
        let n = d.node_mut(id).unwrap();
        n.appearance.stroke_mut().unwrap().brush = brushed.then(|| "3 pt. Round".into());
        if let NodeKind::Text(t) = &mut n.kind {
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(left, 10.0, 350.0, 60.0)) };
            t.cached_bounds = None;
        }
        for what in ["type", "symbol"] {
            let mut d = d.clone();
            if what == "symbol" {
                let art = d.remove(id).unwrap();
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Type".into(), art });
                add(&mut d, Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Type".into(), xf: Affine::IDENTITY }));
            }
            for clipping in [true, false] {
                let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
                let case = format!("{what} at {left}, brushed={brushed}, clipping={clipping}");
                assert_eq!(!fills(&ops).is_empty(), written, "{case}: {ops:?}");
                assert_eq!(warnings.iter().any(|w| w.contains("type is written as outlines")), written, "{case}: {warnings:?}");
            }
        }
    }
}

/// A path left of the region whose 20 pt round nib paints 10 pt either side of its 1 pt red stroke,
/// onto the region, is written as that brush art, with clips (EMF) and without: alone, in a group,
/// as a compound path and as a symbol's art. So is a path 40 pt left of the region whose nib is
/// 100 pt wide, alone and as a symbol's art. Its blue fill, which is off the region, is left out. So
/// is the whole path without its brush, and where the nib stops short of the region. As the clipping
/// path of a clip group or layer it is written the same way, without the art it clips, which shows
/// inside it alone, off the region. An image with that stroke, which paints no brush art on it, is
/// left out. An object left out gives no note about its blending mode.
#[test]
fn a_path_whose_brush_art_reaches_the_region_is_written() {
    let cases = [
        ("path", -7.0, true, true),
        ("group", -7.0, true, true),
        ("compound path", -7.0, true, true),
        ("symbol", -7.0, true, true),
        ("clip group", -7.0, true, true),
        ("clip layer", -7.0, true, true),
        ("wide path", -40.0, true, true),
        ("wide symbol", -40.0, true, true),
        ("unbrushed path", -7.0, false, false),
        ("short path", -15.0, true, false),
        ("short group", -15.0, true, false),
        ("short symbol", -15.0, true, false),
        ("short instance", -15.0, true, false),
        ("short clip group", -15.0, true, false),
        ("short clip layer", -15.0, true, false),
        ("image", -7.0, true, false),
        ("distorted image", -7.0, true, false),
    ];
    for (what, right, brushed, written) in cases {
        let mut d = Document::new(200.0, 100.0);
        let mut lib = vectorcraft_brush::library(&d);
        let Some(vectorcraft_brush::BrushKind::Calligraphic(c)) = lib.iter_mut().find(|b| b.name == "3 pt. Round").map(|b| &mut b.kind) else {
            panic!("the 3 pt. Round brush")
        };
        c.size = if what.starts_with("wide") { 100.0 } else { 20.0 };
        vectorcraft_brush::store(&mut d, &lib);
        let mut n = path(shapes::rectangle(Rect::new(right - 20.0, 40.0, right, 60.0)), blue(), red(), 1.0);
        n.blend = vectorcraft_color::BlendMode::Multiply;
        if brushed {
            n.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
        }
        let n = match what {
            "group" | "short group" => {
                let blend = n.blend;
                let mut g = Node::group(NodeId(0), vec![Arc::new(n)]);
                g.blend = blend;
                g
            }
            "compound path" => {
                let (blend, appearance) = (n.blend, n.appearance.clone());
                let rule = craft_geom::FillRule::NonZero;
                let mut c = Node::new(NodeId(0), NodeKind::Compound { children: vec![Arc::new(n)], rule });
                (c.blend, c.appearance) = (blend, appearance);
                c
            }
            "symbol" | "wide symbol" | "short symbol" => {
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
                Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY })
            }
            // The instance blends, and its art does not.
            "short instance" => {
                let blend = std::mem::take(&mut n.blend);
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Nib".into(), art: Arc::new(n) });
                let mut i = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Nib".into(), xf: Affine::IDENTITY });
                i.blend = blend;
                i
            }
            // The path clips a green rectangle that crosses the region.
            "clip group" | "short clip group" | "clip layer" | "short clip layer" => {
                let green = Paint::solid(Color::rgb(0.0, 1.0, 0.0));
                let member = path(shapes::rectangle(Rect::new(right - 20.0, 40.0, 150.0, 60.0)), green, Paint::None, 0.0);
                if what.ends_with("layer") {
                    // The layer clips by the path, and the rectangle goes above it.
                    add(&mut d, n);
                    clip_first_layer(&mut d);
                    member
                } else {
                    Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(n), Arc::new(member)], clip: true })
                }
            }
            // An image with the path's fill and stroke, which paint nothing on it.
            "image" | "distorted image" => {
                let xf = Affine::translate((right - 20.0, 40.0)) * Affine::scale(5.0);
                let mut im = image_node(&mut d, png(4, 4, [0, 0, 255, 255]), 4, 4, xf);
                if what == "distorted image" {
                    let q = [(right - 18.0, 40.0), (right - 2.0, 40.0), (right, 60.0), (right - 20.0, 60.0)].map(|(x, y)| Point::new(x, y));
                    im.set_image_corners(q).unwrap();
                }
                (im.blend, im.appearance) = (n.blend, n.appearance.clone());
                im
            }
            _ => n,
        };
        add(&mut d, n);
        let is_image = |op: &crate::scene::Op| matches!(op, crate::scene::Op::Image { .. });
        if what.ends_with("image") {
            let (ops, _) = crate::scene::Scene::new(&d, Rect::new(-50.0, 0.0, 200.0, 100.0), false).run();
            assert!(ops.iter().any(is_image), "{what}, in a region that holds it: {ops:?}");
        }
        for clipping in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let fills = fills(&ops);
            assert!(!ops.iter().any(is_image), "{what}, clipping={clipping}: {ops:?}");
            assert_eq!(!fills.is_empty(), written, "{what}, clipping={clipping}: {ops:?}");
            assert!(fills.iter().all(|(_, rgb)| *rgb == [255, 0, 0]), "{what}, clipping={clipping}: {fills:?}");
            assert!(!ops.iter().any(|op| matches!(op, crate::scene::Op::Stroke { .. })), "{what}, clipping={clipping}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("blending modes")), written, "{what}, clipping={clipping}: {warnings:?}");
            // No clipped art is written, so nothing is written unclipped.
            assert!(!warnings.iter().any(|w| w.contains("clipping masks")), "{what}, clipping={clipping}: {warnings:?}");
        }
    }
}

/// An open path that Document Setup leaves unfilled is listed as an unpainted path when nothing else
/// paints it. Left of the region it is left out, even where the brush of a stroke at 0% opacity has
/// room to reach the region.
#[test]
fn an_unpainted_open_path_whose_clear_brush_could_reach_the_region_is_left_out() {
    let open = PathData::from_bezpath(&craft_geom::BezPath::from_svg("M-27 40 L-7 40 L-7 60").unwrap());
    let mut n = path(open, blue(), red(), 1.0);
    let stroke = n.appearance.stroke_mut().unwrap();
    (stroke.brush, stroke.opacity) = (Some("3 pt. Round".into()), 0.0);
    let mut d = Document::new(200.0, 100.0);
    d.setup.dont_fill_open_paths = true;
    add(&mut d, n);
    for (region, listed) in [(Rect::new(-50.0, 0.0, 200.0, 100.0), 1), (d.artboards[0].rect, 0)] {
        let art = painted_layers(&d, region).unwrap();
        let unpainted = art.layers.iter().flat_map(|(_, painted)| painted).filter(|p| matches!(p, Painted::Nothing { .. })).count();
        assert_eq!(unpainted, listed, "{region:?}: {:?}", art.layers);
    }
}

/// Type in a clip group whose clipping path is off the region shows nothing on it, so a format
/// without clipping leaves it out too, even when a miter spike would reach the region without the clip.
#[test]
fn clipped_type_whose_clip_is_off_the_region_is_not_written() {
    for (clip, symbol) in [(false, false), (true, false), (false, true), (true, true)] {
        let style = CharStyle { fill: red(), stroke: blue(), stroke_width: 8.0, stroke_miter_limit: 10.0, ..CharStyle::default() };
        let t = vectorcraft_text::test_fonts::wedge_type(Point::new(-85.0, 60.0), style).unwrap();
        let square = path(shapes::rectangle(Rect::new(-90.0, 0.0, -20.0, 90.0)), Paint::None, Paint::None, 0.0);
        let children = vec![Arc::new(square), Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t))))];
        let mut n = Node::new(NodeId(0), NodeKind::Group { children, clip });
        let mut d = Document::new(100.0, 100.0);
        if symbol {
            d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Wedge".into(), art: Arc::new(n) });
            n = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Wedge".into(), xf: Affine::IDENTITY });
        }
        add(&mut d, n);
        let art = painted_layers(&d, d.artboards[0].rect).unwrap();
        let written = art.layers.iter().any(|(_, painted)| !painted.is_empty());
        assert_eq!(written, !clip, "clip: {clip}, symbol: {symbol}: {:?}", art.layers);
    }
}

/// Ruby (furigana) is written with its base text, as the canvas draws it: one more `MoveToEx`
/// per contour of the reading's glyphs in EMF, more polygons in WMF.
#[test]
fn ruby_is_written_with_its_type() {
    let typed = |ruby: bool| {
        let mut t = TextObject::point(Point::new(10.0, 60.0), "AB", CharStyle { size: 30.0, fill: red(), ..CharStyle::default() });
        if ruby {
            t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 2, "xyz")];
        }
        t
    };
    let contours = |gs: &[vectorcraft_text::PositionedGlyph]| {
        gs.iter().flat_map(|g| g.outline.elements()).filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count()
    };
    let lay = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &typed(true));
    let reading = contours(&lay.ruby);
    assert!(reading >= 3, "the reading has ink: {reading}");
    let doc = |ruby: bool| doc_with(100.0, 100.0, vec![Node::new(NodeId(0), NodeKind::Text(Box::new(typed(ruby))))]);
    let moves = |d: &Document| count(&kinds(&emf_records(&emf(d).bytes)), 27 /* EMR_MOVETOEX */);
    // test-lint: allow mirror the difference is counted in the type's own layout, not in the file
    assert_eq!(moves(&doc(true)), moves(&doc(false)) + reading, "the reading's contours are written");
    assert!(wmf(&doc(true)).bytes.len() > wmf(&doc(false)).bytes.len(), "WMF writes the reading too");
}

#[test]
fn wmf_placeable_header_checksum_and_record_sizes() {
    let d = doc_with(72.0, 144.0, vec![path(shapes::ellipse(Rect::new(10.0, 10.0, 60.0, 40.0)), red(), blue(), 1.0)]);
    let out = wmf(&d);
    let b = &out.bytes;
    assert_eq!(sniff(b), Some(Kind::Wmf));
    assert_eq!(u32_at(b, 0), 0x9AC6_CDD7);
    // The box in logical units at 1440 an inch: 1 × 2 inches.
    assert_eq!([u16_at(b, 6), u16_at(b, 8), u16_at(b, 10), u16_at(b, 12)], [0, 0, 1440, 2880]);
    assert_eq!(u16_at(b, 14), 1440);
    let xor = (0..10).fold(0u16, |a, i| a ^ u16_at(b, 2 * i));
    assert_eq!(u16_at(b, 20), xor, "the checksum");
    // The WMF header: a memory metafile of 9 words, its size in words, the largest record.
    assert_eq!([u16_at(b, 22), u16_at(b, 24), u16_at(b, 26)], [1, 9, 0x0300]);
    assert_eq!(u32_at(b, 28) as usize * 2, b.len() - 22);
    let recs = wmf_records(b);
    let largest = recs.iter().map(|r| r.1.len() / 2).max().unwrap();
    assert_eq!(u32_at(b, 34) as usize, largest, "MaxRecord");
    assert_eq!(recs.last().map(|r| (r.0, r.1.len())), Some((0, 6)), "META_EOF ends the file");
    // Objects: the null pen and brush, the brush, the pen.
    assert_eq!(u16_at(b, 32), 4);
    // The curve is flattened into a polygon, its outline a polygon drawn with the null brush.
    let poly = recs.iter().find(|r| r.0 == 0x0538).unwrap().1;
    assert_eq!(u16_at(poly, 6), 1);
    assert!(u16_at(poly, 8) > 16, "many points");
    assert!(recs.iter().any(|r| r.0 == 0x0324));
    assert!(out.warnings.is_empty(), "{:?}", out.warnings);
}

#[test]
fn wmf_sizes_fit_sixteen_bits() {
    let ordinary = wmf(&doc_with(612.0, 792.0, Vec::new())).bytes;
    assert_eq!(u16_at(&ordinary, 14), 1440);
    let d = doc_with(3000.0, 1000.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 3000.0, 1000.0)), red(), Paint::None, 0.0)]);
    let b = wmf(&d).bytes;
    let inch = u16_at(&b, 14);
    assert!(inch < 1440 && f64::from(inch) * 3000.0 / 72.0 <= 32767.0);
    assert!(u16_at(&b, 10) <= 32767);
}

#[test]
fn wmf_reports_what_it_leaves_out() {
    let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut clip = path(shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), Paint::None, Paint::None, 0.0);
    if let NodeKind::Path { clipping, .. } = &mut clip.kind {
        *clipping = true;
    }
    let inside = path(shapes::rectangle(Rect::new(5.0, 5.0, 40.0, 40.0)), g, Paint::None, 0.0);
    let group = Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(inside)], clip: true });
    let mut d = doc_with(100.0, 100.0, vec![group]);
    let img = image_node(&mut d, png(2, 2, [0, 0, 0, 10]), 2, 2, Affine::translate((50.0, 50.0)) * Affine::rotate(0.5));
    add(&mut d, img);
    let w = wmf(&d).warnings.join("\n");
    for what in ["clipping masks", "gradients", "transparency", "rotate"] {
        assert!(w.contains(what), "{what}: {w}");
    }
    // EMF keeps all of it.
    let e = emf(&d).warnings;
    assert!(e.is_empty(), "{e:?}");
}

#[test]
fn hidden_and_offboard_art_is_left_out() {
    let mut hidden = path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), red(), Paint::None, 0.0);
    hidden.visible = false;
    let away = path(shapes::rectangle(Rect::new(500.0, 500.0, 510.0, 510.0)), red(), Paint::None, 0.0);
    let d = doc_with(100.0, 100.0, vec![hidden, away]);
    let k = kinds(&emf_records(&emf(&d).bytes));
    assert!(!k.contains(&62) && !k.contains(&39));
    assert!(export(&d, Rect::new(0.0, 0.0, 0.0, 10.0), Kind::Emf).is_err(), "an empty region");
}

/// Objects, groups, layers, images, fills and strokes at 0% opacity draw nothing: they are left
/// out, not written opaque over the red square below them, and without a warning.
#[test]
fn art_at_no_opacity_is_left_out() {
    let blue_square = || path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), blue(), blue(), 2.0);
    let mut faded = blue_square();
    faded.opacity = 0.0;
    faded.blend = vectorcraft_color::BlendMode::Multiply;
    let mut group = Node::group(NodeId(0), vec![Arc::new(blue_square())]);
    group.opacity = 0.0;
    let mut clear_items = blue_square();
    clear_items.appearance.fill_mut().unwrap().opacity = 0.0;
    clear_items.appearance.stroke_mut().unwrap().opacity = 0.0;
    let shown = path(shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), red(), Paint::None, 0.0);
    let mut d = doc_with(100.0, 100.0, vec![shown, faded, group, clear_items]);
    let mut image = image_node(&mut d, png(4, 4, [10, 20, 30, 255]), 4, 4, Affine::translate((20.0, 20.0)));
    image.opacity = 0.0;
    add(&mut d, image);
    let layer = d.add_layer(Some("Clear"));
    let mut on_layer = blue_square();
    on_layer.id = d.alloc_id();
    d.insert(Some(layer), 0, on_layer).unwrap();
    d.node_mut(layer).unwrap().opacity = 0.0;

    let region = d.artboards[0].rect;
    for clips in [true, false] {
        let (ops, warnings) = crate::scene::Scene::new(&d, region, clips).run();
        let colors: Vec<[u8; 3]> = fills(&ops).into_iter().map(|(_, rgb)| rgb).collect();
        assert_eq!(colors, [[255, 0, 0]], "clips: {clips}");
        assert!(!ops.iter().any(|op| matches!(op, crate::scene::Op::Stroke { .. } | crate::scene::Op::Image { .. })), "clips: {clips}");
        assert!(warnings.is_empty(), "clips: {clips}: {warnings:?}");
    }
    for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
        let out = export(&d, region, kind).unwrap();
        assert!(out.warnings.is_empty(), "{kind:?}: {:?}", out.warnings);
    }
    // The art CMX files are written from.
    let art = painted_layers(&d, region).unwrap();
    assert_eq!(art.layers.iter().map(|(_, painted)| painted.len()).collect::<Vec<_>>(), [1, 0]);
    assert!(!art.images && art.warnings.is_empty(), "{:?}", art.warnings);
}

/// The art tells of a group when paths of it are written: also when only its brush art reaches the
/// region, and not when it is the unpainted clipping path of a clip group, or when the clipping path
/// around it encloses no area.
#[test]
fn the_painted_layers_tell_of_a_group_whose_paths_are_written() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    const RECT: Rect = Rect::new(20.0, 20.0, 80.0, 80.0);
    let square = |fill: Paint| path(shapes::rectangle(RECT), fill, Paint::None, 0.0);
    let line = |points: [(f64, f64); 3]| {
        let mut p = craft_geom::BezPath::new();
        p.move_to(points[0]);
        p.line_to(points[1]);
        p.line_to(points[2]);
        PathData::from_bezpath(&p)
    };
    // Ids of their own, since the walk finds a group by its id.
    let ids = std::cell::Cell::new(100);
    let group = |children: Vec<Node>, clip: bool| {
        let with_id = |mut n: Node| {
            if n.id == NodeId(0) {
                ids.set(ids.get() + 1);
                n.id = NodeId(ids.get());
            }
            Arc::new(n)
        };
        let group = Node::new(NodeId(0), NodeKind::Group { children: children.into_iter().map(with_id).collect(), clip });
        Arc::unwrap_or_clone(with_id(group))
    };
    let mut brushed = path(line([(-7.0, 20.0), (-7.0, 50.0), (-7.0, 80.0)]), Paint::None, red(), 1.0);
    let mut look = Appearance::basic(Paint::None, red(), 1.0);
    look.stroke_mut().unwrap().brush = Some("Dots".into());
    brushed.appearance = look.into();
    let mut unpainted = group(vec![square(Paint::None), square(Paint::None)], false);
    unpainted.extras_mut().clip_intersect = true;
    let clip_by = |middle: f64| path(line([(10.0, 40.0), (50.0, middle), (90.0, 60.0)]), Paint::None, Paint::None, 0.0);
    let art = path(shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), red(), Paint::None, 0.0);
    for (what, node, written, told) in [
        ("a group", group(vec![square(red())], false), true, true),
        ("a path", square(red()), true, false),
        ("brush art of a path left of the region", group(vec![brushed], false), true, true),
        ("a group as the clipping path", group(vec![unpainted, square(red())], true), true, false),
        ("a group in a bent clipping path", group(vec![clip_by(80.0), group(vec![square(red())], false)], true), true, true),
        ("a group in a straight clipping path", group(vec![clip_by(50.0), group(vec![square(red())], false)], true), false, false),
    ] {
        let mut d = doc_with(100.0, 100.0, vec![node]);
        store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: art.clone(), ..Default::default() }) }]);
        let art = painted_layers(&d, d.artboards[0].rect).unwrap();
        assert_eq!(art.layers.iter().any(|(_, painted)| !painted.is_empty()), written, "{what}: {:?}", art.layers);
        assert_eq!(art.groups, told, "{what}");
    }
}

/// A brushed stroke without a paint writes no brush art, on a path and on type, and the blending
/// mode of a fill or stroke without a paint gives no warning. With a paint the art is written.
#[test]
fn a_brushed_stroke_without_a_paint_writes_no_brush_art() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Scatter, store};
    const GREEN: [u8; 3] = [0, 255, 0];
    let art = || path(shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Paint::solid(Color::rgb8(0, 255, 0)), Paint::None, 0.0);
    let brushes = [
        ("Scatter", BrushKind::Scatter(Scatter { art: art(), ..Default::default() })),
        ("Art", BrushKind::Art(ArtBrush { art: art(), colorization: vectorcraft_brush::Colorization::None, ..Default::default() })),
    ];
    // Both objects have a blue fill: the path's own, below, and the character's.
    let square = path(shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), blue(), Paint::None, 0.0);
    let style = CharStyle { size: 60.0, fill: blue(), ..CharStyle::default() };
    let letter = Node::new(NodeId(0), NodeKind::Text(Box::new(TextObject::point(Point::new(20.0, 80.0), "H", style))));
    for (brush, kind) in brushes {
        for (object, node, fill) in [("path", &square, blue()), ("type", &letter, Paint::None)] {
            for painted in [false, true] {
                let mut look = Appearance::basic(fill.clone(), if painted { red() } else { Paint::None }, 2.0);
                if fill.is_none() {
                    look.fill_mut().unwrap().blend = vectorcraft_color::BlendMode::Multiply;
                }
                let stroke = look.stroke_mut().unwrap();
                stroke.brush = Some(brush.into());
                stroke.blend = vectorcraft_color::BlendMode::Multiply;
                let mut n = node.clone();
                n.appearance = look.into();
                let mut d = doc_with(100.0, 100.0, vec![n]);
                store(&mut d, &[Brush { name: brush.into(), kind: kind.clone() }]);
                for clips in [true, false] {
                    let name = format!("{brush} brush, {object}, painted: {painted}, clips: {clips}");
                    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
                    let fills = fills(&ops);
                    assert!(fills.iter().any(|(_, rgb)| *rgb == [0, 0, 255]), "{name}: {fills:?}");
                    assert_eq!(fills.iter().any(|(_, rgb)| *rgb == GREEN), painted, "{name}: {fills:?}");
                    assert_eq!(warnings.iter().any(|w| w.contains("blending modes")), painted, "{name}: {warnings:?}");
                }
            }
        }
    }
}

/// A gradient written as one colour is left out when every stop is at 0% opacity, as a fill and as
/// a stroke; with one stop above that it is written.
#[test]
fn a_flat_gradient_with_only_clear_stops_is_left_out() {
    use vectorcraft_color::{GradientKind, GradientStop};
    for (kind, clips) in [(GradientKind::Linear, false), (GradientKind::Freeform, false), (GradientKind::Contour, true)] {
        for last in [0.0, 1.0] {
            let stop = |offset, opacity| GradientStop { opacity, ..GradientStop::new(offset, Color::rgb8(255, 0, 0)) };
            let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(kind, vec![stop(0.0, 0.0), stop(1.0, last)]))));
            let filled = path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 30.0)), paint.clone(), Paint::None, 0.0);
            let stroked = path(shapes::line(Point::new(10.0, 50.0), Point::new(60.0, 50.0)), Paint::None, paint, 4.0);
            for n in [filled, stroked] {
                let d = doc_with(100.0, 100.0, vec![n]);
                let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
                let drawn = ops.iter().filter(|op| matches!(op, crate::scene::Op::Fill { .. } | crate::scene::Op::Stroke { .. })).count();
                assert_eq!(drawn, usize::from(last > 0.0), "{kind:?}, last stop {last}: {ops:?}");
                assert_eq!(warnings.is_empty(), last == 0.0, "{kind:?}, last stop {last}: {warnings:?}");
            }
        }
    }
}

/// A blending mode, clipping mask or raster effect is reported only for art that was written: not
/// for fills, strokes and gradients that are all at 0% opacity, nor for a group that holds only
/// such art. A gradient with only clear stops is left out with clipping too, not written as an image.
#[test]
fn the_look_of_art_that_is_left_out_gives_no_warning() {
    use vectorcraft_color::{BlendMode, GradientKind, GradientStop};
    let square = |fill, stroke| path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), fill, stroke, 4.0);
    let solids = |opacity| {
        let mut n = square(red(), blue());
        n.appearance.fill_mut().unwrap().opacity = opacity;
        n.appearance.stroke_mut().unwrap().opacity = opacity;
        n
    };
    let gradients = |last| {
        let stop = |offset, opacity| GradientStop { opacity, ..GradientStop::new(offset, Color::rgb8(255, 0, 0)) };
        let gradient = Gradient::new(GradientKind::Linear, vec![stop(0.0, 0.0), stop(1.0, last)]);
        let paint = Paint::Gradient(Box::new(GradientPaint::new(gradient)));
        square(paint.clone(), paint)
    };
    let multiplied = |mut n: Node| {
        n.blend = BlendMode::Multiply;
        n
    };
    let multiplied_items = |mut n: Node| {
        n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        n.appearance.stroke_mut().unwrap().blend = BlendMode::Multiply;
        n
    };
    let grouped = |n: Node| {
        let clip = square(Paint::None, Paint::None);
        multiplied(Node::new(NodeId(0), NodeKind::Group { children: vec![Arc::new(clip), Arc::new(n)], clip: true }))
    };
    for clips in [true, false] {
        for opacity in [0.0, 1.0] {
            let cases = [
                ("object", multiplied(solids(opacity))),
                ("object with gradients", multiplied(gradients(opacity))),
                ("gradient fill and stroke", multiplied_items(gradients(opacity))),
                ("clipping group", grouped(solids(opacity))),
            ];
            for (name, n) in cases {
                let what = format!("{name}, opacity {opacity}, clips {clips}");
                let d = doc_with(100.0, 100.0, vec![n]);
                let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
                if opacity > 0.0 {
                    assert!(warnings.iter().any(|w| w.contains("blending modes")), "{what}: {warnings:?}");
                    assert_eq!(warnings.iter().any(|w| w.contains("clipping masks")), name == "clipping group" && !clips, "{what}: {warnings:?}");
                } else {
                    assert!(!ops.iter().any(|op| matches!(op, crate::scene::Op::Image { .. })), "{what}: {ops:?}");
                    assert!(warnings.is_empty(), "{what}: {warnings:?}");
                }
            }
        }
        // The stroke is written; only the blurred fill is clear.
        for opacity in [0.0, 1.0] {
            let mut n = square(red(), blue());
            let fill = n.appearance.fill_mut().unwrap();
            fill.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
            fill.opacity = opacity;
            let d = doc_with(100.0, 100.0, vec![n]);
            let (_, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
            assert_eq!(warnings.iter().any(|w| w.contains("raster effects")), opacity > 0.0, "clips {clips}, fill opacity {opacity}: {warnings:?}");
        }
    }
}

/// The art of a brush is written under a gradient with only clear stops, so the blur of its stroke
/// is reported. A stroke with no brush, or with one that draws with the stroke's paint, is clear,
/// and so is one on a path too short for the brush's first copy.
#[test]
fn the_blur_of_brush_art_under_a_clear_gradient_gives_a_warning() {
    use vectorcraft_color::{GradientKind, GradientStop};
    let clear = |offset| GradientStop { opacity: 0.0, ..GradientStop::new(offset, Color::rgb8(255, 0, 0)) };
    let paint = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]))));
    for (brush, side, art) in [(Some("Leaves"), 60.0, true), (Some("Leaves"), 1.0, false), (Some("3 pt. Round"), 60.0, false), (None, 60.0, false)] {
        let mut n = path(shapes::rectangle(Rect::new(20.0, 20.0, 20.0 + side, 20.0 + side)), red(), paint.clone(), 1.0);
        let stroke = n.appearance.stroke_mut().unwrap();
        stroke.brush = brush.map(Into::into);
        stroke.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: Default::default(), visible: true });
        let d = doc_with(100.0, 100.0, vec![n]);
        for clips in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
            assert_eq!(fills(&ops).len() > 1, art, "{brush:?}, side {side}, clips {clips}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("raster effects")), art, "{brush:?}, side {side}, clips {clips}: {warnings:?}");
        }
    }
}

/// The shadow of a group can reach the artboard from art on both sides of it, so it is reported
/// though the art is off the page. The shadow of art that draws nothing isn't: objects or fills at
/// 0% opacity, and groups of such objects.
#[test]
fn the_shadow_of_art_off_the_page_gives_a_warning() {
    for (object, fill, nested) in [(1.0, 1.0, false), (0.0, 1.0, false), (1.0, 0.0, false), (1.0, 1.0, true), (1.0, 0.0, true)] {
        let what = format!("object {object}, fill {fill}, nested {nested}");
        let square = |x: f64| {
            let mut n = path(shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None, 0.0);
            n.opacity = object;
            n.appearance.fill_mut().unwrap().opacity = fill;
            Arc::new(if nested { Node::group(NodeId(0), vec![Arc::new(n)]) } else { n })
        };
        let mut group = Node::group(NodeId(0), vec![square(-35.0), square(105.0)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        let d = doc_with(100.0, 100.0, vec![group]);
        for clips in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
            assert!(fills(&ops).is_empty(), "{what}, clips {clips}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("raster effects")), object * fill > 0.0, "{what}, clips {clips}: {warnings:?}");
        }
    }
}

/// Images just off both sides of the page, whose brushed strokes leave them room to reach it though
/// no brush art is painted on an image, are left out as art farther off is: the shadow of their group
/// is reported, unless they are at 0% opacity.
#[test]
fn the_shadow_of_images_near_the_page_gives_a_warning() {
    for opacity in [0.0, 1.0] {
        let mut d = Document::new(100.0, 100.0);
        let sides = [-27.0, 107.0].map(|x| {
            let mut im = image_node(&mut d, png(4, 4, [0, 0, 255, 255]), 4, 4, Affine::translate((x, 40.0)) * Affine::scale(5.0));
            im.appearance = Appearance::basic(Paint::None, red(), 1.0).into();
            im.appearance.stroke_mut().unwrap().brush = Some("3 pt. Round".into());
            im.opacity = opacity;
            Arc::new(im)
        });
        let mut group = Node::group(NodeId(0), sides.to_vec());
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        add(&mut d, group);
        for clips in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
            assert!(!ops.iter().any(|op| matches!(op, crate::scene::Op::Image { .. })), "opacity {opacity}, clips {clips}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("raster effects")), opacity > 0.0, "opacity {opacity}, clips {clips}: {warnings:?}");
        }
    }
}

/// The shadow of a group of brushed paths is reported when they are close enough to the artboard for
/// their brush art to be tried, and none of it reaches it: the art of a round nib, and the fill of a
/// path too short for its brush's first copy. A clear fill on such a path draws nothing.
#[test]
fn the_shadow_of_brushed_art_off_the_page_gives_a_warning() {
    for (brush, side, fill, draws) in [("3 pt. Round", 30.0, 0.0, true), ("Leaves", 1.0, 1.0, true), ("Leaves", 1.0, 0.0, false)] {
        let what = format!("{brush}, side {side}, fill {fill}");
        let square = |x: f64| {
            let mut n = path(shapes::rectangle(Rect::new(x, 40.0, x + side, 40.0 + side)), red(), blue(), 1.0);
            n.appearance.fill_mut().unwrap().opacity = fill;
            n.appearance.stroke_mut().unwrap().brush = Some(brush.into());
            Arc::new(n)
        };
        let mut group = Node::group(NodeId(0), vec![square(-5.0 - side), square(105.0)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        let d = doc_with(100.0, 100.0, vec![group]);
        for clips in [true, false] {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
            assert!(fills(&ops).is_empty(), "{what}, clips {clips}: {ops:?}");
            assert_eq!(warnings.iter().any(|w| w.contains("raster effects")), draws, "{what}, clips {clips}: {warnings:?}");
        }
    }
}

/// The steps of a blend with hidden keys draw, so the shadow of such blends off the page is
/// reported.
#[test]
fn the_shadow_of_blend_steps_off_the_page_gives_a_warning() {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    for opacity in [0.0, 1.0] {
        let blend = |x: f64| {
            let mut key = path(shapes::rectangle(Rect::new(x, 20.0, x + 30.0, 80.0)), red(), Paint::None, 0.0);
            (key.visible, key.opacity) = (false, opacity);
            let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
            Arc::new(Node::new(NodeId(0), NodeKind::Blend { children: vec![Arc::new(key.clone()), Arc::new(key)], spec }))
        };
        let mut group = Node::group(NodeId(0), vec![blend(-35.0), blend(105.0)]);
        group.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: Default::default(), visible: true });
        let d = doc_with(100.0, 100.0, vec![group]);
        for clips in [true, false] {
            let (_, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
            assert_eq!(warnings.iter().any(|w| w.contains("raster effects")), opacity > 0.0, "keys at {opacity}, clips {clips}: {warnings:?}");
        }
    }
}

/// Three steps between a clipping group with a red member and a blue path with a green stroke.
fn group_to_path_blend() -> Document {
    use vectorcraft_doc::{BlendSpacing, BlendSpec};
    let left = shapes::rectangle(Rect::new(10.0, 10.0, 30.0, 30.0));
    let clip = path(left.clone(), Paint::None, Paint::None, 0.0);
    let mut window = Node::group(NodeId(0), vec![clip.into(), path(left, red(), Paint::None, 0.0).into()]);
    window.set_clips(true);
    let green = Paint::solid(Color::rgb8(0, 255, 0));
    let last = path(shapes::rectangle(Rect::new(150.0, 10.0, 170.0, 30.0)), blue(), green, 4.0);
    let spec = Box::new(BlendSpec { spacing: BlendSpacing::Steps(3), ..Default::default() });
    doc_with(200.0, 40.0, vec![Node::new(NodeId(0), NodeKind::Blend { children: vec![window.into(), last.into()], spec })])
}

/// The first step of a blend between a clipping group and a path is the clipping group with the
/// path's fill and stroke as its own: both are written, as those of the other steps and the path are.
#[test]
fn a_step_that_is_a_group_with_paint_of_its_own_is_painted() {
    let d = group_to_path_blend();
    for clips in [true, false] {
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
        let blue = fills(&ops).iter().filter(|(_, rgb)| *rgb == [0, 0, 255]).count();
        assert_eq!(blue, 4, "three steps and the path, clips {clips}");
        let green = ops.iter().filter(|op| matches!(op, crate::scene::Op::Stroke { pen, .. } if pen.rgb == [0, 255, 0])).count();
        assert_eq!(green, 4, "three steps and the path, clips {clips}");
        assert!(!warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT), "{warnings:?}");
    }
}

/// When the budget for live art takes the steps but not the paint of the first, which is a group, the
/// file is written without that paint, with a warning.
#[test]
fn the_paint_of_a_step_past_the_budget_for_live_art_is_reported() {
    let d = group_to_path_blend();
    let reported = |limit: usize| {
        vectorcraft_doc::live::with_generation_budget(limit, || {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
            (fills(&ops).len(), warnings.iter().any(|w| w == vectorcraft_effects::GROUP_PAINT_LEFT_OUT))
        })
    };
    let (whole, warned) = reported(1000);
    assert!(!warned, "the blend and its paint fit");
    // One red member of the group and one of its step, and four blue fills.
    assert_eq!(whole, 6);
    assert!((1..1000).any(|limit| reported(limit) == (5, true)), "the steps fit, without the fill of the first");
}

/// PICT outlines the pen at write time and keeps only the trimmed band.
#[test]
fn pict_keeps_the_pen_for_a_trimmed_stroke() {
    use crate::scene::Op;
    use vectorcraft_effects::stroke::with_trim_inner_lobes;

    let center = Point::new(150.0, 150.0);
    let mut arc = craft_geom::BezPath::new();
    arc.move_to(center + (30.0, 0.0));
    kurbo::Arc::new(center, (30.0, 30.0), 0.0, 1.5 * std::f64::consts::PI, 0.0).to_cubic_beziers(0.01, |a, b, c| arc.curve_to(a, b, c));
    let d = doc_with(300.0, 300.0, vec![path(PathData::from_bezpath(&arc), Paint::None, red(), 150.0)]);
    let region = d.artboards[0].rect;
    with_trim_inner_lobes(true, || {
        let (pict, _) = scene_for(&d, region, Kind::Pict).run();
        let (wmf, _) = scene_for(&d, region, Kind::Wmf).run();
        assert!(matches!(pict.as_slice(), [Op::Stroke { .. }]), "{pict:?}");
        assert!(matches!(wmf.as_slice(), [Op::Fill { .. }]), "{wmf:?}");
    });

    let lobe = (174.0, 126.0);
    let band = (150.0, 210.0);
    for trim in [false, true] {
        let out = with_trim_inner_lobes(trim, || export(&d, region, Kind::Pict)).unwrap();
        let pic = pict_export::read(&out);
        assert_eq!(pict_export::painted(&pic, lobe), !trim);
        assert!(pict_export::painted(&pic, band));
    }
}

/// One metafile of `doc` over `region`, applying the live effects for this region alone: what
/// [`export`] did for each region before [`export_regions`] applied them once for all regions.
fn export_baking_each_region(doc: &Document, region: Rect, kind: Kind) -> Result<Output, String> {
    let r = region.abs();
    if ![r.x0, r.y0, r.x1, r.y1].iter().all(|v| v.is_finite()) || r.width() <= 0.0 || r.height() <= 0.0 {
        return Err("the export region is empty".into());
    }
    let layers = vectorcraft_effects::WrittenLayers { non_printing: true, tiles: kind == Kind::Emf, ..Default::default() };
    let baked = vectorcraft_effects::bake_document_placing_symbols(doc, kind == Kind::Emf, layers);
    let doc = baked.as_ref().unwrap_or(doc);
    let (ops, mut warnings) = crate::scene::Scene::new(doc, r, kind == Kind::Emf).run();
    let bytes = crate::encode::write(ops, r, kind, doc.info_title(), &mut warnings)?;
    Ok(Output { bytes, warnings, ..Output::default() })
}

/// The writer tells art it draws as it looks, a pattern written as its tiles included, from art
/// whose picture looks different.
#[test]
fn a_metafile_says_whether_it_changes_the_look_of_the_art() {
    let square = |fill: Paint| path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), fill, Paint::None, 0.0);
    let mut faint = square(red());
    faint.opacity = 0.5;
    let mut blended = square(red());
    blended.blend = vectorcraft_color::BlendMode::Multiply;
    let mut d = doc_with(100.0, 100.0, vec![square(pattern("dots"))]);
    d.patterns.push(point_tiles("dots", path(shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), red(), Paint::None, 0.0)));
    let tiled = emf(&d);
    assert!(!tiled.warnings.is_empty() && !tiled.changes_look, "{:?}", tiled.warnings);
    for (what, art, changes) in [("a plain fill", square(red()), false), ("50% opacity", faint, true), ("a blending mode", blended, true)] {
        let out = emf(&doc_with(100.0, 100.0, vec![art]));
        assert_eq!(out.changes_look, changes, "{what}: {:?}", out.warnings);
    }
    let mut d = doc_with(100.0, 100.0, vec![]);
    let image = image_node(&mut d, b"not a png".to_vec(), 10, 10, Affine::IDENTITY);
    add(&mut d, image);
    let out = emf(&d);
    assert!(out.changes_look, "an image left out: {:?}", out.warnings);
}

/// Type with an inline graphic keeps its look: the graphic is drawn with the type, and one whose
/// symbol is missing draws nothing anywhere.
#[test]
fn inline_graphics_of_type_keep_its_look() {
    for symbol in ["Dot", "Missing"] {
        let style = CharStyle { fill: red(), ..CharStyle::default() };
        let mut t = TextObject::point(Point::new(10.0, 50.0), "Hi", style.clone());
        t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new(symbol), style));
        let mut d = doc_with(100.0, 100.0, vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]);
        let dot = path(shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), blue(), Paint::None, 0.0);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Dot".into(), art: Arc::new(dot) });
        let out = emf(&d);
        assert!(!out.warnings.iter().any(|w| w.contains("inline graphics")), "{symbol}: {:?}", out.warnings);
        assert!(!out.changes_look, "{symbol}: {:?}", out.warnings);
    }
}

/// An image colored with a fill keeps its look, and neither the metafile nor the shapes of a CMX
/// file, which leave images out, say anything about it.
#[test]
fn an_image_colored_with_a_fill_keeps_its_look() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    let image = colored(image_node(&mut d, png(4, 4, [90, 90, 90, 255]), 4, 4, Affine::translate((20.0, 20.0))), red(), false);
    add(&mut d, image);
    let out = emf(&d);
    assert!(!out.changes_look && out.warnings.is_empty(), "{:?}", out.warnings);
    let shapes = painted_layers(&d, d.artboards[0].rect).unwrap();
    assert!(shapes.images && shapes.warnings.is_empty(), "{:?}", shapes.warnings);
}

/// `image` colored with the fill `paint`, its white pixels paper white when `opaque`.
fn colored(mut image: Node, paint: Paint, opaque: bool) -> Node {
    let mut extras = image.extras_mut();
    (extras.colorize, extras.colorize_opaque) = (Some(Box::new(paint)), opaque);
    drop(extras);
    image
}

/// A 4 × 1 PNG: black, mid gray, white, and black at half opacity.
fn grays_png() -> Vec<u8> {
    let pixels = [[0, 0, 0, 255], [127, 127, 127, 255], [255, 255, 255, 255], [0, 0, 0, 128]].concat();
    let img = craft_image_codecs::Image::from_raw(4, 1, craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, pixels).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default()).unwrap()
}

/// The pixels of each image that a `kind` file of `d` draws, in paint order.
fn image_pixels(d: &Document, kind: Kind) -> Vec<Vec<[u8; 4]>> {
    let (ops, _) = scene_for(d, d.artboards[0].rect, kind).run();
    let images = ops.iter().filter_map(|o| if let crate::scene::Op::Image { image, .. } = o { Some(image) } else { None });
    images.map(|i| i.rgba.as_chunks::<4>().0.to_vec()).collect()
}

/// Every format writes an image colored with a fill in that color: each pixel as opaque as it is
/// dark, or for an opaque one in the tint its darkness gives over paper white, with its own alpha.
/// The same image without the fill, or with another one, keeps its own pixels.
#[test]
fn an_image_colored_with_a_fill_is_written_in_that_color() {
    for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
        let mut d = doc_with(100.0, 100.0, vec![]);
        let plain = image_node(&mut d, grays_png(), 4, 1, Affine::translate((20.0, 20.0)));
        for n in [plain.clone(), colored(plain.clone(), red(), false), colored(plain.clone(), red(), true), colored(plain, blue(), false)] {
            add(&mut d, n);
        }
        let want = [
            vec![[0, 0, 0, 255], [127, 127, 127, 255], [255, 255, 255, 255], [0, 0, 0, 128]],
            vec![[255, 0, 0, 255], [255, 0, 0, 128], [255, 0, 0, 0], [255, 0, 0, 128]],
            vec![[255, 0, 0, 255], [255, 127, 127, 255], [255, 255, 255, 255], [255, 0, 0, 128]],
            vec![[0, 0, 255, 255], [0, 0, 255, 128], [0, 0, 255, 0], [0, 0, 255, 128]],
        ];
        assert_eq!(image_pixels(&d, kind), want, "{kind:?}");
    }
}

/// An image with an EXIF orientation is written with its pixels as stored, as the canvas draws it,
/// in its own colors as when a fill colors it.
#[test]
fn an_image_with_an_orientation_is_written_as_stored() {
    use image::ImageEncoder as _;
    // A little-endian EXIF block with one entry: Orientation 6, a quarter turn.
    let exif = [b"II".as_slice(), &[0x2a, 0, 8, 0, 0, 0, 1, 0], &[0x12, 1, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0], &[0; 4]].concat();
    let mut file = Vec::new();
    let mut enc = image::codecs::png::PngEncoder::new(&mut file);
    enc.set_exif_metadata(exif).unwrap();
    enc.write_image(&[[0, 0, 0, 255], [255, 255, 255, 255]].concat(), 2, 1, image::ExtendedColorType::Rgba8).unwrap();
    for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
        let mut d = doc_with(100.0, 100.0, vec![]);
        let plain = image_node(&mut d, file.clone(), 2, 1, Affine::translate((20.0, 20.0)));
        for n in [plain.clone(), colored(plain, red(), true)] {
            add(&mut d, n);
        }
        let (ops, _) = scene_for(&d, d.artboards[0].rect, kind).run();
        let images: Vec<_> = ops
            .iter()
            .filter_map(|o| match o {
                crate::scene::Op::Image { image, xf, .. } => Some((image.width, image.height, image.rgba.clone(), *xf)),
                _ => None,
            })
            .collect();
        let at = Affine::translate((20.0, 20.0));
        let own = [[0, 0, 0, 255], [255, 255, 255, 255]].concat();
        let tinted = [[255, 0, 0, 255], [255, 255, 255, 255]].concat();
        assert_eq!(images, [(2, 1, own, at), (2, 1, tinted, at)], "{kind:?}");
    }
}

/// An opaque image in a CMYK color is tinted in its inks before they are converted: its mid gray
/// has the color of a fill of about half of each ink.
#[test]
fn an_opaque_image_in_a_cmyk_color_tints_its_inks() {
    let half = 128.0 / 255.0;
    let tint = path(shapes::rectangle(Rect::new(50.0, 50.0, 60.0, 60.0)), Paint::solid(Color::cmyk(half, half, 0.0, 0.0)), Paint::None, 0.0);
    let mut d = doc_with(100.0, 100.0, vec![tint]);
    let image = image_node(&mut d, grays_png(), 4, 1, Affine::translate((20.0, 20.0)));
    add(&mut d, colored(image, Paint::solid(Color::cmyk(1.0, 1.0, 0.0, 0.0)), true));
    let (ops, _) = scene_for(&d, d.artboards[0].rect, Kind::Emf).run();
    let fill = ops.iter().find_map(|o| if let crate::scene::Op::Fill { rgb, .. } = o { Some(*rgb) } else { None }).expect("the fill");
    let pixels = image_pixels(&d, Kind::Emf);
    assert_eq!(pixels[0][1][..3], fill);
}

/// A distorted image colored with a fill is in that color, in the pieces an EMF file holds and in
/// the one image a WMF file does.
#[test]
fn a_distorted_image_colored_with_a_fill_is_written_in_that_color() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    let image = image_node(&mut d, png(4, 4, [0, 0, 0, 255]), 4, 4, Affine::scale(10.0));
    add(&mut d, colored(image, red(), false));
    let id = d.layers[0].children().unwrap()[0].id;
    let corners = [(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y));
    d.node_mut(id).unwrap().set_image_corners(corners).unwrap();
    let (emf, wmf) = (image_pixels(&d, Kind::Emf), image_pixels(&d, Kind::Wmf));
    assert!(emf.len() > 1 && wmf.len() == 1, "{} and {} images", emf.len(), wmf.len());
    let other = emf.iter().chain(&wmf).flatten().find(|p| **p != [255, 0, 0, 255]);
    assert_eq!(other, None);
}

/// A linked image that shows a full-color preview is written in the preview's colors, though it
/// keeps a fill for its file.
#[test]
fn a_color_preview_of_an_image_with_a_fill_keeps_its_colors() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    let image = image_node(&mut d, png(2, 2, [10, 120, 30, 255]), 2, 2, Affine::translate((20.0, 20.0)));
    for blob in d.images.values_mut() {
        blob.proxy = Some(blob.bytes.clone());
    }
    add(&mut d, colored(image, red(), false));
    assert_eq!(image_pixels(&d, Kind::Emf), [vec![[10, 120, 30, 255]; 4]]);
}

/// The darkness of an image that embeds an ICC profile is that of its pixels in sRGB: the mid gray
/// of a profile with a gamma of 1.8 is lighter there than its samples say.
#[test]
fn an_image_with_a_profile_and_a_fill_is_as_dark_as_it_is_in_srgb() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    let icc = vectorcraft_color::cms::icc_bytes(vectorcraft_color::cms::PROPHOTO_RGB).unwrap().to_vec();
    let img = Image::from_u8(1, 1, ChannelLayout::Rgb, vec![128; 3]).unwrap().with_icc(Some(icc));
    let bytes = craft_image_codecs::encode(&img, Format::Png, &EncodeOptions { embed_icc: true, ..Default::default() }).unwrap();
    let mut d = doc_with(100.0, 100.0, vec![]);
    let image = image_node(&mut d, bytes, 1, 1, Affine::translate((20.0, 20.0)));
    add(&mut d, colored(image, red(), false));
    let pixels = image_pixels(&d, Kind::Emf);
    // 128 / 255 to the power of 1.8 is 0.289 of the light, which sRGB holds as 146: 109 from white.
    let [r, g, b, a] = pixels[0][0];
    assert_eq!([r, g, b], [255, 0, 0]);
    assert!(a.abs_diff(109) <= 3, "{a}");
}

/// A gray ICC profile (version 2.1, display class, D50 white) whose tone curve is a straight line.
fn linear_gray_profile() -> Vec<u8> {
    let mut icc = vec![0u8; 192];
    icc[..4].copy_from_slice(&192u32.to_be_bytes());
    icc[8..12].copy_from_slice(&[2, 0x10, 0, 0]);
    icc[12..24].copy_from_slice(b"mntrGRAYXYZ ");
    icc[36..40].copy_from_slice(b"acsp");
    icc[128..132].copy_from_slice(&2u32.to_be_bytes());
    for (e, (sig, at, len)) in [(132, (b"kTRC", 156u32, 14u32)), (144, (b"wtpt", 172, 20))] {
        icc[e..e + 4].copy_from_slice(sig);
        icc[e + 4..e + 8].copy_from_slice(&at.to_be_bytes());
        icc[e + 8..e + 12].copy_from_slice(&len.to_be_bytes());
    }
    icc[156..160].copy_from_slice(b"curv");
    icc[164..168].copy_from_slice(&1u32.to_be_bytes());
    icc[168..170].copy_from_slice(&0x0100u16.to_be_bytes());
    icc[172..176].copy_from_slice(b"XYZ ");
    for (i, v) in [0x0000_F6D6u32, 0x0001_0000, 0x0000_D32D].into_iter().enumerate() {
        icc[68 + i * 4..72 + i * 4].copy_from_slice(&v.to_be_bytes());
        icc[180 + i * 4..184 + i * 4].copy_from_slice(&v.to_be_bytes());
    }
    icc
}

/// The dark tones of a 16-bit image, and of a floating-point gray one, are converted from its profile
/// before they become 8-bit: a linear gray too dark for the first 8-bit step is a visible step from
/// black in sRGB.
#[test]
fn a_deep_image_with_a_profile_and_a_fill_keeps_its_dark_steps() {
    use craft_image_codecs::{ChannelLayout, EncodeOptions, Format, Image};
    let integer = Image::from_u16(2, 1, ChannelLayout::Gray, &[0, 126]).unwrap();
    let float = Image::from_f32(2, 1, ChannelLayout::Gray, &[0.0, 126.0 / 65_535.0]).unwrap();
    for (img, format, mime) in [(integer, Format::Png, "image/png"), (float, Format::Tiff, "image/tiff")] {
        let img = img.with_icc(Some(linear_gray_profile()));
        let bytes = craft_image_codecs::encode(&img, format, &EncodeOptions { embed_icc: true, ..Default::default() }).unwrap();
        let mut d = doc_with(100.0, 100.0, vec![]);
        let image = image_node(&mut d, bytes.clone(), 2, 1, Affine::translate((20.0, 20.0)));
        let NodeKind::Image(im) = &image.kind else { panic!("an image") };
        d.images.insert(im.key.clone(), ImageBlob::new(mime, bytes));
        add(&mut d, colored(image, red(), false));
        let pixels = image_pixels(&d, Kind::Emf);
        // 126 / 65,535 of the light is 6.3 / 255 in sRGB, and 0 when it is rounded to 8 bits first.
        let [black, dark] = [pixels[0][0], pixels[0][1]];
        assert_eq!(black, [255, 0, 0, 255], "{mime}");
        assert_eq!(dark[..3], [255, 0, 0], "{mime}");
        assert!(dark[3].abs_diff(249) <= 1, "{mime}: {}", dark[3]);
    }
}

/// An image colored with a fill that can't be decoded is left out with the warning a plain one
/// gives.
#[test]
fn an_undecodable_image_with_a_fill_is_reported() {
    let mut d = doc_with(100.0, 100.0, vec![]);
    let image = image_node(&mut d, b"not a png".to_vec(), 10, 10, Affine::IDENTITY);
    add(&mut d, colored(image, red(), true));
    assert!(image_pixels(&d, Kind::Emf).is_empty());
    let out = emf(&d);
    assert!(out.warnings.iter().any(|w| w.contains("couldn't be decoded")), "{:?}", out.warnings);
}

/// The images of a see-through group show through one another only in the metafile, and only where
/// they overlap. A knockout group with a see-through image differs as well.
#[test]
fn overlapping_images_of_a_group_drawn_as_one_picture_change_its_look() {
    for (what, at, opacity, knockout, warning) in [
        ("opaque", 10.0, 1.0, false, None),
        ("see-through", 10.0, 0.5, false, Some("overlapping images")),
        ("see-through, side by side", 40.0, 0.5, false, None),
        ("knockout", 10.0, 1.0, true, Some("knockout")),
    ] {
        let mut d = doc_with(100.0, 100.0, vec![]);
        let below = image_node(&mut d, png(20, 20, [255, 0, 0, 255]), 20, 20, Affine::IDENTITY);
        let mut above = image_node(&mut d, png(20, 20, [0, 0, 255, 255]), 20, 20, Affine::translate((at, 0.0)));
        if knockout {
            above.opacity = 0.5;
        }
        let mut group = Node::group(NodeId(0), vec![Arc::new(below), Arc::new(above)]);
        group.opacity = opacity;
        group.knockout = if knockout { vectorcraft_doc::Knockout::On } else { vectorcraft_doc::Knockout::Neutral };
        add(&mut d, group);
        let out = emf(&d);
        assert_eq!(out.changes_look, warning.is_some(), "{what}: {:?}", out.warnings);
        assert!(warning.is_none_or(|warning| out.warnings.iter().any(|w| w.contains(warning))), "{what}: {:?}", out.warnings);
    }
}

/// An object at 0% opacity in a knockout group is left out, but cuts a hole in the art below it
/// that the metafile lacks, unless its opacity defines its knockout shape.
#[test]
fn a_clear_object_in_a_knockout_group_changes_its_look() {
    for (knockout, shape, changes) in [(true, false, true), (true, true, false), (false, false, false)] {
        let square = |inset: f64| path(shapes::rectangle(Rect::new(inset, inset, 80.0 - inset, 80.0 - inset)), red(), Paint::None, 0.0);
        let mut hole = square(20.0);
        (hole.opacity, hole.knockout_shape) = (0.0, shape);
        let mut group = Node::group(NodeId(0), vec![Arc::new(square(0.0)), Arc::new(hole)]);
        group.knockout = if knockout { vectorcraft_doc::Knockout::On } else { vectorcraft_doc::Knockout::Neutral };
        let out = emf(&doc_with(100.0, 100.0, vec![group]));
        assert_eq!(out.changes_look, changes, "knockout {knockout}, shape {shape}: {:?}", out.warnings);
        assert_eq!(out.warnings.iter().any(|w| w.contains("knockout")), changes, "knockout {knockout}, shape {shape}: {:?}", out.warnings);
    }
}

/// The pieces of a distorted image reach over one another: they look different when the image is
/// see-through as an object or in its pixels.
#[test]
fn a_distorted_see_through_image_changes_its_look() {
    for (what, opacity, alpha, warning) in
        [("opaque", 1.0, 255, None), ("see-through", 0.5, 255, Some("overlapping images")), ("see-through pixels", 1.0, 128, Some("knockout"))]
    {
        let mut d = doc_with(100.0, 100.0, vec![]);
        let image = image_node(&mut d, png(4, 4, [10, 20, 30, alpha]), 4, 4, Affine::scale(10.0));
        add(&mut d, image);
        let id = d.layers[0].children().unwrap()[0].id;
        let image = d.node_mut(id).unwrap();
        image.set_image_corners([(16.0, 0.0), (24.0, 0.0), (40.0, 40.0), (0.0, 40.0)].map(|(x, y)| Point::new(x, y))).unwrap();
        image.opacity = opacity;
        let out = emf(&d);
        assert_eq!(out.changes_look, warning.is_some(), "{what}: {:?}", out.warnings);
        assert!(warning.is_none_or(|warning| out.warnings.iter().any(|w| w.contains(warning))), "{what}: {:?}", out.warnings);
    }
}

/// The overlapping gradients of one see-through fill or stroke, a pattern's or a brush's, show
/// through one another as those of a see-through object do.
#[test]
fn overlapping_gradients_of_a_see_through_fill_or_stroke_change_its_look() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    // A 20 pt square every 10 pt, along the stroke and in the pattern's tiles.
    let art = path(shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), gradient, Paint::None, 0.0);
    for (what, fill, stroke) in [("pattern", pattern("Squares"), Paint::None), ("brush", Paint::None, red())] {
        for opacity in [1.0, 0.5] {
            let mut n = path(shapes::rectangle(Rect::new(20.0, 20.0, 80.0, 80.0)), fill.clone(), stroke.clone(), 1.0);
            if what == "brush" {
                let stroke = n.appearance.stroke_mut().unwrap();
                (stroke.brush, stroke.opacity) = (Some("Squares".into()), opacity);
            } else {
                n.appearance.fill_mut().unwrap().opacity = opacity;
            }
            let mut d = doc_with(100.0, 100.0, vec![n]);
            let mut tiles = PatternDef::new("Squares", vec![Arc::new(art.clone())]);
            tiles.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
            d.patterns.push(tiles);
            let brush = Scatter { art: art.clone(), spacing: (50.0, 50.0), ..Default::default() };
            store(&mut d, &[Brush { name: "Squares".into(), kind: BrushKind::Scatter(brush) }]);
            let out = emf(&d);
            let see_through = opacity < 1.0;
            let warned = out.warnings.iter().any(|w| w.contains("overlapping images or gradients"));
            assert_eq!(warned, see_through, "{what} at {opacity}: {:?}", out.warnings);
            assert_eq!(out.changes_look, see_through, "{what} at {opacity}: {:?}", out.warnings);
        }
    }
}

/// Past the number of images compared with one another, images count as overlapping.
#[test]
fn many_images_count_as_overlapping_without_comparing_them() {
    use crate::scene::{MAX_COMPARED_IMAGES, Op, images_overlap};
    let image = Arc::new(craft_metafile::write::Image { width: 1, height: 1, rgba: vec![0, 0, 0, 255] });
    let apart = |n: usize| -> Vec<Op> {
        (0..n).map(|i| Op::Image { image: image.clone(), xf: Affine::translate((2.0 * i as f64, 0.0)), opacity: 0.5 }).collect()
    };
    assert!(!images_overlap(&apart(MAX_COMPARED_IMAGES)));
    assert!(images_overlap(&apart(MAX_COMPARED_IMAGES + 1)));
}

fn instance(symbol: &str) -> Node {
    Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: symbol.into(), xf: Affine::IDENTITY })
}

/// Symbols in symbols are written until the picture's symbol instances hold the most objects they may.
/// Each instance past that is left out, with one warning. One that does not fit takes nothing from what
/// a later, smaller one has left, which keeps the color a Repeater sampled for it.
#[test]
fn symbols_in_symbols_past_the_object_limit_are_left_out_with_a_warning() {
    use crate::scene::{Op, SYMBOLS_LEFT_OUT, Scene, keeps_look};
    let mut recolored = instance("S0");
    recolored.extras_mut().repeater_color = Some(Box::new(blue()));
    let mut d = doc_with(100.0, 100.0, vec![instance("S2"), recolored]);
    let square = path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), red(), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S0".into(), art: Arc::new(square) });
    for (name, below) in [("S1", "S0"), ("S2", "S1")] {
        let art = Node::group(d.alloc_id(), (0..10).map(|_| Arc::new(instance(below))).collect());
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    // The groups of `S2` and its ten `S1` hold 11 objects each, and each square is one.
    let all = 11 + 10 * 11 + 10 * 10 + 1;
    for clips in [true, false] {
        let run = |used: u64| {
            let (ops, warnings) = Scene::new(&d, d.artboards[0].rect, clips).with_symbol_nodes(used).run();
            let fills = |color: [u8; 3]| ops.iter().filter(|op| matches!(op, Op::Fill { rgb, .. } if *rgb == color)).count();
            (fills([255, 0, 0]), fills([0, 0, 255]), warnings)
        };
        assert_eq!(run(0), (100, 1, vec![]), "clips {clips}");
        assert_eq!(run(vectorcraft_doc::MAX_SYMBOL_NODES - all), (100, 1, vec![]), "clips {clips}");
        // One object short, the blue square is left out. With 30, the first `S1` and eight of its
        // squares fit. With 20, no `S1` fits, and the blue square does.
        for (left, reds, blues) in [(all - 1, 100, 0), (30, 8, 0), (20, 0, 1), (0, 0, 0)] {
            let expected = (reds, blues, vec![SYMBOLS_LEFT_OUT.to_string()]);
            assert_eq!(run(vectorcraft_doc::MAX_SYMBOL_NODES - left), expected, "room for {left}, clips {clips}");
        }
    }
    assert!(!keeps_look(SYMBOLS_LEFT_OUT));
}

/// A gradient square across the guides of a 9-sliced symbol is a clip group for each cell in a format
/// that clips, and one object in the others: each counts what it writes.
#[test]
fn a_sliced_symbol_counts_the_objects_it_is_written_as() {
    use crate::scene::{SYMBOLS_LEFT_OUT, Scene};
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let square = path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), gradient, Paint::None, 0.0);
    let xf = Affine::scale_non_uniform(2.0, 1.5);
    let mut d = doc_with(200.0, 150.0, vec![Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S".into(), xf })]);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S".into(), art: Arc::new(square) });
    d.set_symbol_nine_slice("S", Some(vectorcraft_doc::SymbolNineSlice::default()));
    let map = d.symbol_slice_map("S", xf).unwrap();
    let art = &d.symbols[0].art;
    let (clipped, whole) = (map.most_placed(art, &d), map.most_placed_unclipped(art, &d));
    assert!(clipped > whole, "{clipped} objects with clips, {whole} without");
    for (clips, most) in [(true, clipped), (false, whole)] {
        for (left, short) in [(most, false), (most - 1, true)] {
            let scene = Scene::new(&d, d.artboards[0].rect, clips).with_symbol_nodes(vectorcraft_doc::MAX_SYMBOL_NODES - left);
            let (_, warnings) = scene.run();
            assert_eq!(warnings.iter().any(|w| w == SYMBOLS_LEFT_OUT), short, "room for {left} of {most}, clips {clips}: {warnings:?}");
        }
    }
}

/// Art in symbols nested past the writer's limit is left out, and a brush stroke at the limit is
/// written plain: both are reported as visible differences. One level less is written whole.
#[test]
fn symbols_and_brushes_nested_past_the_limit_change_the_look() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter, store};
    let square = || path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), red(), Paint::None, 0.0);
    let mut brushed = path(shapes::rectangle(Rect::new(10.0, 10.0, 60.0, 60.0)), Paint::None, red(), 1.0);
    brushed.appearance.stroke_mut().unwrap().brush = Some("Dots".into());
    // How many symbols deep the art is, the most the writer holds first.
    for (what, art, deepest) in [("a fill", square(), 8), ("a brush stroke", brushed, 7)] {
        for depth in [deepest, deepest + 1] {
            let instance = |i: usize| Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: format!("S{i}"), xf: Affine::IDENTITY });
            let mut d = doc_with(100.0, 100.0, vec![]);
            let dot = path(shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), blue(), Paint::None, 0.0);
            store(&mut d, &[Brush { name: "Dots".into(), kind: BrushKind::Scatter(Scatter { art: dot, ..Default::default() }) }]);
            for i in 1..=depth {
                let art = if i == 1 { art.clone() } else { instance(i - 1) };
                d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: format!("S{i}"), art: Arc::new(art) });
            }
            add(&mut d, instance(depth));
            let out = emf(&d);
            let past = depth > deepest;
            assert_eq!(out.warnings.iter().any(|w| w.contains("nested more than 8 deep")), past, "{what}, {depth} deep: {:?}", out.warnings);
            assert_eq!(out.changes_look, past, "{what}, {depth} deep: {:?}", out.warnings);
        }
    }
}

/// A Zig Zag effect with its default settings.
fn zig_zag() -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: "distort.zigZag".into(), params: Default::default(), visible: true }
}

/// A live effect in a pattern's tile is written in EMF as what it draws: as in the document whose
/// tile holds that art as plain paths.
#[test]
fn a_live_effect_in_a_tile_is_written_as_it_draws() {
    let area = Rect::new(0.0, 0.0, 100.0, 100.0);
    let mut art = path(shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)), red(), Paint::None, 0.0);
    art.appearance.effects.push(zig_zag());
    let mut live = doc_with(100.0, 100.0, vec![path(shapes::rectangle(area), pattern("zig"), Paint::None, 0.0)]);
    let drawn = vectorcraft_effects::bake_art(&mut live.clone(), &art).unwrap();
    let mut def = PatternDef::new("zig", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 50.0, 50.0);
    live.patterns.push(def);
    let mut plain = live.clone();
    plain.patterns[0].art = vec![Arc::new(drawn)];
    let emf = |d: &Document| export(d, area, Kind::Emf).unwrap().bytes;
    assert!(emf(&live) == emf(&plain), "the tiles hold the zigzag");
}

/// The live effect in the art of each kind of brush with art is written in EMF, WMF and PICT as what it
/// draws in each copy the brush makes: as in the document that holds those copies as objects.
#[test]
fn a_live_effect_in_a_brush_is_written_as_it_draws() {
    use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Colorization, PatternBrush, Scatter};
    let kinds = |effect: &str| {
        let mut art = path(shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), red(), Paint::None, 0.0);
        art.appearance.effects.push(vectorcraft_doc::Effect { id: effect.into(), params: Default::default(), visible: true });
        let none = Colorization::None;
        [
            BrushKind::Scatter(Scatter { art: art.clone(), size: (60.0, 60.0), rotation: (30.0, 30.0), ..Default::default() }),
            BrushKind::Art(ArtBrush { art: art.clone(), colorization: none, ..Default::default() }),
            BrushKind::Pattern(PatternBrush { side: art, scale: 50.0, colorization: none, ..Default::default() }),
        ]
    };
    let bez = craft_geom::BezPath::from_svg("M20 50H80").unwrap();
    let mut line = path(craft_geom::PathData::from_bezpath(&bez), Paint::None, blue(), 1.0);
    line.appearance.stroke_mut().unwrap().brush = Some("Zig".into());
    let cases = ["distort.zigZag", "path.offsetPath"].into_iter().flat_map(|effect| kinds(effect).map(|kind| (effect, kind)));
    for (effect, brush) in cases.map(|(effect, kind)| (effect, Brush { name: "Zig".into(), kind })) {
        let label = format!("{effect} in a {}", brush.kind.label());
        let pieces = vectorcraft_brush::stroke_pieces(&Document::new(100.0, 100.0), &brush, &bez, line.appearance.stroke().unwrap());
        assert!(!pieces.is_empty(), "{label}");
        let mut live = doc_with(100.0, 100.0, vec![line.clone()]);
        vectorcraft_brush::store(&mut live, &[brush]);
        let plain = doc_with(100.0, 100.0, pieces);
        for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
            let bytes = |d: &Document| export(d, Rect::new(0.0, 0.0, 100.0, 100.0), kind).unwrap().bytes;
            assert!(bytes(&live) == bytes(&plain), "{label} brush in {kind:?}");
        }
    }
}

/// Brush art that reaches the page only by its live effects is written, though its path and the art
/// without them lie off the page.
#[test]
fn live_effects_bring_brush_art_onto_the_page() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let mut art = path(shapes::rectangle(Rect::new(0.0, 0.0, 20.0, 20.0)), red(), Paint::None, 0.0);
    let params = r#"{"offset": 70}"#.parse().unwrap();
    art.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params, visible: true });
    let brush = Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) };
    let along = shapes::line(Point::new(-60.0, 20.0), Point::new(-60.0, 80.0));
    let mut line = path(along.clone(), Paint::None, blue(), 1.0);
    line.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
    let none = Document::new(100.0, 100.0);
    let pieces = vectorcraft_brush::stroke_pieces(&none, &brush, &along.to_bezpath(), line.appearance.stroke().unwrap());
    let mut live = doc_with(100.0, 100.0, vec![line]);
    vectorcraft_brush::store(&mut live, &[brush]);
    let plain = doc_with(100.0, 100.0, pieces);
    for kind in [Kind::Emf, Kind::Wmf, Kind::Pict] {
        let bytes = |d: &Document| export(d, Rect::new(0.0, 0.0, 100.0, 100.0), kind).unwrap().bytes;
        assert!(bytes(&live) == bytes(&plain), "{kind:?}");
        assert!(bytes(&live) != bytes(&none), "{kind:?} holds the art");
    }
}

/// `boards` 100 pt squares side by side, each holding `paths` rectangles with a live Zig Zag
/// and a gradient-filled one, and every second one an instance of a symbol whose art has a Zig
/// Zag too; `boards` regions, one over each square.
fn zig_zag_boards(boards: usize, paths: usize) -> (Document, Vec<Rect>) {
    let mut d = Document::new(100.0 * boards as f64, 100.0);
    let mut art = path(shapes::rectangle(Rect::new(0.0, 0.0, 30.0, 20.0)), blue(), red(), 1.0);
    art.appearance.effects.push(zig_zag());
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Zig".into(), art: Arc::new(art) });
    let g = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    for b in 0..boards {
        let x = 100.0 * b as f64;
        for i in 0..paths {
            let at = (i % 9) as f64 * 9.0;
            let mut n = path(shapes::rectangle(Rect::new(x + at + 2.0, at + 2.0, x + at + 20.0, at + 15.0)), red(), blue(), 0.5);
            n.appearance.effects.push(zig_zag());
            add(&mut d, n);
        }
        add(&mut d, path(shapes::rectangle(Rect::new(x + 60.0, 60.0, x + 90.0, 90.0)), g.clone(), Paint::None, 0.0));
        if b % 2 == 1 {
            let inst = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Zig".into(), xf: Affine::translate((x + 50.0, 10.0)) });
            add(&mut d, inst);
        }
    }
    let regions = (0..boards).map(|b| Rect::new(100.0 * b as f64, 0.0, 100.0 * (b + 1) as f64, 100.0)).collect();
    (d, regions)
}

/// Each region's metafile is byte for byte, and warning for warning, what a separate export of
/// that region writes, in EMF and WMF, in the regions' order and in reverse.
#[test]
fn export_regions_writes_what_each_region_writes_alone() {
    let (d, mut regions) = zig_zag_boards(3, 2);
    let layers = vectorcraft_effects::WrittenLayers { non_printing: true, ..Default::default() };
    assert!(vectorcraft_effects::bake_document_placing_symbols(&d, true, layers).is_some(), "the document has live effects to apply");
    for _ in 0..2 {
        for kind in [Kind::Emf, Kind::Wmf] {
            let outs = export_regions(&d, &regions, kind).unwrap();
            assert_eq!(outs.len(), regions.len());
            for (r, out) in regions.iter().zip(&outs) {
                let alone = export_baking_each_region(&d, *r, kind).unwrap();
                assert!(out.bytes == alone.bytes, "{kind:?} over {r:?}: the bytes differ");
                assert_eq!(out.warnings, alone.warnings, "{kind:?} over {r:?}");
                let one = export(&d, *r, kind).unwrap();
                assert!(one.bytes == alone.bytes, "{kind:?} over {r:?}: export's bytes differ");
                assert_eq!(one.warnings, alone.warnings, "{kind:?} over {r:?}");
            }
            if kind == Kind::Wmf {
                assert!(outs.iter().all(|o| o.warnings.iter().any(|w| w.contains("gradients"))), "{:?}", outs[0].warnings);
            }
        }
        regions.reverse();
    }
}

/// Baked and writer fallbacks appear once, on the pictures that use the affected artwork.
#[test]
fn export_regions_report_lobe_fallbacks_per_file() {
    use vectorcraft_effects::stroke::{note_lobe_fallback, with_trim_inner_lobes};

    let regions = [Rect::new(0.0, 0.0, 100.0, 100.0), Rect::new(100.0, 0.0, 200.0, 100.0), Rect::new(200.0, 0.0, 300.0, 100.0)];
    let d = doc_with(300.0, 100.0, vec![path(shapes::rectangle(Rect::new(10.0, 10.0, 90.0, 90.0)), red(), Paint::None, 0.0)]);
    for bake_fallback in [false, true] {
        let outputs = with_trim_inner_lobes(true, || {
            export_regions_with(
                &d,
                &regions,
                Kind::Emf,
                |doc| {
                    let mut baked = doc.clone();
                    let children = std::sync::Arc::make_mut(&mut baked.layers[0]).children_mut().unwrap();
                    std::sync::Arc::make_mut(&mut children[0]).extras_mut().baked_stroke_lobes = bake_fallback;
                    Some(baked)
                },
                |doc, region, kind| {
                    if region == regions[1] {
                        note_lobe_fallback();
                        note_lobe_fallback();
                    }
                    write_region(doc, region, kind)
                },
            )
        })
        .unwrap();
        assert_eq!(outputs.len(), regions.len());
        for (i, out) in outputs.iter().enumerate() {
            let count = out.warnings.iter().filter(|w| w.as_str() == STROKE_OUTLINE_LOBES).count();
            assert_eq!(count, usize::from((bake_fallback && i == 0) || i == 1), "region {i}, baking fallback {bake_fallback}");
        }
    }
}

/// An empty region among valid ones writes nothing and is the one error; no region writes no
/// metafile.
#[test]
fn export_regions_with_an_empty_region_writes_nothing() {
    let (d, regions) = zig_zag_boards(2, 1);
    for kind in [Kind::Emf, Kind::Wmf] {
        for empty in [Rect::new(10.0, 10.0, 10.0, 50.0), Rect::new(0.0, 0.0, f64::NAN, 10.0), Rect::new(0.0, 0.0, f64::INFINITY, 10.0)] {
            let with_empty = [regions[0], empty, regions[1]];
            assert_eq!(export_regions(&d, &with_empty, kind).map(|o| o.len()), Err("the export region is empty".to_string()), "{kind:?}");
        }
        assert!(export_regions(&d, &[], kind).unwrap().is_empty(), "{kind:?}");
        // A region given right to left or bottom to top is the same region.
        let flipped = Rect::new(regions[1].x1, regions[1].y1, regions[1].x0, regions[1].y0);
        let outs = export_regions(&d, &[flipped], kind).unwrap();
        assert!(outs[0].bytes == export(&d, regions[1], kind).unwrap().bytes, "{kind:?}");
    }
}

/// The CPU time all of this process's threads have used, from Linux's scheduler statistics; `None`
/// elsewhere.
fn process_cpu() -> Option<std::time::Duration> {
    let mut ns = 0u64;
    for task in std::fs::read_dir("/proc/self/task").ok()? {
        let stat = std::fs::read_to_string(task.ok()?.path().join("schedstat")).ok()?;
        ns += stat.split_whitespace().next()?.parse::<u64>().ok()?;
    }
    Some(std::time::Duration::from_nanos(ns))
}

/// The time `f` takes: this process's CPU time where Linux reports it, otherwise the wall clock.
fn time<T>(f: impl FnOnce() -> T) -> (std::time::Duration, T) {
    match process_cpu() {
        Some(before) => {
            let t = f();
            (process_cpu().map_or(std::time::Duration::ZERO, |after| after.saturating_sub(before)), t)
        }
        None => {
            let start = std::time::Instant::now();
            let t = f();
            (start.elapsed(), t)
        }
    }
}

/// Timings of an export of 1, 2 and 8 artboards that applies the live effects once for each
/// artboard and of [`export_regions`], which applies them once, in EMF and WMF: 500 rectangles with
/// a live Zig Zag on each artboard. The two take turns going first, 7 runs each, and every run's
/// files are compared. Ignored by default; it prints the median, fastest and slowest run and sets
/// no bound on them:
/// `cargo test --release -p vectorcraft-metafile --lib export_regions_perf -- --ignored --nocapture`.
#[test]
#[ignore = "a benchmark: run with --ignored --nocapture"]
fn export_regions_perf() {
    const RUNS: usize = 7;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    eprintln!("export_regions_perf: {}", if process_cpu().is_some() { "process CPU time" } else { "wall clock" });
    eprintln!("export_regions_perf: {:>6} {:<4} {:>32} {:>32}", "boards", "kind", "bake per board ms (min-max)", "bake once ms (min-max)");
    for boards in [1, 2, 8] {
        let (d, regions) = zig_zag_boards(boards, 500);
        for kind in [Kind::Emf, Kind::Wmf] {
            let each = || regions.iter().map(|r| export_baking_each_region(&d, *r, kind).unwrap()).collect::<Vec<_>>();
            let once = || export_regions(&d, &regions, kind).unwrap();
            let (mut old, mut new) = (Vec::new(), Vec::new());
            for run in 0..RUNS {
                let ((to, a), (tn, b)) = if run % 2 == 0 {
                    let o = time(each);
                    (o, time(once))
                } else {
                    let n = time(once);
                    (time(each), n)
                };
                old.push(to);
                new.push(tn);
                assert_eq!(a.len(), b.len());
                for (a, b) in a.iter().zip(&b) {
                    assert!(a.bytes == b.bytes && a.warnings == b.warnings, "{boards} boards, {kind:?}");
                }
            }
            old.sort();
            new.sort();
            eprintln!(
                "export_regions_perf: {boards:>6} {:<4} {:>12.1} ({:>8.1}-{:>8.1}) {:>12.1} ({:>8.1}-{:>8.1})",
                kind.id(),
                ms(old[RUNS / 2]),
                ms(old[0]),
                ms(old[RUNS - 1]),
                ms(new[RUNS / 2]),
                ms(new[0]),
                ms(new[RUNS - 1]),
            );
        }
    }
}

#[test]
fn an_instance_whose_art_reaches_the_artboard_is_written() {
    // The symbol's red rectangle, (100, 100) to (140, 140), drawn from (-50, -50): on the artboard,
    // while the 20 × 20 square around the origin, moved to (-60, -60) to (-40, -40), is off it.
    let inst = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Far".into(), xf: Affine::translate((-50.0, -50.0)) });
    let mut d = doc_with(100.0, 100.0, vec![inst]);
    let art = path(shapes::rectangle(Rect::new(100.0, 100.0, 140.0, 140.0)), red(), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Far".into(), art: Arc::new(art) });
    let k = kinds(&emf_records(&emf(&d).bytes));
    assert!(k.contains(&39), "a brush fills the art: {k:?}");
}

/// An instance stained blue by its fill writes its symbol's red art in blue, as the canvas draws it,
/// in EMF (clipped) and in WMF (unclipped).
#[test]
fn a_stained_instance_is_written_in_its_stained_color() {
    let mut inst = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::translate((30.0, 30.0)) });
    inst.appearance = Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0).into();
    let mut d = doc_with(100.0, 100.0, vec![inst]);
    let art = path(shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)), red(), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(art) });
    for clips in [true, false] {
        let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).run();
        let colors: Vec<[u8; 3]> = fills(&ops).into_iter().map(|(_, rgb)| rgb).collect();
        assert_eq!(colors, [[0, 0, 255]], "clips: {clips}");
    }
}

/// A pattern `name` repeating `art` every point.
fn point_tiles(name: &str, art: Node) -> PatternDef {
    let mut def = PatternDef::new(name, vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 1.0, 1.0);
    def
}

fn pattern(name: &str) -> Paint {
    Paint::Pattern { pattern: name.into(), xf: Affine::IDENTITY }
}

#[test]
fn patterns_inside_pattern_tiles_share_one_tile_budget() {
    // About 3,700 tiles of a 12 pt square, each filled with about 140 tiles of a dot: over half a
    // million fills when every tile is written.
    let square = path(shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 12.0)), pattern("dots"), Paint::None, 0.0);
    let mut d = doc_with(50.0, 50.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 50.0, 50.0)), pattern("squares"), Paint::None, 0.0)]);
    d.patterns.push(point_tiles("dots", path(shapes::rectangle(Rect::new(0.0, 0.0, 1.0, 1.0)), red(), Paint::None, 0.0)));
    d.patterns.push(point_tiles("squares", square));
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(ops.len() < 300_000, "{} operations", ops.len());
    assert!(warnings.iter().any(|w| w.contains("past 250,000 tiles in all")), "{warnings:?}");
    // The tiles that were written are reported too (#3850).
    assert!(warnings.iter().any(|w| w.contains("written as their tiles")), "{warnings:?}");

    // A tile filled with its own pattern multiplies at every level down to the nesting limit.
    let square = path(shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), pattern("self"), Paint::None, 0.0);
    let mut d = doc_with(10.0, 10.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), pattern("self"), Paint::None, 0.0)]);
    d.patterns.push(point_tiles("self", square));
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(ops.len() < 300_000, "{} operations", ops.len());
}

/// The tile of "tile" spans x = 33 to 53 and its art is painted with "stripe", red from x = 0 to 4
/// in every 10: a path, an instance of a symbol, a live Grid Repeat of that instance's one copy, and
/// the one copy a scatter brush places on a line. The canvas draws the stripes at x = 7 to 11 and 17
/// to 21 of each tile.
#[test]
fn a_pattern_in_a_tile_is_written_where_the_canvas_draws_it() {
    use craft_geom::kurbo::Shape;
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    use vectorcraft_doc::{RepeatKind, RepeatSpec, Symbol};
    let striped = |x: f64| path(shapes::rectangle(Rect::new(x, 0.0, x + 20.0, 20.0)), pattern("stripe"), Paint::None, 0.0);
    let instance = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "art".into(), xf: Affine::translate((33.0, 0.0)) });
    let mut repeat = RepeatSpec::grid(vec![Arc::new(instance())], 0.0, 0.0);
    let RepeatKind::Grid { rows, cols, .. } = &mut repeat.kind else { panic!("a grid") };
    (*rows, *cols) = (1, 1);
    let mut line = path(shapes::line(Point::new(33.0, 10.0), Point::new(53.0, 10.0)), Paint::None, blue(), 1.0);
    line.appearance.stroke_mut().unwrap().brush = Some("stamp".into());
    let arts = [("path", striped(33.0)), ("symbol", instance()), ("live", Node::new(NodeId(0), NodeKind::Repeat(repeat))), ("brush", line)];
    for (name, art) in arts {
        let mut d = doc_with(40.0, 20.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 20.0)), pattern("tile"), Paint::None, 0.0)]);
        d.symbols.push(Symbol { dynamic: false, name: "art".into(), art: Arc::new(striped(0.0)) });
        let stamp = Scatter { art: striped(0.0), ..Default::default() };
        vectorcraft_brush::store(&mut d, &[Brush { name: "stamp".into(), kind: BrushKind::Scatter(stamp) }]);
        let mut stripe = PatternDef::new("stripe", vec![Arc::new(path(shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 10.0)), red(), Paint::None, 0.0))]);
        stripe.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let mut tile = PatternDef::new("tile", vec![Arc::new(art)]);
        tile.tile = Rect::new(33.0, 0.0, 53.0, 20.0);
        d.patterns.extend([stripe, tile]);
        let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        // Is `p` drawn: in a fill and in the clips around it?
        let drawn = |p: Point| {
            let (mut clips, mut hit) = (vec![], false);
            for op in &ops {
                match op {
                    crate::scene::Op::Clip { path, .. } => clips.push(path.contains(p)),
                    crate::scene::Op::Unclip => {
                        clips.pop();
                    }
                    crate::scene::Op::Fill { path, .. } => hit |= path.contains(p) && clips.iter().all(|&inside| inside),
                    _ => {}
                }
            }
            hit
        };
        for tile in [0.0, 20.0] {
            let row = [2.0, 5.0, 9.0, 13.0, 15.0, 18.0].map(|x| drawn(Point::new(tile + x, 5.0)));
            assert_eq!(row, [false, false, true, false, false, true], "{name}, the tile at x = {tile}");
        }
    }
}

/// The fifth pattern in the tiles of others is written in the color of its art, red from x = 0 to 4 in
/// every 10, with the warning.
#[test]
fn a_pattern_nested_too_deep_is_written_as_one_color() {
    use craft_geom::kurbo::Shape;
    let page = || shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
    for (levels, between) in [(4, false), (5, true)] {
        let mut d = doc_with(40.0, 40.0, vec![path(page(), pattern("1"), Paint::None, 0.0)]);
        for level in 1..levels {
            let mut def = PatternDef::new(&level.to_string(), vec![Arc::new(path(page(), pattern(&(level + 1).to_string()), Paint::None, 0.0))]);
            def.tile = Rect::new(0.0, 0.0, 40.0, 40.0);
            d.patterns.push(def);
        }
        let stripe = path(shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 10.0)), red(), Paint::None, 0.0);
        let mut def = PatternDef::new(&levels.to_string(), vec![Arc::new(stripe)]);
        def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(def);
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        let drawn = [2.0, 7.0].map(|x| fills(&ops).iter().any(|(path, _)| path.contains(Point::new(x, 25.0))));
        assert_eq!(drawn, [true, between], "{levels} levels");
        let warned = warnings.iter().any(|w| w == vectorcraft_doc::pattern::NESTED_WARNING);
        assert_eq!(warned, levels == 5, "{levels} levels: {warnings:?}");
    }
}

/// A fill that needs more tiles than one fill places is written as the pattern's color, with the
/// warning, and the pattern fill after it still gets its tiles.
#[test]
fn a_fill_of_too_many_tiles_is_written_as_one_color() {
    let dense = shapes::rectangle(Rect::new(0.0, 0.0, 1000.0, 1000.0));
    let small = Rect::new(1010.0, 0.0, 1020.0, 10.0);
    let mut d = doc_with(
        1100.0,
        1100.0,
        vec![path(dense.clone(), pattern("dots"), Paint::None, 0.0), path(shapes::rectangle(small), pattern("coarse"), Paint::None, 0.0)],
    );
    d.patterns.push(point_tiles("dots", path(shapes::rectangle(Rect::new(0.0, 0.0, 0.5, 0.5)), red(), Paint::None, 0.0)));
    d.patterns.push(PatternDef::new("coarse", vec![Arc::new(path(shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), blue(), Paint::None, 0.0))]));
    let run = |d: &Document| crate::scene::Scene::new(d, d.artboards[0].rect, true).run();
    let (ops, warnings) = run(&d);
    let filled = fills(&ops);
    let whole: Vec<_> = filled.iter().filter(|(_, rgb)| *rgb == [255, 0, 0]).collect();
    assert_eq!(whole.len(), 1, "the dense fill is one shape");
    assert_eq!(kurbo::Shape::bounding_box(whole[0].0), kurbo::Shape::bounding_box(&dense.to_bezpath()));
    assert!(filled.iter().any(|(_, rgb)| *rgb == [0, 0, 255]), "the later fill is drawn");
    // As its tiles, not as one color.
    let warned = |text: &str| warnings.iter().any(|w| w.contains(text));
    let got =
        [warned("more tiles than a fill places"), warned("one shape for each part of the tile"), warned("pattern fills are written as one colour")];
    assert_eq!(got, [true, true, false], "{warnings:?}");

    // Tiles that paint nothing leave the shape blank.
    d.patterns[0] = point_tiles("dots", path(shapes::rectangle(Rect::new(0.0, 0.0, 0.5, 0.5)), Paint::None, Paint::None, 0.0));
    let (ops, warnings) = run(&d);
    let filled = fills(&ops);
    assert!(!filled.is_empty() && filled.iter().all(|(_, rgb)| *rgb == [0, 0, 255]), "only the later fill's tiles");
    assert!(!warnings.iter().any(|w| w.contains("as one color")), "{warnings:?}");

    // A brushed stroke draws the brush's art, whose color isn't looked up. One whose brush the
    // document lacks is a plain red line.
    let dots = vectorcraft_brush::BrushKind::Scatter(Default::default());
    vectorcraft_brush::store(&mut d, &[vectorcraft_brush::Brush { name: "Dots".into(), kind: dots }]);
    for (brush, reds) in [("Dots", 0), ("Missing", 1)] {
        let mut line = path(shapes::rectangle(Rect::new(0.0, 0.0, 0.5, 0.5)), Paint::None, red(), 0.1);
        line.appearance.stroke_mut().unwrap().brush = Some(brush.into());
        d.patterns[0] = point_tiles("dots", line);
        let (ops, warnings) = run(&d);
        assert_eq!(fills(&ops).iter().filter(|(_, rgb)| *rgb == [255, 0, 0]).count(), reds, "{brush}");
        assert!(warnings.iter().any(|w| w.contains("as one color")), "{brush}: {warnings:?}");
    }
}

/// Where a pattern's tiles aren't written (past the tiles of one fill, past those of the whole
/// picture, or in a format without clipping), its fill and stroke take the color its art shows, with
/// a warning for the opacity and blending mode of that art, and art that paints nothing leaves them
/// blank without a warning.
#[test]
fn the_color_of_a_pattern_without_tiles_is_the_one_its_art_shows() {
    use vectorcraft_doc::color::BlendMode;
    let square = Rect::new(0.0, 0.0, 1.0, 1.0);
    let run = |art: Node, size: f64, stroked: bool, tiles: usize, clips: bool| {
        let tiled = pattern("art");
        let (fill, stroke) = if stroked { (Paint::None, tiled) } else { (tiled, Paint::None) };
        let mut d = doc_with(size, size, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, size, size)), fill, stroke, 2.0)]);
        d.patterns.push(point_tiles("art", art));
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, clips).with_tiles(tiles).run();
        let colors: Vec<[u8; 3]> = ops
            .iter()
            .filter_map(|op| match op {
                crate::scene::Op::Fill { rgb, .. } => Some(*rgb),
                crate::scene::Op::Stroke { pen, .. } => Some(pen.rgb),
                _ => None,
            })
            .collect();
        (colors, warnings)
    };
    let shown = || {
        let mut hidden = path(shapes::rectangle(square), red(), Paint::None, 0.0);
        hidden.visible = false;
        let mut n = path(shapes::rectangle(square), blue(), Paint::None, 0.0);
        n.appearance.fill_mut().unwrap().blend = BlendMode::Multiply;
        n.opacity = 0.5;
        Node::group(NodeId(0), vec![Arc::new(hidden), Arc::new(n)])
    };
    let blank = || path(shapes::rectangle(square), Paint::None, Paint::None, 0.0);
    let cases = [
        ("one fill's tiles", 1000.0, false, 250_000, true, "more tiles than a fill places"),
        ("the picture's tiles", 20.0, false, 10, true, "past 250,000 tiles in all"),
        ("a stroke past the picture's tiles", 20.0, true, 10, true, "past 250,000 tiles in all"),
        ("no tiles left", 20.0, false, 0, true, "past 250,000 tiles in all"),
        ("no clipping", 20.0, false, 250_000, false, "pattern fills are written as one colour"),
        ("a stroke without clipping", 20.0, true, 250_000, false, "pattern fills are written as one colour"),
    ];
    for (name, size, stroked, tiles, clips, text) in cases {
        let (colors, warnings) = run(shown(), size, stroked, tiles, clips);
        assert_eq!(colors, [[0, 0, 255]], "{name}: {warnings:?}");
        for want in [text, "blending modes", "transparency"] {
            assert!(warnings.iter().any(|w| w.contains(want)), "{name}, {want}: {warnings:?}");
        }
        let (colors, warnings) = run(blank(), size, stroked, tiles, clips);
        assert!(colors.is_empty() && warnings.is_empty(), "{name}: {colors:?} {warnings:?}");
    }
}

/// The tile of a pattern can hold a blend, an envelope or a repeat. Where the tiles aren't written, as
/// in WMF and PICT files, the fill and the stroke take the color of the art in it.
#[test]
fn a_pattern_of_live_art_without_tiles_takes_the_color_of_that_art() {
    use vectorcraft_doc::{EnvelopeKind, RepeatSpec};
    let own = || Paint::solid(Color::rgb8(208, 48, 32));
    let square = |at: f64| Arc::new(path(shapes::rectangle(Rect::new(at, 0.0, at + 2.0, 2.0)), own(), Paint::None, 0.0));
    let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
    let envelope = NodeKind::Envelope {
        content: vec![square(0.0)],
        kind: Box::new(kind),
        frame: Box::new(Affine::IDENTITY),
        options: Default::default(),
        fidelity: 50.0,
        editing: false,
    };
    let blend = NodeKind::Blend { children: vec![square(0.0), square(6.0)], spec: Default::default() };
    for (what, art) in
        [("a blend", blend), ("an envelope", envelope), ("a grid repeat", NodeKind::Repeat(RepeatSpec::grid(vec![square(0.0)], 1.0, 1.0)))]
    {
        let mut def = PatternDef::new("live", vec![Arc::new(Node::new(NodeId(0), art))]);
        def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        let page = || shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0));
        for (fill, stroke) in [(pattern("live"), Paint::None), (Paint::None, pattern("live"))] {
            let stroked = fill.is_none();
            let mut d = doc_with(40.0, 40.0, vec![path(page(), fill, stroke, 2.0)]);
            d.patterns.push(def.clone());
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, false).run();
            let colors: Vec<[u8; 3]> = ops
                .iter()
                .filter_map(|op| match op {
                    crate::scene::Op::Fill { rgb, .. } => Some(*rgb),
                    crate::scene::Op::Stroke { pen, .. } => Some(pen.rgb),
                    _ => None,
                })
                .collect();
            assert_eq!(colors, [[208, 48, 32]], "{what}, stroked: {stroked}: {warnings:?}");
        }
    }
}

/// A pattern fill whose tiles hold more objects and points than the picture has left is written in
/// its art's color, with a warning, and one that just fits keeps its tiles. The fills in the tiles
/// take from the same room, and tiles written a second time don't take it twice.
#[test]
fn a_pattern_with_too_much_in_its_tiles_is_written_as_one_color() {
    let run = |inside: Vec<Node>, limit: usize| {
        let page = Rect::new(0.0, 0.0, 80.0, 80.0);
        let mut d = doc_with(80.0, 80.0, vec![path(shapes::rectangle(page), pattern("tile"), Paint::None, 0.0)]);
        d.patterns.push(PatternDef::new("dot", vec![Arc::new(path(shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)), red(), Paint::None, 0.0))]));
        let tile = Rect::new(0.0, 0.0, 10.0, 10.0);
        d.patterns.push(PatternDef { tile, ..PatternDef::new("tile", inside.into_iter().map(Arc::new).collect()) });
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_tile_work(limit).run();
        let figures = |bp: &craft_geom::BezPath| bp.elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
        let drawn: usize = fills(&ops).iter().map(|(bp, _)| figures(bp)).sum();
        (drawn, warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED))
    };
    let square = |fill: Paint| path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), fill, Paint::None, 0.0);
    // Sixty-four tiles of a square: the tile, the object and its four points.
    assert_eq!(run(vec![square(red())], 64 * 6), (64, false));
    assert_eq!(run(vec![square(red())], 64 * 6 - 1), (1, true));
    // Each tile also holds a gradient, whose image keeps the tiles from being merged after they are
    // written once, and four more tiles of a square.
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let nested = || vec![square(gradient.clone()), square(pattern("dot"))];
    let all = 64 * (11 + 4 * 6);
    assert_eq!(run(nested(), all), (64 * 4, false));
    assert_eq!(run(nested(), all - 1), (63 * 4 + 1, true), "the last square is one color");
}

/// The inline graphics of type in a pattern's tile, which are drawn with it, count toward what the
/// tiles may hold.
#[test]
fn inline_graphics_count_toward_the_tiles_limit() {
    let page = Rect::new(0.0, 0.0, 80.0, 80.0);
    let square = |fill: Paint| path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), fill, Paint::None, 0.0);
    let mut d = doc_with(80.0, 80.0, vec![path(shapes::rectangle(page), pattern("tile"), Paint::None, 0.0)]);
    let mark = Node::group(NodeId(0), (0..50).map(|_| Arc::new(square(blue()))).collect());
    d.symbols.push(vectorcraft_doc::Symbol { name: "mark".into(), art: Arc::new(mark), dynamic: false });
    let mut t = TextObject::point(Point::new(0.0, 10.0), "", CharStyle::default());
    t.runs = vec![vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("mark"), CharStyle::default())];
    let art = vec![Arc::new(square(red())), Arc::new(Node::new(NodeId(1), NodeKind::Text(Box::new(t))))];
    d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("tile", art) });
    let run = |per_tile: usize| {
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_tile_work(64 * per_tile).run();
        (fills(&ops).len(), warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED))
    };
    // Each graphic is 50 objects of four points.
    assert_eq!(run(200), (1, true));
    let (drawn, flat) = run(400);
    assert!(drawn > 1 && !flat, "{drawn} fills");
}

/// The dashes of a line in a pattern's tile that no EMF pen draws, which the file holds as lines of
/// their own, count toward what the tiles may hold. Those a pen draws don't.
#[test]
fn dashes_cut_for_an_emf_count_toward_the_tiles_limit() {
    let page = Rect::new(0.0, 0.0, 80.0, 80.0);
    let cases = [
        ("a pen's dashes", vec![1.0, 1.0], 0.0, 1.0, 0),
        ("an offset", vec![1.0, 1.0], 0.5, 1.0, 5),
        ("an offset too short to see at full size", vec![1.0, 1.0], 5e-10, 1.0, 0),
        ("the same offset at eight times the size", vec![1.0, 1.0], 5e-10, 8.0, 4),
        ("a short gap", vec![1.0, 0.01], 0.0, 1.0, 8),
        ("short dashes at full size", vec![0.02, 0.02], 0.0, 1.0, 0),
        ("short dashes at half size", vec![0.02, 0.02], 0.0, 0.5, 200),
    ];
    for (name, dashes, offset, scale, cut) in cases {
        let native = craft_metafile::write::Dash { pattern: dashes.iter().map(|v| v * scale).collect(), offset: offset * scale };
        assert_eq!(native.emf_pen_draws(), cut == 0, "{name}");
        let xf = Affine::scale(scale);
        let mut line = path(shapes::line(Point::new(1.0, 5.0), Point::new(9.0, 5.0)), Paint::None, red(), 1.0);
        line.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: dashes, offset, align_corners: false });
        let mut d = doc_with(80.0, 80.0, vec![path(shapes::rectangle(page), Paint::Pattern { pattern: "tile".into(), xf }, Paint::None, 0.0)]);
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("tile", vec![Arc::new(line)]) };
        // The tile, the line, its two points and four for each dash cut.
        let room = def.offsets_placed(xf, page).len() * (4 + 4 * cut);
        d.patterns.push(def);
        let lines = |limit: usize| {
            let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_tile_work(limit).run();
            let lines = ops.iter().any(|op| matches!(op, crate::scene::Op::Stroke { .. }));
            (lines, warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED))
        };
        assert_eq!(lines(room), (true, false), "{name}: they just fit");
        assert_eq!(lines(room - 1), (false, true), "{name}: one point too many");
    }
}

/// What the effects in brush art make in a pattern's tile counts toward the room for its tiles.
#[test]
fn the_effects_in_brush_art_count_toward_the_tiles_limit() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    let page = Rect::new(0.0, 0.0, 80.0, 80.0);
    let warned = |copies: usize| {
        let mut art = path(shapes::rectangle(Rect::new(0.0, 0.0, 3.0, 3.0)), red(), Paint::None, 0.0);
        let params = format!(r#"{{"moveH": 0.1, "copies": {copies}}}"#).parse().unwrap();
        art.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
        let mut line = path(shapes::line(Point::new(2.0, 5.0), Point::new(7.0, 5.0)), Paint::None, red(), 1.0);
        line.appearance.stroke_mut().unwrap().brush = Some("Copies".into());
        let xf = Affine::IDENTITY;
        let mut d = doc_with(80.0, 80.0, vec![path(shapes::rectangle(page), Paint::Pattern { pattern: "tile".into(), xf }, Paint::None, 0.0)]);
        vectorcraft_brush::store(&mut d, &[Brush { name: "Copies".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        let def = PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("tile", vec![Arc::new(line)]) };
        // Room in each tile for a few squares of one object and four points, not for fifty.
        let room = def.offsets_placed(xf, page).len() * 60;
        d.patterns.push(def);
        let (_, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_tile_work(room).run();
        warnings.iter().any(|w| w == vectorcraft_effects::TILES_TOO_DETAILED)
    };
    assert_eq!([0, 50].map(warned), [false, true]);
}

/// A 24 pt tile clipped to itself, red on its left half and white on its right: the striped
/// pattern of #3911.
fn stripes(name: &str, extra: Option<Node>) -> PatternDef {
    let cell = Rect::new(0.0, 0.0, 24.0, 24.0);
    let clip = Node::new(
        NodeId(0),
        NodeKind::Path { path: shapes::rectangle(cell), rule: craft_geom::FillRule::NonZero, live: None, clipping: true, guide: false },
    );
    let mut children = vec![
        Arc::new(clip),
        Arc::new(path(shapes::rectangle(Rect::new(0.0, 0.0, 12.0, 24.0)), red(), Paint::None, 0.0)),
        Arc::new(path(shapes::rectangle(Rect::new(12.0, 0.0, 24.0, 24.0)), Paint::solid(Color::rgb8(255, 255, 255)), Paint::None, 0.0)),
    ];
    children.extend(extra.map(Arc::new));
    let group = Node::new(NodeId(0), NodeKind::Group { children, clip: true });
    let mut def = PatternDef::new(name, vec![Arc::new(group)]);
    def.tile = cell;
    def
}

/// A 360 × 260 pt rectangle filled with `def`, turned 45°.
fn striped_doc(def: PatternDef) -> Document {
    let paint = Paint::Pattern { pattern: def.name.clone(), xf: Affine::rotate(std::f64::consts::FRAC_PI_4) };
    let mut d = doc_with(400.0, 300.0, vec![path(shapes::rectangle(Rect::new(20.0, 20.0, 380.0, 280.0)), paint, Paint::None, 0.0)]);
    d.patterns.push(def);
    d
}

fn fills(ops: &[crate::scene::Op]) -> Vec<(&craft_geom::BezPath, [u8; 3])> {
    ops.iter()
        .filter_map(|op| match op {
            crate::scene::Op::Fill { path, rgb, .. } => Some((path, *rgb)),
            _ => None,
        })
        .collect()
}

fn clips(ops: &[crate::scene::Op]) -> usize {
    ops.iter().filter(|op| matches!(op, crate::scene::Op::Clip { .. })).count()
}

/// Brush art that leaves its tile, by its live effects or by its size, lies on the tiles written before it, so
/// those tiles aren't merged. Brush art that stays in its tile is one shape for each part.
#[test]
fn pattern_tiles_with_brush_art_past_them_are_not_merged() {
    use vectorcraft_brush::{Brush, BrushKind, Scatter};
    for (size, moved, merged) in [(1.0, 0, true), (1.0, -10, false), (14.0, 0, false)] {
        let mut art = path(shapes::rectangle(Rect::new(0.0, 0.0, size, size)), red(), Paint::None, 0.0);
        if moved != 0 {
            let params = format!(r#"{{"moveH": {moved}}}"#).parse().unwrap();
            art.appearance.effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true }];
        }
        // Long enough for a 14 pt stamp, whose middle lies 7 pt from the start.
        let mut line = path(shapes::line(Point::new(1.0, 5.0), Point::new(9.0, 5.0)), Paint::None, red(), 1.0);
        line.appearance.stroke_mut().unwrap().brush = Some("Stamps".into());
        let over = path(shapes::rectangle(Rect::new(4.0, 4.0, 6.0, 6.0)), blue(), Paint::None, 0.0);
        let page = Rect::new(0.0, 0.0, 40.0, 40.0);
        let mut d = doc_with(40.0, 40.0, vec![path(shapes::rectangle(page), pattern("tile"), Paint::None, 0.0)]);
        vectorcraft_brush::store(&mut d, &[Brush { name: "Stamps".into(), kind: BrushKind::Scatter(Scatter { art, ..Default::default() }) }]);
        d.patterns.push(PatternDef { tile: Rect::new(0.0, 0.0, 10.0, 10.0), ..PatternDef::new("tile", vec![Arc::new(line), Arc::new(over)]) });
        let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        let blues = fills(&ops).iter().filter(|(_, rgb)| *rgb == [0, 0, 255]).count();
        assert_eq!(blues == 1, merged, "{size} pt stamps moved by {moved}: {blues} blue shapes, {warnings:?}");
        assert!(fills(&ops).iter().any(|(_, rgb)| *rgb == [255, 0, 0]), "the stamps are drawn");
    }
}

/// #3911: a pattern whose tiles stay apart is written as one shape for each part of its tile,
/// clipped once to what it fills, instead of every tile's parts in a clip of their own.
#[test]
fn pattern_tiles_that_stay_apart_are_one_shape_for_each_part() {
    let d = striped_doc(stripes("stripes", None));
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    let f = fills(&ops);
    assert_eq!(f.iter().map(|(_, rgb)| *rgb).collect::<Vec<_>>(), [[255, 0, 0], [255, 255, 255]], "red, then white");
    assert_eq!(clips(&ops), 2, "the page's clip and one to the filled rectangle");
    // Every tile's half is in the merged shape: one figure for each tile, red and white alike.
    let figures = |bp: &craft_geom::BezPath| bp.elements().iter().filter(|e| matches!(e, kurbo::PathEl::MoveTo(_))).count();
    let tiles = d.pattern("stripes").unwrap().instances_in(Affine::rotate(std::f64::consts::FRAC_PI_4), Rect::new(20.0, 20.0, 380.0, 280.0)).len();
    assert!(tiles > 200, "{tiles} tiles");
    assert_eq!((figures(f[0].0), figures(f[1].0)), (tiles, tiles));
    assert!(warnings.iter().any(|w| w.contains("one shape for each part of the tile")), "{warnings:?}");
    // The EMF: two fills and one saved clip, about half the bytes the tiles took apart.
    let bytes = emf(&d).bytes;
    let k = kinds(&emf_records(&bytes));
    assert_eq!((count(&k, 62), count(&k, 33)), (2, 2), "FILLPATH and SAVEDC records");
}

/// The 9-slice guides of a symbol in a pattern's tile cut its instance at the size it has in the
/// pattern, whatever the scale the pattern is painted at: the corner scales with the pattern.
#[test]
fn nine_slice_symbols_in_tiles_are_cut_at_the_size_of_the_pattern() {
    for (in_tile, scale, corner) in [(1.0, 2.0, 20.0), (2.0, 0.5, 5.0)] {
        let paint = Paint::Pattern { pattern: "panels".into(), xf: Affine::scale(scale) };
        // Only the first tile reaches the shape.
        let mut d = doc_with(100.0, 100.0, vec![path(shapes::rectangle(Rect::new(1.0, 1.0, 60.0, 60.0)), paint, Paint::None, 0.0)]);
        let square = |side: f64, fill| Arc::new(path(shapes::rectangle(Rect::new(0.0, 0.0, side, side)), fill, Paint::None, 0.0));
        let art = Node::group(NodeId(0), vec![square(100.0, blue()), square(10.0, red())]);
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art: Arc::new(art) });
        d.set_symbol_nine_slice("Panel", Some(Default::default()));
        let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::scale(in_tile) });
        let mut def = PatternDef::new("panels", vec![Arc::new(instance)]);
        def.tile = Rect::new(0.0, 0.0, 100.0 * in_tile, 100.0 * in_tile);
        d.patterns.push(def);
        let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        let boxes: Vec<_> = fills(&ops).into_iter().filter(|(_, rgb)| *rgb == [255, 0, 0]).map(|(path, _)| path.control_box()).collect();
        assert!(boxes.len() == 1 && (boxes[0].x1 - corner).abs() < 1e-6, "{in_tile} in the tile, painted at {scale}: {boxes:?}");
    }
}

/// An envelope around a stretched instance of a symbol with 9-slice guides, whose gradient crosses
/// them, writes the gradient once in a format that does not clip, and in clipped cells in one that does.
#[test]
fn an_envelope_writes_9_sliced_art_once_without_clipping() {
    use vectorcraft_color::GradientKind;
    use vectorcraft_doc::EnvelopeKind;
    let square = |r: Rect, fill| path(shapes::rectangle(r), fill, Paint::None, 0.0);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb8(0, 0, 255))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let instance = NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::new([3.0, 0.0, 0.0, 1.0, 50.0, 100.0]) };
    // The red rectangle gives the envelope its size.
    let content = vec![Arc::new(square(Rect::new(50.0, 100.0, 350.0, 200.0), red())), Arc::new(Node::new(NodeId(0), instance))];
    let kind = Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 });
    let frame = Box::new(Affine::IDENTITY);
    let envelope = NodeKind::Envelope { content, kind, frame, options: Default::default(), fidelity: 50.0, editing: false };
    let mut d = doc_with(400.0, 300.0, vec![Node::new(NodeId(0), envelope)]);
    let art = Arc::new(square(Rect::new(0.0, 0.0, 100.0, 100.0), gradient));
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "Panel".into(), art });
    d.set_symbol_nine_slice("Panel", Some(Default::default()));
    let written = |clipping| crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run().0;
    let whole = written(false);
    let colors: Vec<_> = fills(&whole).into_iter().map(|(_, rgb)| rgb).collect();
    assert_eq!(colors.iter().filter(|rgb| **rgb != [255, 0, 0]).count(), 1, "{colors:?}");
    assert!(clips(&written(true)) > clips(&whole) + 1, "a clip for each cell");
}

/// An inline graphic with a stretched instance of a symbol whose gradient crosses its 9-slice guides
/// is written as the gradient once in a format that does not clip.
#[test]
fn an_inline_graphic_writes_9_sliced_art_once_without_clipping() {
    use vectorcraft_color::GradientKind;
    let style = CharStyle { fill: red(), ..CharStyle::default() };
    let mut t = TextObject::point(Point::new(50.0, 150.0), "H", style.clone());
    t.runs.push(vectorcraft_doc::TextRun::inline(vectorcraft_doc::InlineArt::new("Holder"), style));
    let mut d = doc_with(400.0, 300.0, vec![Node::new(NodeId(0), NodeKind::Text(Box::new(t)))]);
    let stops = vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb8(0, 0, 255))];
    let gradient = Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(GradientKind::Linear, stops))));
    let panel = path(shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), gradient, Paint::None, 0.0);
    let holder = NodeKind::SymbolInstance { symbol: "Panel".into(), xf: Affine::new([3.0, 0.0, 0.0, 1.0, 0.0, 0.0]) };
    for (name, art) in [("Panel", panel), ("Holder", Node::new(NodeId(0), holder))] {
        d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: name.into(), art: Arc::new(art) });
    }
    d.set_symbol_nine_slice("Panel", Some(Default::default()));
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, false).run();
    let colors: Vec<_> = fills(&ops).into_iter().map(|(_, rgb)| rgb).collect();
    assert_eq!(colors.iter().filter(|rgb| **rgb != [255, 0, 0]).count(), 1, "{colors:?}");
}

/// Art reaching past its tile overlaps the next tile's, so the tiles keep their own shapes and
/// clips, in paint order.
#[test]
fn pattern_art_past_its_tile_keeps_each_tile_apart() {
    let mut def = stripes("wide", None);
    // The tile is smaller than the art: neighbours overlap.
    def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
    let d = striped_doc(def);
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(fills(&ops).len() > 400, "{} fills", fills(&ops).len());
    assert!(clips(&ops) > 200, "each tile's clip stays");
    assert!(warnings.iter().any(|w| w.contains("one shape each")), "{warnings:?}");
}

/// The operations of an 80 × 80 page filled with a pattern of `art` in a 10 pt tile, painted
/// through `xf`.
fn tiled_ops(art: Node, xf: Affine) -> Vec<crate::scene::Op> {
    let paint = Paint::Pattern { pattern: "lines".into(), xf };
    let mut d = doc_with(80.0, 80.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), paint, Paint::None, 0.0)]);
    let mut def = PatternDef::new("lines", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(def);
    crate::scene::Scene::new(&d, d.artboards[0].rect, true).run().0
}

/// A line 2 pt wide down the middle of a 10 pt tile.
fn tile_line() -> Node {
    path(shapes::line(Point::new(5.0, 0.0), Point::new(5.0, 10.0)), Paint::None, red(), 2.0)
}

/// The canvas draws a tile's art under the pattern's placement, its strokes included: a pen in a
/// tile drawn four times as large is four times as wide, its dashes four times as long.
#[test]
fn the_strokes_of_a_scaled_pattern_take_its_scale() {
    use craft_geom::kurbo::Shape;
    let mut line = tile_line();
    line.appearance.stroke_mut().unwrap().dash = Some(Dash { pattern: vec![3.0, 2.0], offset: 1.0, align_corners: false });
    let ops = tiled_ops(line, Affine::scale(4.0));
    // Not the ones of the tiles around the page, which reach it only by their boxes.
    let page = Rect::new(0.0, 0.0, 80.0, 80.0);
    let strokes: Vec<_> = ops
        .iter()
        .filter_map(|op| match op {
            crate::scene::Op::Stroke { path, pen } => Some((path.bounding_box(), pen)),
            _ => None,
        })
        .filter(|(b, _)| page.contains(b.center()))
        .collect();
    assert_eq!(strokes.len(), 4);
    for (b, pen) in &strokes {
        assert!((pen.width - 8.0).abs() < 1e-9 && (b.height() - 40.0).abs() < 1e-9, "{b:?}, {pen:?}");
        assert_eq!(pen.dash, Some(Dash { pattern: vec![12.0, 8.0], offset: 4.0, align_corners: false }));
    }
    assert!(strokes.iter().any(|(b, _)| (b.x0 - 20.0).abs() < 1e-9) && strokes.iter().any(|(b, _)| (b.x0 - 60.0).abs() < 1e-9));
}

/// A tile of 100,000,000 pt drawn at a very small scale is as large on the page as any other.
#[test]
fn a_pattern_at_a_very_small_scale_is_written_as_its_tiles() {
    let line = path(shapes::line(Point::new(5e7, 0.0), Point::new(5e7, 1e8)), Paint::None, red(), 2e7);
    let paint = Paint::Pattern { pattern: "huge".into(), xf: Affine::scale(4e-7) };
    let mut d = doc_with(80.0, 80.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 80.0, 80.0)), paint, Paint::None, 0.0)]);
    let mut def = PatternDef::new("huge", vec![Arc::new(line)]);
    def.tile = Rect::new(0.0, 0.0, 1e8, 1e8);
    d.patterns.push(def);
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    for x in [20.0, 60.0] {
        let drawn = |op: &crate::scene::Op| match op {
            crate::scene::Op::Stroke { path, pen } => {
                let b = craft_geom::kurbo::Shape::bounding_box(path);
                (b.x0 - x).abs() < 1e-6 && b.y0.abs() < 1e-6 && (b.y1 - 40.0).abs() < 1e-6 && (pen.width - 8.0).abs() < 1e-6
            }
            _ => false,
        };
        assert!(ops.iter().any(drawn), "the line at {x}: {ops:?}");
    }
}

/// No pen draws a stroke that is wider in one direction than in another, so one in a tile that is
/// stretched is its outline, filled.
#[test]
fn the_strokes_of_a_stretched_pattern_are_its_stretched_outlines() {
    use craft_geom::kurbo::Shape;
    let ops = tiled_ops(tile_line(), Affine::scale_non_uniform(4.0, 1.0));
    assert!(!ops.iter().any(|op| matches!(op, crate::scene::Op::Stroke { .. })), "{ops:?}");
    let drawn = |x: f64| ops.iter().any(|op| matches!(op, crate::scene::Op::Fill { path, .. } if path.contains(Point::new(x, 25.0))));
    for x in [0.0, 40.0] {
        assert_eq!([14.0, 17.0, 23.0, 26.0].map(|at| drawn(x + at)), [false, true, true, false], "the tile at x = {x}");
    }
}

/// A gradient in a tile has the pixels its size on the page asks for, across and down.
#[test]
fn the_gradients_of_a_scaled_pattern_keep_the_resolution_of_the_page() {
    // An 8 pt square, placed 32 × 32 pt and 32 × 2 pt large at 72 ppi.
    for (xf, size, tiles) in [(Affine::scale(4.0), (32, 32), 4), (Affine::scale_non_uniform(4.0, 0.25), (32, 2), 64)] {
        let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
        let ops = tiled_ops(path(shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), grad, Paint::None, 0.0), xf);
        let images: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                crate::scene::Op::Image { image, xf, .. } => Some((image, xf)),
                _ => None,
            })
            .collect();
        assert_eq!(images.len(), tiles);
        for (image, xf) in images {
            let placed = xf.transform_rect_bbox(Rect::new(0.0, 0.0, f64::from(image.width), f64::from(image.height)));
            assert_eq!((image.width, image.height), size);
            assert!((placed.width() - 32.0).abs() < 1e-9 && (placed.x0 % 40.0 - 4.0).abs() < 1e-9, "{placed:?}");
        }
    }
}

/// A gradient is left out for its size on the page, not for that in a tile drawn at another scale.
#[test]
fn the_gradient_of_a_tiny_tile_is_written_at_its_size_on_the_page() {
    use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
    let linear = GradientPaint::new(Gradient::default());
    let mut freeform = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    let points = [(0.5e-10, Color::WHITE), (3.5e-10, Color::BLACK)].map(|(x, color)| FreeformPoint::new(Point::new(x, 2e-10), color));
    freeform.set_freeform(Freeform { points: points.to_vec(), ..Default::default() });
    // A square of 4e-10 pt, 40 pt large on the page or as small as it is.
    for (grad, scale, images) in [(&linear, 1e11, 1), (&linear, 1.0, 0), (&freeform, 1e11, 1), (&freeform, 1.0, 0)] {
        let grad = Paint::Gradient(Box::new(grad.clone()));
        let ops = tiled_ops(path(shapes::rectangle(Rect::new(0.0, 0.0, 4e-10, 4e-10)), grad, Paint::None, 0.0), Affine::scale(scale));
        let written: Vec<_> = ops
            .iter()
            .filter_map(|op| match op {
                crate::scene::Op::Image { image, .. } => Some(image),
                _ => None,
            })
            .collect();
        assert_eq!(written.len(), images, "drawn {scale} times as large");
        for image in written {
            // Its colors run from one side of the square to the other.
            let middle = (image.height / 2 * image.width) as usize;
            let red = |x: usize| image.rgba[4 * (middle + x)];
            assert!(red(0).abs_diff(red(image.width as usize - 1)) > 100, "{} to {}", red(0), red(image.width as usize - 1));
        }
    }
}

/// The outer band of an outside stroke lies past the box its freeform gradient is painted on: it
/// has the colors at the box's edge, as on the canvas, also beside a gradient point there and in a
/// tile drawn enlarged.
#[test]
fn a_freeform_gradient_past_its_box_has_the_colors_at_the_edge() {
    use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
    // A square with an outside stroke, `unit` points to the unit, its gradient's box from 10 to 150,
    // with a green point at `green` and a red one at `red`.
    let stroked = |unit: f64, green: f64, red: f64| {
        let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
        let points = [(green, Color::rgb8(0, 255, 0)), (red, Color::rgb8(255, 0, 0))];
        let points = points.map(|(x, color)| FreeformPoint::new(Point::new(x * unit, 80.0 * unit), color));
        g.set_freeform(Freeform { points: points.to_vec(), ..Default::default() });
        let square = shapes::rectangle(Rect::new(20.0 * unit, 20.0 * unit, 140.0 * unit, 140.0 * unit));
        let mut n = path(square, Paint::None, Paint::Gradient(Box::new(g)), 20.0 * unit);
        n.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
        n
    };
    // The box's edge is about as far from one point as from the other.
    let d = doc_with(200.0, 200.0, vec![stroked(1.0, -2.0, 24.0)]);
    let plain = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run().0;
    // The tile's square and its stroke are 64 points wide on the 80-point page. The canvas draws the
    // tile, 4e10 points wide there, at most 2,048 pixels wide, so the gradient has the fewest cells,
    // 8, and the center of the first, at 18.75, is halfway between the points.
    let tiny = tiled_ops(stroked(1e-10, 6.75, 30.75), Affine::scale(4e9));
    for (ops, drawn) in [(plain, "on the page"), (tiny, "in a tiny tile")] {
        let image = ops.iter().find_map(|o| if let crate::scene::Op::Image { image, .. } = o { Some(image) } else { None }).expect("an image");
        // The image covers the stroke, 160 units each way: a spot 2.5 units in from its left side.
        let (w, h) = (f64::from(image.width), f64::from(image.height));
        let at = ((h / 2.0) as usize * image.width as usize + (w * 2.5 / 160.0) as usize) * 4;
        let [red, green] = [image.rgba[at], image.rgba[at + 1]];
        // The field itself is nearly all green there.
        assert!(red.abs_diff(128) <= 40 && green.abs_diff(128) <= 40, "{drawn}: red {red}, green {green}");
    }
}

/// The canvas draws a tile at most 2,048 pixels wide, so the edge of a freeform gradient in a larger
/// one has the colors of larger cells than the gradient's size on the page asks for, and so has the
/// image.
#[test]
fn a_freeform_gradient_in_a_large_tile_has_the_edge_colors_of_the_canvas() {
    use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    // The gradient's box is 100 units wide from x 1. The canvas draws the tile at 2 pixels a unit, so
    // the box is 64 cells wide, and the center of the first is halfway between the points. At the
    // tile's size on the page it would be 256 cells wide.
    let points = [(1.0, Color::rgb8(0, 255, 0)), (2.5625, Color::rgb8(255, 0, 0))];
    g.set_freeform(Freeform { points: points.map(|(x, c)| FreeformPoint::new(Point::new(x, 8.0), c)).to_vec(), ..Default::default() });
    let art = path(shapes::rectangle(Rect::new(1.0, 1.0, 101.0, 101.0)), Paint::Gradient(Box::new(g)), Paint::None, 0.0);
    let mut def = PatternDef::new("large", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 1024.0, 1024.0);
    let paint = Paint::Pattern { pattern: "large".into(), xf: Affine::scale(8.0) };
    let mut d = doc_with(100.0, 100.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), paint, Paint::None, 0.0)]);
    d.patterns.push(def);
    let ops = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run().0;
    let image = ops.iter().find_map(|o| if let crate::scene::Op::Image { image, xf, .. } = o { Some((image, xf)) } else { None });
    let (image, xf) = image.expect("an image");
    let at = xf.inverse() * Point::new(11.5, 64.5);
    let at = (at.y as usize * image.width as usize + at.x as usize) * 4;
    let [red, green] = [image.rgba[at], image.rgba[at + 1]];
    // The field itself is nearly all green there.
    assert!(red.abs_diff(128) <= 24 && green.abs_diff(128) <= 24, "red {red}, green {green}");
}

/// The canvas rounds the scale it draws a tile at up to a power of two, so the edge of a freeform
/// gradient in the tile has the colors of smaller cells than the gradient's size on the page asks
/// for, and so has the image.
#[test]
fn a_freeform_gradient_in_a_tile_has_the_edge_colors_of_the_scale_the_canvas_rounds_to() {
    use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    // The gradient's box is 40 units wide from x 8. The canvas draws the tile at 4 pixels a unit, so
    // the box is 64 cells wide, and the center of the first is halfway between the points. At the 3
    // pixels a unit the page asks for it would be 32 cells wide, the first centered on the red point.
    let points = [(8.0, Color::rgb8(0, 255, 0)), (8.625, Color::rgb8(255, 0, 0))];
    g.set_freeform(Freeform { points: points.map(|(x, c)| FreeformPoint::new(Point::new(x, 28.625), c)).to_vec(), ..Default::default() });
    let mut art = path(shapes::rectangle(Rect::new(12.0, 12.0, 44.0, 44.0)), Paint::None, Paint::Gradient(Box::new(g)), 8.0);
    art.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
    let mut def = PatternDef::new("rounded", vec![Arc::new(art)]);
    def.tile = Rect::new(0.0, 0.0, 200.0, 200.0);
    let paint = Paint::Pattern { pattern: "rounded".into(), xf: Affine::scale(1.5) };
    let mut d = doc_with(100.0, 100.0, vec![path(shapes::rectangle(Rect::new(0.0, 0.0, 100.0, 100.0)), paint, Paint::None, 0.0)]);
    d.patterns.push(def);
    let ops = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run().0;
    let image = ops.iter().find_map(|o| if let crate::scene::Op::Image { image, xf, .. } = o { Some((image, xf)) } else { None });
    let (image, xf) = image.expect("an image");
    // In the stroke's outer band, past the box.
    let at = xf.inverse() * Point::new(9.0, 43.0);
    let at = (at.y as usize * image.width as usize + at.x as usize) * 4;
    let [red, green] = [image.rgba[at], image.rgba[at + 1]];
    assert!(red.abs_diff(128) <= 24 && green.abs_diff(128) <= 24, "red {red}, green {green}");
}

/// In a CMYK document the canvas draws a gradient of Lab points in larger cells, so its colors past
/// the box come from farther in, and so do the image's. An RGB document keeps the smaller cells.
#[test]
fn lab_points_past_the_box_take_the_larger_cells_of_a_cmyk_document() {
    use vectorcraft_color::{Freeform, FreeformPoint, GradientKind};
    let mut g = GradientPaint::new(Gradient { kind: GradientKind::Freeform, ..Gradient::default() });
    // The gradient's box is 512 points wide from x 40: the center of its first cell is halfway
    // between the points in cells of 8 points, and beside the black one in cells of 2.
    let points = [(40.0, 0.0), (48.0, 100.0)].map(|(x, l)| FreeformPoint::new(Point::new(x, 296.0), Color::lab(l, 0.0, 0.0)));
    g.set_freeform(Freeform { points: points.to_vec(), ..Default::default() });
    let square = shapes::rectangle(Rect::new(60.0, 60.0, 532.0, 532.0));
    let mut n = path(square, Paint::None, Paint::Gradient(Box::new(g)), 40.0);
    n.appearance.stroke_mut().unwrap().align = vectorcraft_doc::StrokeAlign::Outside;
    let mut d = doc_with(600.0, 600.0, vec![n]);
    for (mode, lightness) in [(vectorcraft_doc::ColorMode::Cmyk, 50.0), (vectorcraft_doc::ColorMode::Rgb, 2.0)] {
        d.color_mode = mode;
        let ops = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run().0;
        let image = ops.iter().find_map(|o| if let crate::scene::Op::Image { image, .. } = o { Some(image) } else { None }).expect("an image");
        // The image covers the stroke, 20 to 572 pt each way.
        let along = |v: f64, n: u32| ((v - 20.0) / 552.0 * f64::from(n)) as usize;
        let at = (along(296.0, image.height) * image.width as usize + along(30.0, image.width)) * 4;
        let (got, want) = (image.rgba[at], Color::lab(lightness, 0.0, 0.0).to_rgba8(1.0)[0]);
        assert!(got.abs_diff(want) <= 12, "{mode:?}: {got}, not {want}");
    }
}

/// Gradient tiles can't merge, so the tiles are written a second time: the gradient pixels of the
/// discarded pass go back to the budget, and every tile keeps its image.
#[test]
fn pattern_tiles_written_again_charge_their_gradients_once() {
    let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut def = PatternDef::new("grads", vec![Arc::new(path(shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), grad, Paint::None, 0.0))]);
    def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    let area = Rect::new(20.0, 20.0, 60.0, 60.0);
    let mut d = doc_with(100.0, 100.0, vec![path(shapes::rectangle(area), pattern("grads"), Paint::None, 0.0)]);
    d.patterns.push(def);
    let tiles = d.pattern("grads").unwrap().instances_in(Affine::IDENTITY, area).len();
    assert!(tiles >= 16, "{tiles} tiles");
    let images = |ops: &[crate::scene::Op]| ops.iter().filter(|o| matches!(o, crate::scene::Op::Image { .. })).count();
    // Each tile's gradient is 8 × 8 pixels at 72 ppi: room for every tile once.
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_gradient_pixels(tiles * 64).run();
    assert_eq!(images(&ops), tiles, "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("64,000,000 pixels")), "{warnings:?}");
}

/// The objects of the symbol instances in the discarded pass go back to the limit too.
#[test]
fn pattern_tiles_written_again_charge_their_symbols_once() {
    let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let placed = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::translate((15.0, 15.0)) });
    let tile = Rect::new(0.0, 0.0, 30.0, 30.0);
    // Only tiles whose art stays inside them are tried as merged shapes first.
    assert!(placed.visual_bounds().is_some_and(|b| tile.contains_rect(b)));
    let mut def = PatternDef::new("symbols", vec![Arc::new(placed)]);
    def.tile = tile;
    let area = Rect::new(30.0, 30.0, 150.0, 150.0);
    let mut d = doc_with(180.0, 180.0, vec![path(shapes::rectangle(area), pattern("symbols"), Paint::None, 0.0)]);
    d.patterns.push(def);
    let art = path(shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), grad, Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S0".into(), art: Arc::new(art) });
    let tiles = d.pattern("symbols").unwrap().instances_in(Affine::IDENTITY, area).len();
    assert!(tiles >= 16, "{tiles} tiles");
    // Room for the one object of every tile's instance, once.
    let used = vectorcraft_doc::MAX_SYMBOL_NODES - tiles as u64;
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_symbol_nodes(used).run();
    assert_eq!(ops.iter().filter(|o| matches!(o, crate::scene::Op::Image { .. })).count(), tiles, "{warnings:?}");
    assert!(!warnings.iter().any(|w| w == crate::scene::SYMBOLS_LEFT_OUT), "{warnings:?}");
}

/// Tiles tried as one shape include those whose art lies off the page. When their symbols take the room
/// of a tile on the page, the tiles are written again without them, and every tile on the page has its art.
#[test]
fn symbols_off_the_page_take_no_room_from_the_tiles_on_it() {
    use crate::scene::{Op, SYMBOLS_LEFT_OUT, Scene};
    let placed = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "S0".into(), xf: Affine::translate((15.0, 15.0)) });
    let mut def = PatternDef::new("symbols", vec![Arc::new(placed)]);
    def.tile = Rect::new(0.0, 0.0, 30.0, 30.0);
    // The tiles start at x -25, 5, 35 and 65. The art of the first ends 6 points left of the page.
    let page = Rect::new(0.0, 0.0, 94.0, 29.0);
    let xf = Affine::translate((-25.0, 0.0));
    let paint = Paint::Pattern { pattern: "symbols".into(), xf };
    let mut d = doc_with(94.0, 29.0, vec![path(shapes::rectangle(page), paint, Paint::None, 0.0)]);
    assert_eq!(def.offsets_placed(xf, page).len(), 4);
    d.patterns.push(def);
    let art = path(shapes::rectangle(Rect::new(-4.0, -4.0, 4.0, 4.0)), red(), Paint::None, 0.0);
    d.symbols.push(vectorcraft_doc::Symbol { dynamic: false, name: "S0".into(), art: Arc::new(art) });
    // How many fills there are, and whether an instance was left out: one shape with room for all four.
    for (left, fills, short) in [(4, 1, false), (3, 3, false), (2, 2, true)] {
        let used = vectorcraft_doc::MAX_SYMBOL_NODES - left;
        let (ops, warnings) = Scene::new(&d, d.artboards[0].rect, true).with_symbol_nodes(used).run();
        let written = ops.iter().filter(|op| matches!(op, Op::Fill { rgb: [255, 0, 0], .. })).count();
        let warned = warnings.iter().any(|w| w == SYMBOLS_LEFT_OUT);
        assert_eq!((written, warned), (fills, short), "room for {left}: {warnings:?}");
    }
}

/// The discarded pass also charges tiles whose art lies off the page. When the second pass leaves
/// those out and keeps every visible gradient as an image, the warnings from the discarded pass go too.
#[test]
fn pattern_tiles_written_again_drop_the_warnings_of_the_discarded_pass() {
    let grad = Paint::Gradient(Box::new(GradientPaint::new(Gradient::default())));
    let mut def = PatternDef::new("grads", vec![Arc::new(path(shapes::rectangle(Rect::new(1.0, 1.0, 9.0, 9.0)), grad, Paint::None, 0.0))]);
    def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    // The page ends half a point into the last column of tiles, whose art starts a point in.
    let area = Rect::new(0.0, 0.0, 100.5, 100.0);
    let mut d = doc_with(100.5, 100.0, vec![path(shapes::rectangle(area), pattern("grads"), Paint::None, 0.0)]);
    d.patterns.push(def);
    let tiles = d.pattern("grads").unwrap().instances_in(Affine::IDENTITY, area).len();
    let images = |ops: &[crate::scene::Op]| ops.iter().filter(|o| matches!(o, crate::scene::Op::Image { .. })).count();
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    let visible = images(&ops);
    assert!(visible > 0 && tiles > visible, "{tiles} tiles, {visible} visible");
    // Room for every visible tile's 8 × 8 image, and none for the off-page tiles as well.
    let (ops, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_gradient_pixels(visible * 64).run();
    assert_eq!(images(&ops), visible, "{warnings:?}");
    assert!(!warnings.iter().any(|w| w.contains("64,000,000 pixels") || w.contains("average of their stops")), "{warnings:?}");
}

/// A distorted Repeater that stays live in a pattern's tiles is reported while the tiles are written,
/// and not once the tiles are used up and the pattern is one color. An envelope that bends the tiles
/// makes them part of its own art, which is written either way.
#[test]
fn a_distorted_repeater_in_tiles_is_reported_only_where_the_tiles_are_written() {
    use vectorcraft_doc::{EnvelopeKind, RepeatKind, RepeatSpec, repeater::BoundaryDistortion};
    /// More tiles than the page shows.
    const MANY: usize = 10_000;
    let square = |side: f64, fill| path(shapes::rectangle(Rect::new(0.0, 0.0, side, side)), fill, Paint::None, 0.0);
    let mut spec = RepeatSpec::repeater(vec![Arc::new(square(2.0, red()))], Arc::new(square(8.0, Paint::None)));
    let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
    grid.distorted = true;
    let effects = vec![vectorcraft_doc::Effect { id: "distort.transform".into(), params: Default::default(), visible: true }];
    grid.boundary_distortion = Some(Box::new(BoundaryDistortion { outline: None, effects }));
    let mut def = PatternDef::new("Copies", vec![Arc::new(Node::new(NodeId(0), NodeKind::Repeat(spec)))]);
    def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    let tiled = || Arc::new(square(20.0, pattern("Copies")));
    let repeat = || Node::new(NodeId(0), NodeKind::Repeat(RepeatSpec::grid(vec![tiled()], 0.0, 0.0)));
    let bent = || {
        let kind = EnvelopeKind::Warp { style: "arc".into(), bend: 20.0, h: 0.0, v: 0.0, horizontal: true, version: 1 };
        let options = vectorcraft_doc::live::EnvelopeOptions { distort_appearance: true, distort_pattern_fills: true, ..Default::default() };
        let frame = Box::new(Affine::IDENTITY);
        Node::new(NodeId(0), NodeKind::Envelope { content: vec![tiled()], kind: Box::new(kind), frame, options, fidelity: 50.0, editing: false })
    };
    for (what, art, tiles, warned) in [
        ("a Grid Repeat with tiles left", repeat(), MANY, true),
        ("a Grid Repeat with no tiles left", repeat(), 0, false),
        ("an envelope that bends the tiles, with no tiles left", bent(), 0, true),
    ] {
        let mut d = doc_with(100.0, 100.0, vec![art]);
        d.patterns.push(def.clone());
        let (_, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).with_tiles(tiles).run();
        assert_eq!(warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED), warned, "{what}: {warnings:?}");
    }
}

/// A placed file whose baked art makes more objects than an expansion may is written as the file has
/// it, with a warning.
#[test]
fn a_placed_file_whose_baked_art_does_not_fit_is_written_as_the_file_has_it() {
    let squares = |fill: Paint, n| {
        let square = Arc::new(path(shapes::rectangle(Rect::new(10.0, 10.0, 20.0, 20.0)), fill, Paint::None, 0.0));
        Node::group(NodeId(0), vec![square; n])
    };
    let p = vectorcraft_doc::PlacedDocument {
        link: vectorcraft_doc::LinkInfo::new("squares.vectorcraft"),
        key: "metafile-baked-too-large".into(),
        bounding: false,
        page_box: Default::default(),
        width: 100.0,
        height: 100.0,
        xf: Affine::IDENTITY,
        placement: Default::default(),
    };
    let blob = ImageBlob::new("application/json", vec![48]);
    let read = (Document::new(100.0, 100.0), squares(red(), 1), Rect::new(0.0, 0.0, 100.0, 100.0));
    vectorcraft_doc::placed_document::prime(&p, blob.bytes.clone(), read);
    let mut d = doc_with(100.0, 100.0, vec![Node::new(NodeId(0), NodeKind::PlacedDocument(Box::new(p.clone())))]);
    d.images.insert(p.key.clone(), blob);
    let mut d = d.with_placed_art().into_owned();
    d.bake_placed_art(&p.key, squares(blue(), 200));
    for (room, reds, blues) in [(1_000, 0, 200), (150, 1, 0)] {
        let run = || crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
        let (ops, warnings) = vectorcraft_doc::live::with_generation_budget(room, run);
        let filled = |color: [u8; 3]| ops.iter().filter(|op| matches!(op, crate::scene::Op::Fill { rgb, .. } if *rgb == color)).count();
        assert_eq!((filled([255, 0, 0]), filled([0, 0, 255])), (reds, blues), "room for {room}");
        assert_eq!(warnings.iter().any(|w| w == vectorcraft_effects::REPEATER_UNDISTORTED), reds > 0, "room for {room}: {warnings:?}");
    }
}

/// An image in a pattern's tiles that can't be decoded still has its warning after the tiles are
/// written a second time, when the image comes from the cache of the first pass.
#[test]
fn pattern_tiles_written_again_keep_the_warning_of_an_undecoded_image() {
    let mut d = doc_with(100.0, 100.0, Vec::new());
    let broken = image_node(&mut d, b"not an image".to_vec(), 8, 8, Affine::translate((1.0, 1.0)));
    let mut def = PatternDef::new("broken", vec![Arc::new(broken)]);
    def.tile = Rect::new(0.0, 0.0, 10.0, 10.0);
    d.patterns.push(def);
    add(&mut d, path(shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), pattern("broken"), Paint::None, 0.0));
    let (_, warnings) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(warnings.iter().any(|w| w.contains("couldn't be decoded")), "{warnings:?}");
}

/// Hex tilings overlap their tiles' boxes, and a stroke may reach past a clip: both keep each
/// tile apart.
#[test]
fn hex_tilings_and_stroked_tiles_keep_each_tile_apart() {
    let mut hex = stripes("hex", None);
    hex.tile_type = vectorcraft_doc::TileType::HexByRow;
    let d = striped_doc(hex);
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(fills(&ops).len() > 400, "hex: {} fills", fills(&ops).len());

    let line = path(shapes::rectangle(Rect::new(4.0, 4.0, 20.0, 20.0)), Paint::None, blue(), 2.0);
    let d = striped_doc(stripes("stroked", Some(line)));
    let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
    assert!(fills(&ops).len() > 400 && clips(&ops) > 200, "stroked: {} fills, {} clips", fills(&ops).len(), clips(&ops));
}

/// A marked clipping path above the art it clips draws as one below that art does, with the
/// format's clips and without them.
#[test]
fn a_clipping_path_above_its_art_draws_the_same() {
    let clip = path(shapes::rectangle(Rect::new(20.0, 20.0, 60.0, 60.0)), red(), blue(), 2.0);
    let art = path(shapes::rectangle(Rect::new(30.0, 30.0, 90.0, 90.0)), Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut group = Node::group(NodeId(0), vec![Arc::new(clip), Arc::new(art)]);
    group.set_clips(true);
    let mut above = doc_with(200.0, 100.0, vec![group]);
    above.put_clipping_paths(vectorcraft_doc::ClippingPathAt::Top);
    assert_eq!(above.layers[0].children().unwrap()[0].clipping_path_index(), Some(1));
    let mut below = above.clone();
    below.put_clipping_paths(vectorcraft_doc::ClippingPathAt::First);
    for clipping in [true, false] {
        let ops = |d: &Document| format!("{:?}", crate::scene::Scene::new(d, d.artboards[0].rect, clipping).run());
        assert!(ops(&below).contains("[255, 0, 0]"), "the clipping path's fill is drawn, clipping={clipping}");
        assert_eq!(ops(&above), ops(&below), "clipping={clipping}");
    }
}

/// Frame paint survives empty glyph clips and stays outside nonempty glyph clips.
#[test]
fn review10_clip_frame_background_precedes_glyph_clip() {
    use crate::scene::Op;
    use kurbo::Shape as _;
    for content in ["", "H"] {
        for clipping in [true, false] {
            let frame = Rect::new(20.0, 20.0, 180.0, 90.0);
            let mut t = TextObject::point(Point::ZERO, content, CharStyle::default());
            t.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(frame) };
            t.type_path_paint = Some(Box::new(Appearance::basic(red(), blue(), 2.0)));
            let clip = Node::new(vectorcraft_doc::NodeId(1), NodeKind::Text(Box::new(t)));
            let mut group = Node::group(vectorcraft_doc::NodeId(2), vec![Arc::new(clip)]);
            group.set_clips(true);
            let d = doc_with(200.0, 100.0, vec![group]);
            let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, clipping).run();
            let red: Vec<_> = ops
                .iter()
                .enumerate()
                .filter_map(|(i, op)| match op {
                    Op::Fill { path, rgb: [255, 0, 0], .. } => Some((i, path)),
                    _ => None,
                })
                .collect();
            assert_eq!(red.len(), 1, "frame fill must paint once: {content:?}, clipping={clipping}");
            assert_eq!(red[0].1.bounding_box(), frame);
            assert!(matches!(ops.get(red[0].0 + 1), Some(Op::Stroke { .. })), "the frame stroke follows its fill");
            assert!(
                !ops[..red[0].0].iter().any(|op| matches!(op, Op::Clip { path, .. } if path.bounding_box() != d.artboards[0].rect)),
                "frame must precede the glyph clip"
            );
        }
    }
}

#[test]
fn pattern_merge_reports_lobe_fallbacks_only_from_retained_art() {
    use vectorcraft_effects::stroke::{record_raster_lobe_fallback, with_raster_lobe_fallbacks};

    let fill = Rect::new(0.0, 0.0, 200.0, 100.0);
    let mut d = doc_with(200.0, 100.0, vec![path(shapes::rectangle(fill), pattern("images"), Paint::None, 0.0)]);
    let ordinary = image_node(&mut d, png(4, 4, [0, 0, 0, 255]), 4, 4, Affine::translate((20.0, 20.0)));
    let tracked = image_node(&mut d, png(4, 4, [255, 0, 0, 255]), 4, 4, Affine::translate((150.0, 20.0)));
    let NodeKind::Image(im) = &tracked.kind else { panic!("expected an image") };
    let bytes = d.image_blob(im).unwrap().bytes.clone();
    let mut def = PatternDef::new("images", vec![Arc::new(ordinary.clone()), Arc::new(tracked)]);
    def.tile = fill;
    d.patterns.push(def);
    let left = Rect::new(0.0, 0.0, 100.0, 100.0);
    with_raster_lobe_fallbacks(|| {
        record_raster_lobe_fallback(&bytes);
        let outputs = export_regions(&d, &[left, fill], Kind::Emf).unwrap();
        for (out, expected) in outputs.iter().zip([false, true]) {
            assert!(out.warnings.iter().any(|w| w.contains("written as their tiles")), "{:?}", out.warnings);
            assert_eq!(out.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES), expected, "{:?}", out.warnings);
        }
    });

    let mut kept = path(shapes::rectangle(Rect::new(20.0, 30.0, 25.0, 35.0)), red(), Paint::None, 0.0);
    kept.extras_mut().baked_stroke_lobes = true;
    d.patterns[0].art = vec![Arc::new(kept.clone())];
    let out = export(&d, left, Kind::Emf).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("one shape for each part of the tile")), "{:?}", out.warnings);
    assert!(out.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES), "{:?}", out.warnings);

    // A report from earlier artwork survives a rejected trial.
    d.patterns[0].art = vec![Arc::new(ordinary)];
    kept.id = d.alloc_id();
    d.insert(Some(d.layers[0].id), 0, kept).unwrap();
    let out = export(&d, left, Kind::Emf).unwrap();
    assert!(out.warnings.iter().any(|w| w.contains("written as their tiles")), "{:?}", out.warnings);
    assert!(out.warnings.iter().any(|w| w == STROKE_OUTLINE_LOBES), "{:?}", out.warnings);
}

/// A CMYK image has the colors a fill of its inks has, through the document's profile. In an RGB
/// document an object that shows through the image's own profile has that one's colors, also next
/// to one that doesn't; a CMYK document shows both through its own.
#[test]
fn cmyk_images_have_the_colors_the_canvas_shows() {
    use vectorcraft_color::cms;
    let ink = [0, 204, 51, 0];
    let fogra = cms::icc_bytes(cms::FOGRA51_CMYK).unwrap();
    let inks = vectorcraft_doc::cmyk::Inks::new(2, 2, ink.repeat(4)).unwrap();
    let blob = ImageBlob::cmyk_tiff_with_icc(&inks, Some(&fogra)).unwrap();
    let [c, m, y, k] = ink.map(|v| f32::from(v) / 255.0);
    let own = cms::Cms::default().with_cmyk_icc(&fogra).unwrap().cmyk_to_srgb([c, m, y, k], false);
    let rgb8 = |c: [f32; 3]| c.map(|v| (v * 255.0).round() as u8);
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2);
    cms::with_active(Arc::new(cms::Cms::default()), || {
        let (fill, own) = (rgb8(Color::cmyk(c, m, y, k).to_rgb()), rgb8(own));
        assert!(!near(fill, own), "the profiles show the inks apart: {fill:?} {own:?}");
        for (mode, second) in [(vectorcraft_doc::ColorMode::Rgb, own), (vectorcraft_doc::ColorMode::Cmyk, fill)] {
            let mut d = Document::new(100.0, 100.0);
            d.color_mode = mode;
            for embedded in [false, true] {
                let mut n = image_node(&mut d, vec![], 2, 2, Affine::scale(20.0));
                let NodeKind::Image(im) = &n.kind else { panic!("an image") };
                d.images.insert(im.key.clone(), blob.clone());
                n.extras_mut().embedded_profile = embedded;
                add(&mut d, n);
            }
            let (ops, _) = crate::scene::Scene::new(&d, d.artboards[0].rect, true).run();
            let shown: Vec<[u8; 3]> = ops
                .iter()
                .filter_map(
                    |o| if let crate::scene::Op::Image { image, .. } = o { Some([image.rgba[0], image.rgba[1], image.rgba[2]]) } else { None },
                )
                .collect();
            assert_eq!(shown.len(), 2);
            assert!(near(shown[0], fill) && near(shown[1], second), "{mode:?}: {shown:?}, not {fill:?} and {second:?}");
        }
    });
}
