//! `document.exportPdf {compatibility: "1.3", flattenerPreset?, flattener?}`: a PDF 1.3 file has
//! no transparency (no soft masks, blend modes, constant opacity or transparency groups): it is
//! flattened with the chosen preset, and reads back looking like the canvas.

use craft_geom::Rect;
use serde_json::{Value, json};
use vectorcraft_render::Renderer;

use super::*;

include!("../../tests/support/cmd/fileio/tests_pdf13.rs");

#[test]
fn the_flattener_preset_and_options_apply() {
    let mut s = session();
    let images = |pdf: &[u8]| String::from_utf8_lossy(pdf).matches("/Subtype/Image").count();
    let p = |extra: Value| {
        let mut p = json!({"compatibility": "1.3", "preserveEditing": false});
        super::pdf::merge(&mut p, &extra);
        p
    };
    let (high, _) = export(&mut s, p(json!({})));
    let (default, _) = export(&mut s, p(json!({"flattenerPreset": "High Resolution"})));
    assert_eq!(high.len(), default.len(), "the default is High Resolution");
    let (low, _) = export(&mut s, p(json!({"flattenerPreset": "low"})));
    assert!(low.len() < high.len(), "lower resolution rasters");
    // All raster: one image a flattened group at most, and still flat.
    let (raster, _) = export(&mut s, p(json!({"flattener": {"balance": 0}})));
    assert!(images(&raster) >= 1 && transparency(&raster).is_empty());
    // A saved preset by name, through every PDF path; an unknown one is refused.
    s.execute("flattener.presets.save", &json!({"name": "All Raster", "preset": "high", "balance": 0})).unwrap();
    let (saved, _) = export(&mut s, p(json!({"flattenerPreset": "All Raster"})));
    assert_eq!(saved.len(), raster.len());
    let v = s
        .execute("document.export", &json!({"format": "pdf", "compatibility": "1.3", "flattenerPreset": "All Raster", "preserveEditing": false}))
        .unwrap();
    assert_eq!(vectorcraft_format::base64_decode(v["dataBase64"].as_str().unwrap()).unwrap().len(), raster.len());
    s.execute("pdf.preset.save", &json!({"name": "Old Press", "compatibility": "1.3", "flattenerPreset": "All Raster", "preserveEditing": false}))
        .unwrap();
    assert_eq!(export(&mut s, json!({"preset": "Old Press"})).0.len(), raster.len(), "a PDF preset keeps its flattener preset");
    assert!(s.execute("document.exportPdf", &p(json!({"flattenerPreset": "Nope"}))).is_err());
    // Other versions keep their transparency, whatever the preset.
    let (kept, warnings) = export(&mut s, json!({"flattenerPreset": "low", "compression": {"compressText": false}}));
    assert!(!transparency(&kept).is_empty() && !warnings.iter().any(|w| w.contains("flattened")));
}

/// The 1,100 bars across a page and the 1,100 down it have 4,840,000 pairs of edges with
/// overlapping bounds, more than an arrangement is built from (4,194,304), so the group has no
/// regions. Its image is opaque and clipped to the bars' outlines.
#[test]
fn art_too_complex_to_divide_is_an_opaque_clipped_image_without_a_soft_mask() {
    use craft_geom::{PathData, shapes};

    let bars = |across: bool| {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let r = if across { Rect::new(0.0, at, 550.0, at + 0.25) } else { Rect::new(at, 0.0, at + 0.25, 550.0) };
            shapes::rectangle(r).subpaths
        };
        PathData::new((0..1100).flat_map(bar).collect())
    };
    for (format, faded) in [
        (json!({"compatibility": "1.3"}), false),
        (json!({"compatibility": "1.3"}), true),
        (json!({"standard": "pdfX1a"}), false),
        (json!({"standard": "pdfX1a"}), true),
    ] {
        let mut s = see_through_over(vec![bars(true), bars(false)], faded);
        let mut p = format.clone();
        p["preserveEditing"] = json!(false);
        p["flattener"] = json!({"lineArtPpi": 72, "gradientPpi": 72});
        let (pdf, warnings) = export(&mut s, p);
        assert_eq!(transparency(&pdf), Vec::<&str>::new(), "{format}, faded {faded}");
        assert!(String::from_utf8_lossy(&pdf).contains("/Subtype/Image"), "{format}, faded {faded}: the bars are an image");
        assert_eq!(warnings.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), faded, "{format}: {warnings:?}");
        assert!(!warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{format}: {warnings:?}");
    }
}

