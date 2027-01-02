//! What envelopes distort: the envelope's own frame under transforms, images (a raster mesh warp),
//! symbols, linear gradients, pattern fills, strokes and effects (Distort Appearance).

use std::sync::Arc;

use craft_geom::{Affine, Point, Rect, shapes};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Gradient, GradientPaint, Paint};
use vectorcraft_doc::live::EnvelopeOptions;
use vectorcraft_doc::{AppearanceItem, Node, NodeKind, PatternDef, Symbol};
use vectorcraft_render::effects;

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    s
}

fn id_of(v: &Value) -> NodeId {
    NodeId(v["id"].as_u64().unwrap())
}

fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).unwrap().clone()
}

fn sel(s: &mut Session, ids: &[NodeId]) {
    s.execute("select.set", &json!({"ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()})).unwrap();
}

/// A 200×100 rectangle at (100, 100), filled red, no stroke.
fn rect(s: &mut Session) -> NodeId {
    let a = id_of(&s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 200, "height": 100})).unwrap());
    s.edit("red", |d, _| {
        d.node_mut(a).unwrap().appearance = vectorcraft_doc::Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0).into();
        Ok(())
    })
    .unwrap();
    a
}

/// Envelope the selection with an arch warp (`bend` %) and `options` → the envelope.
fn arch(s: &mut Session, bend: f64, options: Value) -> NodeId {
    let e = id_of(&s.execute("object.envelope.makeWithWarp", &json!({"style": "arch", "bend": bend})).unwrap());
    s.execute("object.envelope.options", &options).unwrap();
    e
}

/// The envelope evaluated as the canvas and the exporters do.
fn evaluated(s: &Session, e: NodeId) -> Vec<Node> {
    effects::expand_live(Some(&s.doc().unwrap().doc), &node(s, e))
}

fn anchors(nodes: &[Node]) -> Vec<Point> {
    let mut v = vec![];
    for n in nodes {
        n.walk(&mut |c| v.extend(c.path_data().into_iter().flat_map(|p| p.anchors().map(|(_, _, a)| a.p))));
    }
    v
}

fn frame(s: &Session, e: NodeId) -> Affine {
    match node(s, e).kind {
        NodeKind::Envelope { frame, .. } => *frame,
        k => panic!("{k:?}"),
    }
}

/// Regression: rotating a warp envelope rotated its content and re-warped it along the page axes.
#[test]
fn a_rotated_warp_envelope_turns_with_its_warp() {
    let mut s = session();
    let a = rect(&mut s);
    sel(&mut s, &[a]);
    let e = arch(&mut s, 50.0, json!({}));
    let before = anchors(&evaluated(&s, e));
    let c = Point::new(200.0, 150.0);
    s.execute("object.rotate", &json!({"angle": 90, "origin": [c.x, c.y]})).unwrap();
    let after = anchors(&evaluated(&s, e));
    let turn = Affine::rotate_about(-std::f64::consts::FRAC_PI_2, c);
    assert_eq!(before.len(), after.len());
    for (p, q) in before.iter().zip(&after) {
        assert!((turn * *p).distance(*q) < 1e-6, "{:?} vs {q:?}", turn * *p);
    }
    assert_ne!(frame(&s, e), Affine::IDENTITY);
    // Turning back squares the frame with the page again; a plain move or scale never tilts it.
    s.execute("object.rotate", &json!({"angle": -90, "origin": [c.x, c.y]})).unwrap();
    assert_eq!(frame(&s, e), Affine::IDENTITY);
    s.execute("object.scale", &json!({"sx": 150, "sy": 50})).unwrap();
    assert_eq!(frame(&s, e), Affine::IDENTITY);
    // A reflection keeps a frame: the arch flips with the art.
    s.execute("object.reflect", &json!({"axis": "horizontal"})).unwrap();
    let flipped = anchors(&evaluated(&s, e));
    let b = node(&s, e).geometric_bounds().unwrap();
    assert!(flipped.iter().any(|p| p.y > b.y1 - 1.0) && frame(&s, e) != Affine::IDENTITY);
}

#[test]
fn the_frame_round_trips_natively() {
    let mut s = session();
    let a = rect(&mut s);
    sel(&mut s, &[a]);
    let e = arch(&mut s, 50.0, json!({}));
    s.execute("object.rotate", &json!({"angle": 30})).unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(back.node(e), d.node(e));
    let mut old = serde_json::to_value(node(&s, e)).unwrap();
    old["kind"].as_object_mut().unwrap().remove("frame");
    let n: Node = serde_json::from_value(old).unwrap();
    assert!(matches!(n.kind, NodeKind::Envelope { frame, .. } if frame == Box::new(Affine::IDENTITY)), "older envelopes stand square to the page");
}

/// A selected embedded 40×40 pt red image at (100, 100).
fn red_image(s: &mut Session) -> NodeId {
    let img = image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 0, 0, 255]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.edit("Place", |d, sel| {
        d.images.insert("pic".into(), vectorcraft_doc::ImageBlob::png(png));
        let id = d.alloc_id();
        let xf = Affine::translate((100.0, 100.0)) * Affine::scale(10.0);
        let im = vectorcraft_doc::ImageObject { key: "pic".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn images_bend_as_a_raster_mesh_warp() {
    let mut s = session();
    let im = red_image(&mut s);
    sel(&mut s, &[im]);
    let e = arch(&mut s, 80.0, json!({}));
    let out = evaluated(&s, e);
    let mut pieces = 0;
    out[0].walk(&mut |c| pieces += matches!(c.kind, NodeKind::Image(_)) as usize);
    assert!(pieces >= 32, "{pieces} pieces");
    // The arch lifts the image's middle above its top edge, not its corners.
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    let b = node(&s, e).geometric_bounds().unwrap();
    assert!(b.y0 < 95.0, "{b:?}");
    let mid = img.pixel(120, 97);
    assert!(mid[0] > 200 && mid[1] < 60, "the middle rose: {mid:?}");
    assert!(img.pixel(101, 95)[1] > 200, "the corner stayed: {:?}", img.pixel(101, 95));
    // The pieces export as clipped images, bent in the SVG too.
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap()["dataBase64"].as_str().unwrap().to_string();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(&svg).unwrap()).unwrap();
    assert!(svg.matches("<use").count() >= 32 && svg.contains("clip"), "{}", &svg[..svg.len().min(400)]);
    assert_eq!(svg.matches("<image").count(), 1, "the pieces share the image's pixels");
}

#[test]
fn a_colorized_image_keeps_its_color_in_an_envelope() {
    let mut s = session();
    let img = image::GrayImage::from_pixel(4, 4, image::Luma([0]));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = image::DynamicImage::ImageLuma8(img);
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let im = s
        .edit("Place", |d, sel| {
            d.images.insert("gray".into(), vectorcraft_doc::ImageBlob::png(png));
            let id = d.alloc_id();
            let xf = Affine::translate((100.0, 100.0)) * Affine::scale(10.0);
            let im =
                vectorcraft_doc::ImageObject { key: "gray".into(), width: 4, height: 4, xf, link: None, placement: Default::default(), pixels: None };
            d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [im.0]})).unwrap();
    sel(&mut s, &[im]);
    arch(&mut s, 80.0, json!({}));
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true);
    // The black pixels draw in the fill color, in the bent shape.
    let mid = img.pixel(120, 97);
    assert!(mid[0] > 200 && mid[1] < 60 && mid[2] < 60, "the middle rose, red: {mid:?}");
    let inside = img.pixel(120, 120);
    assert!(inside[0] > 200 && inside[1] < 60 && inside[2] < 60, "red inside: {inside:?}");
}

/// A selected embedded 2×2 image, 80×80 pt at (100, 100): a red column left of a blue one.
fn two_color_image(s: &mut Session) -> NodeId {
    let img = image::RgbaImage::from_fn(2, 2, |x, _| if x == 0 { image::Rgba([255, 0, 0, 255]) } else { image::Rgba([0, 0, 255, 255]) });
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    s.edit("Place", |d, sel| {
        d.images.insert("two".into(), vectorcraft_doc::ImageBlob::png(png));
        let id = d.alloc_id();
        let xf = Affine::translate((100.0, 100.0)) * Affine::scale(40.0);
        let im = vectorcraft_doc::ImageObject { key: "two".into(), width: 2, height: 2, xf, link: None, placement: Default::default(), pixels: None };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

/// The pixels well inside the image's frame (the clip edges left out) that are a mix of its red
/// and blue rather than one of them.
fn mixed_pixels(s: &Session) -> usize {
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, Rect::new(110.0, 110.0, 170.0, 170.0), 2.0, true);
    let mut mixed = 0;
    for y in 0..img.height {
        for x in 0..img.width {
            let p = img.pixel(x, y);
            mixed += (p[0] > 40 && p[2] > 40) as usize;
        }
    }
    mixed
}

#[test]
fn anti_alias_off_draws_distorted_images_without_smoothing() {
    let mut s = session();
    let im = two_color_image(&mut s);
    sel(&mut s, &[im]);
    let e = arch(&mut s, 2.0, json!({}));
    let smooth = mixed_pixels(&s);
    assert!(smooth > 400, "with Anti-Alias on the colors blend where the pixels meet: {smooth}");
    s.execute("object.envelope.options", &json!({"antiAlias": false})).unwrap();
    let mut pieces = 0;
    for n in evaluated(&s, e) {
        n.walk(&mut |c| pieces += (matches!(c.kind, NodeKind::Image(_)) && c.extras().pixelated) as usize);
    }
    assert!(pieces >= 32, "{pieces} pixelated pieces");
    let hard = mixed_pixels(&s);
    assert!(hard * 50 < smooth, "with Anti-Alias off each pixel is red or blue: {hard} mixed of {smooth}");
    // The SVG asks viewers not to smooth the pieces either.
    let svg = |s: &mut Session| {
        let b64 = s.execute("document.export", &json!({"format": "svg"})).unwrap()["dataBase64"].as_str().unwrap().to_string();
        String::from_utf8(vectorcraft_format::base64_decode(&b64).unwrap()).unwrap()
    };
    assert!(svg(&mut s).matches("image-rendering").count() >= 32);
    s.execute("object.envelope.options", &json!({"antiAlias": true})).unwrap();
    assert!(!svg(&mut s).contains("image-rendering"));
    s.execute("object.envelope.options", &json!({"antiAlias": false})).unwrap();
    // Expanded, the pieces keep it through a native save.
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    let mut kept = 0;
    back.walk(|c| kept += (matches!(c.kind, NodeKind::Image(_)) && c.extras().pixelated) as usize);
    assert_eq!(kept, pieces);
}

#[test]
fn pixelated_image_is_not_smoothed_by_envelope_anti_alias() {
    // Baseline: a normal image is smoothed when envelope Anti-Alias is on.
    let mut baseline = session();
    let im = two_color_image(&mut baseline);
    sel(&mut baseline, &[im]);
    arch(&mut baseline, 2.0, json!({"antiAlias": true}));
    let smooth = mixed_pixels(&baseline);
    assert!(smooth > 400, "expected interpolated colors: {smooth}");

    // Set Pixelated on the source image, keeping envelope Anti-Alias on.
    let mut s = session();
    let im = two_color_image(&mut s);
    s.edit("Set image pixelated", |d, _| {
        d.node_mut(im).unwrap().extras_mut().pixelated = true;
        Ok(())
    })
    .unwrap();

    sel(&mut s, &[im]);
    let e = arch(&mut s, 2.0, json!({"antiAlias": true}));

    // Every generated image piece must inherit the Pixelated setting.
    let (mut images, mut pixelated_images) = (0, 0);
    for n in evaluated(&s, e) {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Image(_)) {
                images += 1;
                pixelated_images += c.extras().pixelated as usize;
            }
        });
    }

    assert!(images >= 32, "expected image pieces: {images}");
    assert_eq!(pixelated_images, images, "all image pieces must remain Pixelated");

    // The rendered image must retain sharp pixel boundaries.
    let hard = mixed_pixels(&s);
    assert!(hard * 50 < smooth, "Pixelated source should not be smoothed: {hard} mixed pixels vs {smooth}");
}

fn clip_groups_in(nodes: &[Node]) -> usize {
    let mut n = 0;
    for c in nodes {
        c.walk(&mut |c| n += matches!(c.kind, NodeKind::Group { clip: true, .. }) as usize);
    }
    n
}