/// The bars across and down in one path are too complex to resolve. Bars that wind opposite ways
/// leave the places where they cross open, which the image covers: the export says so. Bars that
/// all wind the same way have no such places.
#[test]
fn an_image_that_covers_gaps_in_its_art_is_noted() {
    use craft_geom::{PathData, shapes};

    for opposed in [true, false] {
        let bar = |i: u32| {
            let at = f64::from(i) * 0.5;
            let mut down = shapes::rectangle(Rect::new(at, 0.0, at + 0.25, 550.0));
            if opposed {
                down.reverse();
            }
            shapes::rectangle(Rect::new(0.0, at, 550.0, at + 0.25)).subpaths.into_iter().chain(down.subpaths)
        };
        let mut s = see_through_over(vec![PathData::new((0..1100).flat_map(bar).collect())], false);
        let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
        assert_eq!(transparency(&pdf), Vec::<&str>::new());
        assert_eq!(warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), opposed, "{warnings:?}");
    }
}

/// `r` as a black path of `doc`.
fn black_rect(doc: &mut vectorcraft_doc::Document, r: &[Rect]) -> vectorcraft_doc::Node {
    use vectorcraft_color::{Color, Paint};

    let path = craft_geom::PathData::new(r.iter().flat_map(|r| craft_geom::shapes::rectangle(*r).subpaths).collect());
    vectorcraft_doc::Node::path(doc.alloc_id(), path, vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0))
}

/// `n` under an opacity mask that shows it inside `r` alone.
fn shown_inside(doc: &mut vectorcraft_doc::Document, n: vectorcraft_doc::Node, r: &[Rect]) -> vectorcraft_doc::Node {
    let mut white = black_rect(doc, r);
    white.appearance.set_fill(vectorcraft_color::Paint::solid(vectorcraft_color::Color::WHITE));
    n.with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(white, true))))
}