#[test]
fn transparency_masks_distorted_images_instead_of_clipping_them() {
    let mut s = session();
    let im = red_image(&mut s);
    sel(&mut s, &[im]);
    let e = arch(&mut s, 80.0, json!({}));
    let region = Rect::new(80.0, 60.0, 160.0, 160.0);
    let clipped = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 2.0, true);
    assert!(clip_groups_in(&evaluated(&s, e)) >= 32);
    s.execute("object.envelope.options", &json!({"preserveShape": "transparency"})).unwrap();
    let out = evaluated(&s, e);
    assert_eq!(clip_groups_in(&out), 0, "no clipping masks");
    let (mut images, mut masked) = (0, 0);
    for n in &out {
        n.walk(&mut |c| {
            if matches!(c.kind, NodeKind::Image(_)) {
                images += 1;
                masked += c.extras().mask.as_ref().is_some_and(|m| m.clip && !m.invert) as usize;
            }
        });
    }
    assert!(images >= 32 && masked == images, "{masked} of {images} pieces masked");
    // It draws as the clipping masks did.
    let alpha = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 2.0, true);
    let (mut sum, mut n) = (0u64, 0u64);
    for y in 0..clipped.height {
        for x in 0..clipped.width {
            let (a, b) = (clipped.pixel(x, y), alpha.pixel(x, y));
            sum += (0..4).map(|i| (a[i] as i32 - b[i] as i32).unsigned_abs() as u64).sum::<u64>();
            n += 4;
        }
    }
    assert!(sum < n, "mean difference {} per channel", sum as f64 / n as f64);
    assert!(alpha.pixel(80, 74)[0] > 200 && alpha.pixel(80, 74)[1] < 60, "the bent image shows: {:?}", alpha.pixel(80, 74));
}

#[test]
fn symbols_bend_with_the_envelope() {
    let mut s = session();
    let inst = s
        .edit("symbol", |d, sel| {
            // Symbol art is normalised to ±10 (its instance's transform sizes it).
            let art = Node::path(
                NodeId(0),
                shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)),
                vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
            );
            d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::new(art) });
            let id = d.alloc_id();
            let xf = Affine::translate((200.0, 150.0)) * Affine::scale_non_uniform(10.0, 5.0);
            d.insert(d.default_layer(), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf }))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    sel(&mut s, &[inst]);
    let e = arch(&mut s, 60.0, json!({}));
    let pts = anchors(&evaluated(&s, e));
    assert!(pts.iter().any(|p| p.y < 90.0), "the symbol's art rose in the middle");
    // Editing the symbol redraws the envelope (the renderer's cache follows the symbol's art). The
    // arch lifts the middle of the 100..200 box by about 51, so (200, 120) is inside it.
    let mut r = vectorcraft_render::Renderer::new();
    let region = Rect::new(0.0, 0.0, 400.0, 300.0);
    assert!(r.render_region(&s.doc().unwrap().doc, region, 1.0, true).pixel(200, 120)[1] < 60);
    s.edit("edit symbol", |d, _| {
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(-10.0, -10.0, -8.0, -8.0)), Default::default());
        d.symbols[0].art = Arc::new(art);
        Ok(())
    })
    .unwrap();
    assert!(r.render_region(&s.doc().unwrap().doc, region, 1.0, true).pixel(200, 120)[1] > 200);
}

fn strokes(nodes: &[Node]) -> usize {
    let mut n = 0;
    for c in nodes {
        c.walk(&mut |c| n += c.appearance.items.iter().filter(|i| matches!(i, AppearanceItem::Stroke(_))).count());
    }
    n
}

#[test]
fn distort_appearance_bends_strokes_and_effects_with_the_art() {
    let mut s = session();
    let a = rect(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [a.0], "color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [a.0], "weight": 8})).unwrap();
    sel(&mut s, &[a]);
    let e = arch(&mut s, 60.0, json!({"distortAppearance": true}));
    let out = evaluated(&s, e);
    assert_eq!(strokes(&out), 0, "the stroke became its bent outline");
    // Off: the stroke paints along the bent path at its own weight.
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    assert_eq!(strokes(&evaluated(&s, e)), 1);
    // Geometry effects bake into the art first too.
    s.execute("object.envelope.editContents", &json!({"editing": true})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.zigZag", "params": {"size": 5, "ridges": 10}})).unwrap();
    s.execute("object.envelope.editContents", &json!({"editing": false})).unwrap();
    s.execute("object.envelope.options", &json!({"distortAppearance": true})).unwrap();
    let out = evaluated(&s, e);
    let mut effects_left = 0;
    out[0].walk(&mut |c| effects_left += c.appearance.effects.len());
    assert_eq!(effects_left, 0);
    assert!(anchors(&out).len() > anchors(&[node(&s, a)]).len());
}

fn gradient_geom(nodes: &[Node]) -> Option<vectorcraft_color::GradientGeom> {
    let mut g = None;
    for n in nodes {
        n.walk(&mut |c| {
            if let Paint::Gradient(gp) = c.appearance.fill_paint() {
                g = g.or(gp.geom);
            }
        });
    }
    g
}

#[test]
fn linear_gradients_bend_when_asked() {
    let mut s = session();
    let a = rect(&mut s);
    s.edit("gradient", |d, _| {
        d.node_mut(a).unwrap().appearance.set_fill(Paint::Gradient(Box::new(GradientPaint::new(Gradient::default()))));
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[a]);
    let e = arch(&mut s, 60.0, json!({"distortAppearance": true}));
    assert!(gradient_geom(&evaluated(&s, e)).is_none(), "off: the gradient fits the bent shape");
    s.execute("object.envelope.options", &json!({"distortLinearGradients": true})).unwrap();
    let g = gradient_geom(&evaluated(&s, e)).expect("on: the gradient is placed and follows the warp");
    // Arch lifts the middle: the vector (left to right through the middle) moved up.
    assert!(g.start.midpoint(g.end).y < 150.0 - 1.0, "{g:?}");
    // It needs Distort Appearance.
    s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
    assert!(gradient_geom(&evaluated(&s, e)).is_none());
}

#[test]
fn pattern_fills_bend_when_asked() {
    let mut s = session();
    let a = rect(&mut s);
    s.edit("pattern", |d, _| {
        let dot = Node::path(
            NodeId(0),
            shapes::rectangle(Rect::new(0.0, 0.0, 5.0, 5.0)),
            vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0),
        );
        let mut def = PatternDef::new("Dots", vec![Arc::new(dot)]);
        def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
        d.patterns.push(def);
        d.node_mut(a).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Dots"));
        Ok(())
    })
    .unwrap();
    sel(&mut s, &[a]);
    let e = arch(&mut s, 60.0, json!({"distortAppearance": true}));
    let clip_groups = |out: &[Node]| {
        let mut n = 0;
        out[0].walk(&mut |c| n += matches!(c.kind, NodeKind::Group { clip: true, .. }) as usize);
        n
    };
    assert_eq!(clip_groups(&evaluated(&s, e)), 0, "off: the pattern fills the bent shape unbent");
    s.execute("object.envelope.options", &json!({"distortPatternFills": true})).unwrap();
    let out = evaluated(&s, e);
    assert_eq!(clip_groups(&out), 1);
    assert!(anchors(&out).len() > 50 * 4, "the tiles are art");
    assert!(!matches!(out[0].appearance.fill_paint(), Paint::Pattern { .. }));
}

/// In an envelope whose mesh keeps every point in place, a pattern fill shows the repeats of the flat
/// fill, also of art that only an effect or a symbol takes out of its tile. Past the limit on tile
/// positions it shows those of the tiles alone, as the flat fill does.
#[test]
fn a_bent_pattern_fill_shows_the_art_that_leaves_its_tile() {
    let dot = |x: f64, y: f64| {
        let black = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(NodeId(0), shapes::rectangle(Rect::new(x, y, x + 5.0, y + 5.0)), black)
    };
    let moved = |by: f64| {
        let mut n = dot(0.0, 0.0);
        n.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": by}), visible: true });
        n
    };
    let mark = || Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Affine::IDENTITY });
    let far = |x: f64| Node::group(NodeId(0), vec![Arc::new(dot(0.0, 0.0)), Arc::new(dot(x, 12_000.0))]);
    // (the tile's art, the art of the symbol in it, where in each 20 pt tile the fill shows the dot)
    let rows = [
        ("art inside the tile", dot(0.0, 0.0), dot(0.0, 0.0), 0.0),
        ("art that stays inside the tile", moved(7.0), dot(0.0, 0.0), 7.0),
        ("art moved by more than a tile", moved(30.0), dot(0.0, 0.0), 10.0),
        ("art moved by more than a tile to the left", moved(-50.0), dot(0.0, 0.0), 10.0),
        ("symbol art beside the tile", mark(), dot(30.0, 0.0), 10.0),
        // With all of its repeats, this fill would show the far dot too, 10 pt right of the near one.
        ("symbol art past the limit", mark(), far(12_010.0), 0.0),
    ];
    for (what, art, symbol, x) in rows {
        let mut s = session();
        let a = rect(&mut s);
        s.edit("pattern", |d, _| {
            d.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(symbol) });
            let mut def = PatternDef::new("Dots", vec![Arc::new(art)]);
            def.tile = Rect::new(0.0, 0.0, 20.0, 20.0);
            d.patterns.push(def);
            d.node_mut(a).unwrap().appearance.set_fill(vectorcraft_doc::pattern::pattern_paint("Dots"));
            Ok(())
        })
        .unwrap();
        sel(&mut s, &[a]);
        let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap());
        s.execute("object.envelope.options", &json!({"distortAppearance": true, "distortPatternFills": true})).unwrap();
        // The corners of the dots that meet the fill, which covers (100, 100) to (300, 200).
        let fill = Rect::new(100.0, 100.0, 300.0, 200.0);
        let mut shown = vec![];
        for n in evaluated(&s, e) {
            n.walk(&mut |c| {
                let Some(b) = c.path_data().and_then(|p| p.bounds()).filter(|b| b.width() < 10.0) else { return };
                if b.intersect(fill).area() > 0.1 {
                    shown.push((b.x0.round() as i32, b.y0.round() as i32));
                }
            });
        }
        shown.sort_unstable();
        let expected: Vec<(i32, i32)> = (0..10).flat_map(|i| (0..5).map(move |j| (100 + 20 * i + x as i32, 100 + 20 * j))).collect();
        assert_eq!(shown, expected, "{what}");
    }
}