/// Art that is drawn as an image and leaves parts of its bounds open: under an opacity mask, with an
/// effect, under a gradient without opacity, with a gradient with a clear middle, a mesh, a clip
/// group with a painted clipping path, a pattern fill, an image with see-through pixels and a
/// clipping path larger than its art, or in a knockout group. The opaque image leaves those parts
/// open too, so what is under it on the page shows.
#[test]
fn an_opaque_image_leaves_the_gaps_in_its_art_open() {
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{Effect, GradientMesh, ImageBlob, ImageObject, Knockout, MeshPoint, Node, NodeKind, PatternDef};

    let whole = [Rect::new(10.0, 10.0, 110.0, 50.0)];
    let ends = [Rect::new(10.0, 10.0, 40.0, 50.0), Rect::new(80.0, 10.0, 110.0, 50.0)];
    let png = {
        let raw = (0..64).flat_map(|i| [0, 120, 255, if i % 8 < 4 { 0 } else { 255 }]).collect();
        let layout = craft_image_codecs::ChannelLayout::Rgba;
        let pixels = craft_image_codecs::Image::from_raw(8, 8, layout, craft_image_codecs::SampleType::U8, raw).unwrap();
        craft_image_codecs::encode(&pixels, craft_image_codecs::Format::Png, &Default::default()).unwrap()
    };
    // Each art with a point it paints and a point it leaves open.
    for (what, painted, open) in [
        ("a masked rectangle", (20, 30), (60, 30)),
        ("a knockout group", (20, 30), (60, 30)),
        ("a blurred path", (25, 30), (60, 30)),
        ("a masked rectangle under a clear gradient", (20, 30), (60, 30)),
        ("a gradient with a clear middle", (14, 30), (60, 30)),
        ("a mesh", (60, 30), (14, 12)),
        ("a painted clipping path", (20, 30), (60, 30)),
        ("a pattern", (25, 25), (35, 35)),
        ("a see-through image", (90, 30), (30, 30)),
        ("a clipping path around less art", (20, 30), (60, 30)),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 120, "height": 60})).unwrap();
        s.edit("Add Art", |doc, _| {
            let mut n = match what {
                "a masked rectangle" => {
                    let n = black_rect(doc, &whole);
                    shown_inside(doc, n, &ends)
                }
                "a knockout group" => {
                    let under = black_rect(doc, &whole);
                    let over = black_rect(doc, &whole);
                    let over = shown_inside(doc, over, &ends);
                    let mut group = Node::group(doc.alloc_id(), vec![under.into(), over.into()]);
                    group.knockout = Knockout::On;
                    group
                }
                "a blurred path" => {
                    let mut n = black_rect(doc, &ends);
                    n.appearance.effects.push(Effect { id: "blur.gaussian".into(), params: json!({"radius": 1}), visible: true });
                    n
                }
                "a masked rectangle under a clear gradient" => {
                    let masked = black_rect(doc, &whole);
                    let masked = shown_inside(doc, masked, &ends);
                    let clear = |at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) };
                    let gradient = Gradient::new(GradientKind::Linear, vec![clear(0.0), clear(1.0)]);
                    let mut over = black_rect(doc, &whole);
                    over.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
                    Node::group(doc.alloc_id(), vec![masked.into(), over.into()])
                }
                "a gradient with a clear middle" => {
                    let clear = |at| GradientStop { opacity: 0.0, ..GradientStop::new(at, Color::BLACK) };
                    let gradient = Gradient::new(
                        GradientKind::Linear,
                        vec![GradientStop::new(0.0, Color::BLACK), clear(0.3), clear(0.7), GradientStop::new(1.0, Color::BLACK)],
                    );
                    let mut n = black_rect(doc, &whole);
                    n.appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(gradient))));
                    n
                }
                "a mesh" => {
                    // The top, right, left and bottom corners of a diamond.
                    let points = [(60.0, 10.0), (110.0, 30.0), (10.0, 30.0), (60.0, 50.0)]
                        .map(|(x, y)| MeshPoint::new(craft_geom::Point::new(x, y), Color::BLACK, 1.0, Default::default()));
                    Node::new(doc.alloc_id(), NodeKind::Mesh(GradientMesh { rows: 1, cols: 1, points: points.to_vec() }))
                }
                "a painted clipping path" => {
                    let children = vec![black_rect(doc, &ends).into(), black_rect(doc, &whole).into()];
                    Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true })
                }
                "a pattern" => {
                    let mut tile = PatternDef::new("Tile", vec![black_rect(doc, &[Rect::new(0.0, 0.0, 10.0, 10.0)]).into()]);
                    tile.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
                    doc.patterns.push(tile);
                    let mut n = black_rect(doc, &whole);
                    n.appearance.set_fill(Paint::Pattern { pattern: "Tile".into(), xf: Default::default() });
                    n
                }
                "a see-through image" => {
                    doc.images.insert("half".into(), ImageBlob::new("image/png", png.clone()));
                    let image = ImageObject {
                        key: "half".into(),
                        width: 8,
                        height: 8,
                        xf: craft_geom::Affine::translate((10.0, 10.0)) * craft_geom::Affine::scale_non_uniform(12.5, 5.0),
                        link: None,
                        placement: Default::default(),
                        pixels: None,
                    };
                    Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)))
                }
                _ => {
                    let mut clip = black_rect(doc, &whole);
                    clip.appearance.set_fill(Paint::None);
                    let children = vec![clip.into(), black_rect(doc, &ends).into()];
                    Node::new(doc.alloc_id(), NodeKind::Group { children, clip: true })
                }
            };
            n.opacity = 0.5;
            let layer = doc.default_layer().unwrap();
            doc.insert(Some(layer), 0, n)?;
            Ok(())
        })
        .unwrap();
        for format in [json!({"compatibility": "1.3"}), json!({"standard": "pdfX1a"})] {
            let mut p = format.clone();
            p["preserveEditing"] = json!(false);
            p["flattener"] = json!({"lineArtPpi": 72, "gradientPpi": 72, "balance": 0});
            let (pdf, warnings) = export(&mut s, p);
            assert_eq!(transparency(&pdf), Vec::<&str>::new(), "{what}, {format}");
            assert!(!warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{what}, {format}: {warnings:?}");
            let mut read = Session::new();
            read.execute("document.open", &json!({"name": "gaps.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)})).unwrap();
            let page = Renderer::new().render_region(&read.doc().unwrap().doc, Rect::new(0.0, 0.0, 120.0, 60.0), 1.0, false);
            assert_eq!(page.pixel(painted.0, painted.1)[3], 255, "{what}, {format}: the art is opaque");
            assert_eq!(page.pixel(open.0, open.1)[3], 0, "{what}, {format}: the gap is open");
        }
    }
}

/// A mask that hides all of the art leaves nothing to draw, so the file has no image.
#[test]
fn art_that_its_mask_hides_leaves_no_opaque_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 120, "height": 60})).unwrap();
    s.edit("Add Art", |doc, _| {
        let r = [Rect::new(10.0, 10.0, 110.0, 50.0)];
        let mask = black_rect(doc, &r);
        let n = black_rect(doc, &r).with_mask(Some(Box::new(vectorcraft_doc::OpacityMask::new(mask, true))));
        let layer = doc.default_layer().unwrap();
        doc.insert(Some(layer), 0, n)?;
        Ok(())
    })
    .unwrap();
    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(!String::from_utf8_lossy(&pdf).contains("/Subtype/Image"), "black in the mask hides the rectangle");
    assert!(!warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{warnings:?}");
}