#[test]
fn new_envelopes_distort_appearance_and_old_ones_keep_their_look() {
    let mut s = session();
    let a = rect(&mut s);
    sel(&mut s, &[a]);
    let e = arch(&mut s, 50.0, json!({}));
    assert!(matches!(node(&s, e).kind, NodeKind::Envelope { options, .. } if options == EnvelopeOptions::NEW));
}

/// What strokes the object in [`squeezed`].
#[derive(Clone, Copy)]
enum Stroked {
    /// Nothing.
    No,
    /// The characters of type, or a path's own stroke.
    Own,
    /// A stroke on type's own appearance (Appearance panel), the characters unstroked.
    Appearance,
}

/// The weight of the strokes in [`squeezed`].
const SQUEEZED_WEIGHT: f64 = 8.0;

/// `make`'s object, stroked by `stroked` with a red stroke [`SQUEEZED_WEIGHT`] wide, in a one-patch
/// mesh envelope with Distort Appearance on whose right column is moved in to squeeze the object to
/// half its width (a horizontal squeeze, the same everywhere): the session, the envelope and the
/// height of the envelope's middle.
fn squeezed(make: fn(&mut Session) -> NodeId, stroked: Stroked) -> (Session, NodeId, f64) {
    use vectorcraft_doc::live::EnvelopeKind;
    let mut s = session();
    let a = make(&mut s);
    sel(&mut s, &[a]);
    match stroked {
        Stroked::No => {}
        Stroked::Own => {
            s.execute("paint.setStroke", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
            s.execute("stroke.set", &json!({"ids": [a.0], "weight": SQUEEZED_WEIGHT})).unwrap();
        }
        Stroked::Appearance => {
            s.edit("appearance stroke", |d, _| {
                let n = d.node_mut(a).unwrap();
                let mut appearance = (*n.appearance).clone();
                appearance
                    .items
                    .push(AppearanceItem::Stroke(vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), SQUEEZED_WEIGHT)));
                n.appearance = appearance.into();
                Ok(())
            })
            .unwrap();
        }
    }
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap());
    let NodeKind::Envelope { options, .. } = &node(&s, e).kind else { panic!("an envelope") };
    assert!(options.distort_appearance, "new envelopes distort appearance");
    let mut middle = 0.0;
    s.edit("squeeze", |d, _| {
        let NodeKind::Envelope { kind, .. } = &mut d.node_mut(e).unwrap().kind else { panic!("an envelope") };
        let EnvelopeKind::Mesh { points, handles, .. } = &mut **kind else { panic!("a mesh") };
        let (left, right) = (points[0].x, points[1].x);
        points[1].x = left + (right - left) / 2.0;
        points[3].x = points[1].x;
        handles.clear();
        middle = (points[0].y + points[2].y) / 2.0;
        Ok(())
    })
    .unwrap();
    (s, e, middle)
}