/// The 160,000 separate squares under a mask have 640,000 corners, more than the image is clipped to:
/// it covers the gaps between them, and the export says so.
#[test]
fn an_image_with_too_many_gaps_to_leave_open_is_noted() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 1600, "height": 1600})).unwrap();
    s.edit("Add Squares", |doc, _| {
        let at = |i: u32| (f64::from(i % 400) * 4.0, f64::from(i / 400) * 4.0);
        let squares: Vec<Rect> = (0..160_000).map(at).map(|(x, y)| Rect::new(x, y, x + 2.0, y + 2.0)).collect();
        let n = black_rect(doc, &squares);
        let n = shown_inside(doc, n, &[Rect::new(0.0, 0.0, 1600.0, 1600.0)]);
        let layer = doc.default_layer().unwrap();
        doc.insert(Some(layer), 0, n)?;
        Ok(())
    })
    .unwrap();
    let (pdf, warnings) = export(&mut s, json!({"compatibility": "1.3", "preserveEditing": false, "flattener": {"lineArtPpi": 72}}));
    assert_eq!(transparency(&pdf), Vec::<&str>::new());
    assert!(warnings.iter().any(|w| w == crate::cmd::flatten::GAPS_COVERED), "{warnings:?}");
}

#[test]
fn pdf_1_3_files_are_encrypted_with_40_bit_rc4_and_can_be_linearised() {
    let mut s = session();
    let (pdf, warnings) = export(
        &mut s,
        json!({"compatibility": "1.3", "fastWebView": true, "thumbnails": true, "security": {"openPassword": "open", "permissionsPassword": "owner", "plaintextMetadata": false}}),
    );
    assert!(pdf.starts_with(b"%PDF-1.3") && warnings.iter().all(|w| !w.contains("metadata")), "{warnings:?}");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("/V 1/R 2/Length 40") && text.contains("/Linearized 1") && text.contains("/Thumb "));
    for password in ["open", "owner"] {
        s.execute("file.close", &json!({})).unwrap();
        s.execute("document.open", &json!({"dataBase64": vectorcraft_format::base64_encode(&pdf), "name": "old.pdf", "password": password})).unwrap();
        assert_eq!(s.doc().unwrap().doc.artboards.len(), 1, "{password}");
    }
    assert!(
        s.execute("document.open", &json!({"dataBase64": vectorcraft_format::base64_encode(&pdf), "name": "old.pdf", "password": "nope"})).is_err()
    );
}