/// Where the ink of the page of `s` starts and ends across height `y`, as the canvas draws it.
fn ink_across(s: &Session, y: f64) -> (f64, f64) {
    let scale = 8.0;
    let region = Rect::new(0.0, y - 0.5, 800.0, y + 0.5);
    let r = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, scale, true);
    let row = (r.height / 2) as usize;
    let inked: Vec<usize> = (0..r.width as usize).filter(|i| r.pixels[(row * r.width as usize + i) * 4..][..3].iter().any(|c| *c < 128)).collect();
    let (first, last) = (inked.first().unwrap(), inked.last().unwrap());
    (*first as f64 / scale, (last + 1) as f64 / scale)
}

/// How wide the ink is across the middle of `make`'s object in [`squeezed`].
fn squeezed_ink(make: fn(&mut Session) -> NodeId, stroked: Stroked) -> f64 {
    let (s, _, middle) = squeezed(make, stroked);
    let (first, last) = ink_across(&s, middle);
    last - first
}

/// A capital I set 300 points tall at (100, 400), filled black.
fn tall_i(s: &mut Session) -> NodeId {
    id_of(&s.execute("text.create", &json!({"x": 100, "y": 400, "text": "I", "size": 300})).unwrap())
}

/// With Distort Appearance on, the characters' stroke of type in an envelope paints along the bent
/// glyph outlines at its own weight, as `.ai` files draw it (#6644): squeezed to half its width, the
/// stem of an I still has half the weight of stroke on each side, not a quarter.
#[test]
fn type_strokes_paint_at_their_own_weight_in_a_squeezed_envelope() {
    let (plain, stroked) = (squeezed_ink(tall_i, Stroked::No), squeezed_ink(tall_i, Stroked::Own));
    let past = stroked - plain;
    assert!((past - SQUEEZED_WEIGHT).abs() < 0.5, "the stroke reaches {past} pt past the squeezed stem, both sides together ({plain} → {stroked})");
}

/// A stroke on type's own appearance paints at its own weight too (#6644).
#[test]
fn a_stroke_on_types_appearance_paints_at_its_own_weight_in_a_squeezed_envelope() {
    let (plain, stroked) = (squeezed_ink(tall_i, Stroked::No), squeezed_ink(tall_i, Stroked::Appearance));
    let past = stroked - plain;
    assert!((past - SQUEEZED_WEIGHT).abs() < 0.5, "the stroke reaches {past} pt past the squeezed stem, both sides together ({plain} → {stroked})");
}

/// A path's stroke still bends with the art: squeezed to half its width, it reaches half as far past
/// the path's left and right sides.
#[test]
fn a_paths_stroke_still_bends_in_a_squeezed_envelope() {
    let (plain, stroked) = (squeezed_ink(rect, Stroked::No), squeezed_ink(rect, Stroked::Own));
    let past = stroked - plain;
    assert!(
        (past - SQUEEZED_WEIGHT / 2.0).abs() < 0.5,
        "the stroke reaches {past} pt past the squeezed rectangle, both sides together ({plain} → {stroked})"
    );
}

/// With Keep Stroke Weight on, a path's stroke paints along the squeezed path at its own weight.
/// Envelope Info reports it while it is on, and turning it off bends the stroke again.
#[test]
fn a_paths_stroke_keeps_its_weight_in_a_squeezed_envelope_when_asked() {
    let plain = squeezed_ink(rect, Stroked::No);
    let (mut s, e, middle) = squeezed(rect, Stroked::Own);
    sel(&mut s, &[e]);
    let info = |s: &mut Session| s.execute("object.envelope.info", &json!({})).unwrap().get("keepStrokeWeight").cloned();
    assert_eq!(info(&mut s), None);
    for (keep, past) in [(true, SQUEEZED_WEIGHT), (false, SQUEEZED_WEIGHT / 2.0)] {
        s.execute("object.envelope.options", &json!({"keepStrokeWeight": keep})).unwrap();
        let (first, last) = ink_across(&s, middle);
        let got = last - first - plain;
        assert!((got - past).abs() < 0.5, "keep {keep}: the stroke reaches {got} pt past the squeezed rectangle, both sides together");
        assert_eq!(info(&mut s), keep.then_some(json!(true)));
    }
}

/// Keep Stroke Weight goes off with Distort Appearance, and can't be set without it: a refused call
/// changes nothing.
#[test]
fn keep_stroke_weight_needs_distort_appearance() {
    let (mut s, e, _) = squeezed(rect, Stroked::Own);
    sel(&mut s, &[e]);
    let set = |s: &mut Session, p: Value| s.execute("object.envelope.options", &p);
    let options = |s: &Session| {
        let NodeKind::Envelope { options, .. } = &node(s, e).kind else { panic!("an envelope") };
        (options.distort_appearance, options.keep_stroke_weight)
    };
    set(&mut s, json!({"keepStrokeWeight": true})).unwrap();
    assert_eq!(options(&s), (true, true));
    assert!(set(&mut s, json!({"distortAppearance": false, "keepStrokeWeight": true})).is_err());
    assert_eq!(options(&s), (true, true));
    set(&mut s, json!({"distortAppearance": false})).unwrap();
    assert_eq!(options(&s), (false, false));
    assert!(set(&mut s, json!({"keepStrokeWeight": true})).is_err());
    assert_eq!(options(&s), (false, false));
}

/// The type's stroke paints past the envelope's grid, where the glyphs reach its edge: the
/// envelope's visual bounds hold it (#6644).
#[test]
fn the_visual_bounds_of_an_envelope_hold_its_types_strokes() {
    let (s, e, middle) = squeezed(tall_i, Stroked::Own);
    let n = node(&s, e);
    let (visual, grid) = (n.visual_bounds().unwrap(), n.geometric_bounds().unwrap());
    let (first, last) = ink_across(&s, middle);
    assert!(first < grid.x0 - 1.0, "the stroke paints past the grid: {first} vs {grid:?}");
    // The ink is measured to whole pixels (an eighth of a point); miter spikes don't count, as in
    // type's own visual bounds.
    let pixel = 0.125;
    assert!(visual.x0 <= first + pixel && visual.x1 >= last - pixel, "{visual:?} holds the ink from {first} to {last}");
    assert!(first - visual.x0 < 1.0 && visual.x1 - last < 1.0, "{visual:?} reaches no further than the ink from {first} to {last}");
}

/// A repeat of stroked type reaches past its copies by as far as the characters' strokes paint
/// past their glyphs: half the weight of a centred stroke, as type's own visual bounds (#6644).
#[test]
fn the_visual_bounds_of_a_repeat_of_stroked_type_grow_by_half_the_stroke() {
    let mut s = session();
    let t = id_of(&s.execute("text.create", &json!({"x": 100, "y": 200, "text": "I", "size": 100})).unwrap());
    s.execute("paint.setStroke", &json!({"ids": [t.0], "color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [t.0], "weight": SQUEEZED_WEIGHT})).unwrap();
    let r = id_of(&s.execute("object.repeat.grid", &json!({"ids": [t.0], "rows": 2, "cols": 2})).unwrap());
    let n = node(&s, r);
    let (visual, geometric) = (n.visual_bounds().unwrap(), n.geometric_bounds().unwrap());
    let grown = [geometric.x0 - visual.x0, geometric.y0 - visual.y0, visual.x1 - geometric.x1, visual.y1 - geometric.y1];
    assert!(grown.iter().all(|g| (g - SQUEEZED_WEIGHT / 2.0).abs() < 1e-6), "{grown:?}");
}

/// An I stroked by `stroked` in a one-patch mesh envelope that leaves it as it is: the envelope.
fn enveloped_i(s: &mut Session, stroked: bool) -> NodeId {
    let t = tall_i(s);
    if stroked {
        s.execute("paint.setStroke", &json!({"ids": [t.0], "color": "#ff0000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [t.0], "weight": SQUEEZED_WEIGHT})).unwrap();
    }
    sel(s, &[t]);
    id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap())
}

/// Type's stroke in an envelope inside an envelope also paints at its own weight: the outer
/// envelope squeezes the inner one's type to half its width, and the stem still has half the weight
/// of stroke on each side (#6644).
#[test]
fn type_strokes_paint_at_their_own_weight_in_an_envelope_inside_an_envelope() {
    let (plain, stroked) = (squeezed_ink(|s| enveloped_i(s, false), Stroked::No), squeezed_ink(|s| enveloped_i(s, true), Stroked::No));
    let past = stroked - plain;
    assert!((past - SQUEEZED_WEIGHT).abs() < 0.5, "the stroke reaches {past} pt past the squeezed stem, both sides together ({plain} → {stroked})");
}

/// [`rect`] in a group.
fn grouped_rect(s: &mut Session) -> NodeId {
    let a = rect(s);
    group_of(s, a)
}

/// `a` in a group: the group.
fn group_of(s: &mut Session, a: NodeId) -> NodeId {
    sel(s, &[a]);
    id_of(&s.execute("object.group", &json!({})).unwrap())
}

/// An instance of a symbol whose black square it draws 200 points wide and 100 tall at (100, 100).
fn box_instance(s: &mut Session) -> NodeId {
    s.edit("symbol", |d, _| {
        let black = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        let art = Node::path(NodeId(0), shapes::rectangle(Rect::new(-10.0, -10.0, 10.0, 10.0)), black);
        d.symbols.push(Symbol { dynamic: false, name: "Box".into(), art: Arc::new(art) });
        let id = d.alloc_id();
        let xf = Affine::translate((200.0, 150.0)) * Affine::scale_non_uniform(10.0, 5.0);
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::SymbolInstance { symbol: "Box".into(), xf }))?;
        Ok(id)
    })
    .unwrap()
}

/// The visible effect `id` with `params`.
fn effect(id: &str, params: Value) -> vectorcraft_doc::Effect {
    vectorcraft_doc::Effect { id: id.into(), params, visible: true }
}

/// Change the object in envelope `e`.
fn edit_content(s: &mut Session, e: NodeId, change: impl Fn(&mut Node)) {
    s.edit("content", |d, _| {
        let NodeKind::Envelope { content, .. } = &mut d.node_mut(e).unwrap().kind else { panic!("an envelope") };
        change(Arc::make_mut(&mut content[0]));
        Ok(())
    })
    .unwrap();
}

/// How far right a Transform effect that moves the object in envelope `e` by 40 points moves the left
/// edge of its ink across height `middle` on the canvas, and how wide the ink then is.
fn moved_by_its_effect(s: &mut Session, e: NodeId, middle: f64) -> (f64, f64) {
    let before = ink_across(s, middle).0;
    edit_content(s, e, |n| n.appearance.effects.push(effect("distort.transform", json!({"moveH": 40}))));
    let (first, last) = ink_across(s, middle);
    (first - before, last - first)
}

/// With Distort Appearance on, the effects of a group, type, a symbol instance and a live object in
/// an envelope apply before the envelope bends them, as those of a path do: in an envelope that
/// squeezes them to half their width, a Transform effect that moves them 40 points moves them 20.
/// With it off, it moves the bent art 40.
#[test]
fn distort_appearance_bends_the_effects_of_groups_type_symbols_and_live_objects() {
    type Make = fn(&mut Session) -> NodeId;
    let kinds: [(&str, Make); 5] =
        [("path", rect), ("group", grouped_rect), ("type", tall_i), ("symbol instance", box_instance), ("envelope", |s| enveloped_i(s, false))];
    for (name, make) in kinds {
        let (mut s, e, middle) = squeezed(make, Stroked::No);
        let (moved, _) = moved_by_its_effect(&mut s, e, middle);
        assert!((moved - 20.0).abs() < 0.5, "{name}: moved {moved} pt, bent with the art");
        let (mut s, e, middle) = squeezed(make, Stroked::No);
        sel(&mut s, &[e]);
        s.execute("object.envelope.options", &json!({"distortAppearance": false})).unwrap();
        let (moved, _) = moved_by_its_effect(&mut s, e, middle);
        assert!((moved - 40.0).abs() < 0.5, "{name}, Distort Appearance off: moved {moved} pt");
    }
}

/// How many effects `id` the art that envelope `e` draws has.
fn drawn_effects(s: &Session, e: NodeId, id: &str) -> usize {
    let mut count = 0;
    for n in evaluated(s, e) {
        n.walk(&mut |c| count += c.appearance.effects.iter().filter(|fx| fx.id == id).count());
    }
    count
}

/// A live object keeps its own effects in a group whose appearance bends: its Transform effect moves
/// its art before that of the group does, and its Drop Shadow stays on it after the bend.
#[test]
fn a_live_object_keeps_its_effects_in_a_group_whose_appearance_bends() {
    type Make = fn(&mut Session) -> NodeId;
    fn blend(s: &mut Session) -> NodeId {
        let ids = [rect(s).0, rect(s).0];
        let b = id_of(&s.execute("object.blend.make", &json!({"ids": ids, "steps": 1})).unwrap());
        group_of(s, b)
    }
    fn repeat(s: &mut Session) -> NodeId {
        let a = rect(s);
        let r = id_of(&s.execute("object.repeat.grid", &json!({"ids": [a.0], "rows": 3, "cols": 1})).unwrap());
        group_of(s, r)
    }
    fn own_effects(group: &mut Node) {
        let live = Arc::make_mut(&mut group.children_mut().unwrap()[0]);
        assert!(vectorcraft_doc::live::is_live(live), "{:?}", live.kind);
        live.appearance.effects.push(effect("stylize.dropShadow", json!({})));
        live.appearance.effects.push(effect("distort.transform", json!({"moveH": 40})));
    }
    let kinds: [(&str, Make); 3] = [("envelope", |s| grouped_squeezed_rect(s, false)), ("blend", blend), ("repeat", repeat)];
    for (name, make) in kinds {
        let (mut s, e, middle) = squeezed(make, Stroked::No);
        let (moved, _) = moved_by_its_effect(&mut s, e, middle);
        assert!((moved - 20.0).abs() < 0.5, "{name}: the group's effect moved it {moved} pt");
        let before = ink_across(&s, middle).0;
        edit_content(&mut s, e, own_effects);
        let moved = ink_across(&s, middle).0 - before;
        assert!((moved - 20.0).abs() < 0.5, "{name}: its own effect moved it {moved} pt more");
        assert_eq!(drawn_effects(&s, e, "stylize.dropShadow"), 1, "{name}");

        // A group that only has a stroke of its own.
        let (mut s, e, _) = squeezed(make, Stroked::No);
        edit_content(&mut s, e, |group| {
            own_effects(group);
            let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
            group.appearance.items.push(AppearanceItem::Stroke(stroke));
        });
        assert_eq!(drawn_effects(&s, e, "stylize.dropShadow"), 1, "{name} in a stroked group");
        assert_eq!(drawn_effects(&s, e, "distort.transform"), 0, "{name} in a stroked group");
    }
}

/// A gradient mesh stays a mesh in a group whose own stroke bends, beside an envelope in the group.
#[test]
fn a_gradient_mesh_stays_a_mesh_in_a_stroked_group_that_holds_an_envelope() {
    fn mesh_beside_envelope(s: &mut Session) -> NodeId {
        let m = rect(s);
        sel(s, &[m]);
        s.execute("object.mesh.create", &json!({"rows": 1, "cols": 1})).unwrap();
        let mesh = s.doc().unwrap().selection.objects[0];
        let e = grouped_squeezed_rect(s, false);
        sel(s, &[mesh, e]);
        id_of(&s.execute("object.group", &json!({})).unwrap())
    }
    let (mut s, e, _) = squeezed(mesh_beside_envelope, Stroked::No);
    edit_content(&mut s, e, |group| {
        let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        group.appearance.items.push(AppearanceItem::Stroke(stroke));
    });
    let mut meshes = 0;
    for n in evaluated(&s, e) {
        n.walk(&mut |c| meshes += usize::from(matches!(c.kind, NodeKind::Mesh(_))));
    }
    assert_eq!(meshes, 1, "the mesh bends as a mesh");
}

/// An effect on a group bends with its type, whose stroke still paints at its own weight (#6644).
/// The stroke of glyph outlines that the group already held is plain art and bends.
#[test]
fn an_effect_on_a_group_bends_and_leaves_the_strokes_of_its_type_at_their_weight() {
    fn stroke(s: &mut Session, a: NodeId) {
        s.execute("paint.setStroke", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [a.0], "weight": SQUEEZED_WEIGHT})).unwrap();
    }
    fn live_type(s: &mut Session) -> NodeId {
        let t = tall_i(s);
        stroke(s, t);
        group_of(s, t)
    }
    fn stored_outlines(s: &mut Session) -> NodeId {
        let a = rect(s);
        stroke(s, a);
        let g = group_of(s, a);
        s.edit("outlines", |d, _| {
            d.node_mut(g).unwrap().extras_mut().type_outlines = true;
            Ok(())
        })
        .unwrap();
        g
    }
    fn stored_in_symbol(s: &mut Session) -> NodeId {
        let g = stored_outlines(s);
        // Make Envelope measures an instance as the 20 by 20 square around its origin, so the instance
        // is placed at the middle of its art, over a rectangle without paint in the place of the art.
        let (instance, frame) = s
            .edit("symbol", |d, _| {
                let mut art = d.remove(g)?;
                let middle = art.geometric_bounds().expect("the outlines").center().to_vec2();
                let area = Node::path(d.alloc_id(), shapes::rectangle(art.geometric_bounds().expect("the outlines")), Default::default());
                Arc::make_mut(&mut art).transform(Affine::translate(-middle), false);
                d.symbols.push(Symbol { dynamic: false, name: "Outlines".into(), art });
                let id = d.alloc_id();
                let placed = Node::new(id, NodeKind::SymbolInstance { symbol: "Outlines".into(), xf: Affine::translate(middle) });
                d.insert(d.default_layer(), 0, placed)?;
                let frame = area.id;
                d.insert(d.default_layer(), 0, area)?;
                Ok((id, frame))
            })
            .unwrap();
        sel(s, &[instance, frame]);
        id_of(&s.execute("object.group", &json!({})).unwrap())
    }
    let width = |make: fn(&mut Session) -> NodeId| {
        let (mut s, e, middle) = squeezed(make, Stroked::No);
        let (moved, width) = moved_by_its_effect(&mut s, e, middle);
        assert!((moved - 20.0).abs() < 0.5, "moved {moved} pt, bent with the art");
        width
    };
    let past = width(live_type) - squeezed_ink(tall_i, Stroked::No);
    assert!((past - SQUEEZED_WEIGHT).abs() < 0.5, "type: the stroke reaches {past} pt past the squeezed stem");
    let past = width(stored_outlines) - squeezed_ink(rect, Stroked::No);
    assert!((past - SQUEEZED_WEIGHT / 2.0).abs() < 0.5, "stored outlines: the stroke reaches {past} pt past the squeezed rectangle");
    let past = width(stored_in_symbol) - squeezed_ink(rect, Stroked::No);
    assert!((past - SQUEEZED_WEIGHT / 2.0).abs() < 0.5, "in a symbol: the stroke reaches {past} pt past the squeezed rectangle");
}

/// A rectangle in an envelope that squeezes it to half its width, in a group: with `stroked` it has
/// a stroke [`SQUEEZED_WEIGHT`] wide.
fn grouped_squeezed_rect(s: &mut Session, stroked: bool) -> NodeId {
    use vectorcraft_doc::live::EnvelopeKind;
    let a = rect(s);
    if stroked {
        s.execute("paint.setStroke", &json!({"ids": [a.0], "color": "#ff0000"})).unwrap();
        s.execute("stroke.set", &json!({"ids": [a.0], "weight": SQUEEZED_WEIGHT})).unwrap();
    }
    sel(s, &[a]);
    let e = id_of(&s.execute("object.envelope.makeWithMesh", &json!({"rows": 1, "cols": 1})).unwrap());
    s.edit("squeeze", |d, _| {
        let NodeKind::Envelope { kind, .. } = &mut d.node_mut(e).unwrap().kind else { panic!("an envelope") };
        let EnvelopeKind::Mesh { points, handles, .. } = &mut **kind else { panic!("a mesh") };
        points[1].x = (points[0].x + points[1].x) / 2.0;
        points[3].x = points[1].x;
        handles.clear();
        Ok(())
    })
    .unwrap();
    group_of(s, e)
}

/// An effect on a group keeps the Distort Appearance of an envelope in the linked opacity mask of a
/// member: the stroke in the mask bends with that envelope and then with the one around the group.
#[test]
fn an_effect_on_a_group_keeps_the_strokes_an_envelope_in_a_mask_bends() {
    fn masked(s: &mut Session, stroked: bool) -> NodeId {
        let a = rect(s);
        let mask = grouped_squeezed_rect(s, stroked);
        s.edit("mask", |d, _| {
            let art = Arc::unwrap_or_clone(d.remove(mask)?);
            d.node_mut(a).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
            Ok(())
        })
        .unwrap();
        group_of(s, a)
    }
    let width = |make: fn(&mut Session) -> NodeId| {
        let (mut s, e, _) = squeezed(make, Stroked::No);
        edit_content(&mut s, e, |n| n.appearance.effects.push(effect("distort.transform", json!({"moveH": 40}))));
        let mut widths = vec![];
        for n in evaluated(&s, e) {
            n.walk(&mut |c| widths.extend(c.extras().mask.as_ref().and_then(|m| m.art.geometric_bounds()).map(|b| b.width())));
        }
        let [width] = widths[..] else { panic!("one mask: {widths:?}") };
        width
    };
    let past = width(|s| masked(s, true)) - width(|s| masked(s, false));
    assert!((past - SQUEEZED_WEIGHT / 4.0).abs() < 0.5, "the stroke reaches {past} pt past the squeezed rectangle, both sides together");
}

/// An effect on a group keeps the Distort Appearance of an envelope in it: a path's stroke bends
/// with that envelope and then with the one around the group, so each squeezes it to half.
#[test]
fn an_effect_on_a_group_keeps_the_strokes_an_envelope_in_it_bends() {
    let width = |make: fn(&mut Session) -> NodeId| {
        let (mut s, e, middle) = squeezed(make, Stroked::No);
        let (moved, width) = moved_by_its_effect(&mut s, e, middle);
        assert!((moved - 20.0).abs() < 0.5, "moved {moved} pt, bent with the art");
        width
    };
    let past = width(|s| grouped_squeezed_rect(s, true)) - width(|s| grouped_squeezed_rect(s, false));
    assert!((past - SQUEEZED_WEIGHT / 4.0).abs() < 0.5, "the stroke reaches {past} pt past the squeezed rectangle, both sides together");
}

/// An opacity mask on type bends as other art does (#6644): with Distort Appearance its stroke
/// becomes its bent outline, as on a path, while the type's own stroke stays a stroke.
#[test]
fn an_opacity_mask_on_type_bends_as_other_art() {
    let mut s = session();
    let t = tall_i(&mut s);
    s.execute("paint.setStroke", &json!({"ids": [t.0], "color": "#ff0000"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [t.0], "weight": SQUEEZED_WEIGHT})).unwrap();
    let m = id_of(&s.execute("shape.rectangle", &json!({"x": 90, "y": 150, "width": 120, "height": 300})).unwrap());
    s.execute("paint.setStroke", &json!({"ids": [m.0], "color": "#ffffff"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [m.0], "weight": SQUEEZED_WEIGHT})).unwrap();
    sel(&mut s, &[t, m]);
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    assert!(node(&s, t).extras().mask.is_some(), "the type has the mask");
    sel(&mut s, &[t]);
    let e = arch(&mut s, 60.0, json!({"distortAppearance": true}));
    let (mut masks, mut kept) = (vec![], 0);
    for n in &evaluated(&s, e) {
        n.walk(&mut |c| {
            kept += c.appearance.painted_strokes().count();
            masks.extend(c.extras().mask.as_ref().map(|m| m.art.clone()));
        });
    }
    assert_eq!(masks.len(), 1, "the mask goes with the type");
    let mut in_mask = 0;
    masks[0].walk(&mut |c| in_mask += c.appearance.painted_strokes().count());
    assert_eq!(in_mask, 0, "the mask's stroke became its bent outline");
    assert_eq!(kept, 1, "the type's stroke stays a stroke");
}

/// An envelope bends the art of a linked opacity mask on its contents with them; an unlinked mask
/// stays where it is.
#[test]
fn an_envelope_bends_a_linked_opacity_mask_and_leaves_an_unlinked_one() {
    for linked in [true, false] {
        let mut s = session();
        let a = rect(&mut s);
        let m = rect(&mut s);
        sel(&mut s, &[a, m]);
        s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
        if !linked {
            s.execute("transparency.unlinkOpacityMask", &json!({})).unwrap();
        }
        let before = node(&s, a).extras().mask.as_ref().unwrap().art.path_data().cloned();
        sel(&mut s, &[a]);
        let e = arch(&mut s, 60.0, json!({}));
        let mut found = vec![];
        for n in &evaluated(&s, e) {
            n.walk(&mut |c| found.extend(c.extras().mask.as_ref().map(|k| (c.path_data().cloned(), k.art.path_data().cloned()))));
        }
        let [(bent, mask)] = found.as_slice() else { panic!("one masked object: {found:?}") };
        assert!(bent != &before, "the contents bend");
        assert_eq!(mask, if linked { bent } else { &before }, "linked: {linked}");
    }
}

/// Expand turns an envelope of stroked type into its bent glyph outlines with the stroke on them,
/// at its own weight, as it draws (#6644).
#[test]
fn expanding_an_envelope_of_stroked_type_keeps_the_stroke_at_its_weight() {
    let (mut s, e, _) = squeezed(tall_i, Stroked::Own);
    sel(&mut s, &[e]);
    s.execute("object.envelope.expand", &json!({})).unwrap();
    let mut weights = vec![];
    node(&s, e).walk(&mut |c| weights.extend(c.appearance.painted_strokes().map(|st| st.width)));
    assert_eq!(weights, [SQUEEZED_WEIGHT]);
}
