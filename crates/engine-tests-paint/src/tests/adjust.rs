//! Live colour adjustments (Effect → Color Adjustments) through the commands: applied, listed,
//! exported, expanded and kept in the native file.

use serde_json::json;
use vectorcraft_doc::{Node, NodeKind};
use vectorcraft_render::effects;

use crate::*;

include!("../../../engine/src/tests/support/adjust.rs");

pub(crate) fn red_rect(s: &mut Session) -> NodeId {
    let id = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 60})).unwrap()["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    id
}

pub(crate) fn node(s: &Session, id: NodeId) -> Node {
    s.doc().unwrap().doc.node(id).cloned().unwrap()
}

pub(crate) fn fill_hex(n: &Node) -> String {
    n.appearance.fill_paint().color().unwrap().to_hex()
}

/// A selected embedded 4×4 red image.
pub(crate) fn red_image(s: &mut Session) -> NodeId {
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
        let im = vectorcraft_doc::ImageObject {
            key: "pic".into(),
            width: 4,
            height: 4,
            xf: craft_geom::Affine::scale(10.0),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        d.insert(d.default_layer(), 0, Node::new(id, NodeKind::Image(Box::new(im))))?;
        sel.set([id]);
        Ok(id)
    })
    .unwrap()
}

#[test]
fn the_effects_are_in_the_catalog_under_color_adjustments() {
    let mut s = session();
    let v = s.execute("effect.list", &json!({})).unwrap();
    let ids: Vec<&str> =
        v["catalog"].as_array().unwrap().iter().filter(|e| e["menu"][1] == "Color Adjustments").map(|e| e["id"].as_str().unwrap()).collect();
    assert_eq!(ids, vectorcraft_render::effects::ADJUSTMENTS, "in menu order");
}

#[test]
fn an_adjustment_is_live_and_one_undo_step() {
    let mut s = session();
    let id = red_rect(&mut s);
    let undo = s.doc().unwrap().history.undo.len();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    // Non-destructive: the fill stays red, the effect sits on the object.
    let n = node(&s, id);
    assert_eq!(fill_hex(&n), "#ff0000");
    assert_eq!(n.appearance.effects.len(), 1);
    // Drawn green.
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, true);
    assert_eq!(img.pixel(50, 50), [0, 255, 0, 255]);
    // Editing the parameters changes it live.
    s.execute("effect.setParams", &json!({"index": 0, "item": null, "params": {"hue": -120}})).unwrap();
    let img = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, true);
    assert_eq!(img.pixel(50, 50), [0, 0, 255, 255]);
}

#[test]
fn export_and_expand_write_the_adjusted_colours() {
    let mut s = session();
    let id = red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": "adjust.levels", "params": {"outputWhite": 128, "channel": "red"}})).unwrap();
    let svg = s.execute("document.export", &json!({"format": "svg"})).unwrap();
    let svg = String::from_utf8(vectorcraft_format::base64_decode(svg["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(svg.contains("#800000") && !svg.contains("#ff0000"), "{svg}");
    // Expand Appearance makes it permanent.
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let n = node(&s, id);
    assert!(n.appearance.effects.is_empty());
    assert_eq!(fill_hex(&n), "#800000");
}

#[test]
fn an_embedded_image_is_adjusted_for_export_without_changing_its_pixels() {
    let mut s = session();
    let id = red_image(&mut s);
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
    let NodeKind::Image(im) = &baked.node(id).unwrap().kind else { panic!("not an image") };
    assert_ne!(im.key, "pic", "a recoloured copy");
    let px = craft_image_codecs::decode(&baked.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!(px.get_pixel(1, 1).0, [0, 255, 0, 255]);
    assert_eq!(doc.images.len(), 1, "the document keeps its one image");
    // Through Expand Appearance too.
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let NodeKind::Image(im) = &node(&s, id).kind else { panic!("not an image") };
    let px = craft_image_codecs::decode(&s.doc().unwrap().doc.images[&im.key].bytes)
        .map(|__cimg| {
            let (__w, __h) = __cimg.dimensions();
            match (__cimg.layout(), __cimg.sample_type()) {
                (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8) => {
                    image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(__w, __h, __cimg.into_data()).unwrap())
                }
                _ => image::DynamicImage::ImageRgba8(image::RgbaImage::from_raw(__w, __h, __cimg.to_rgba8()).unwrap()),
            }
        })
        .unwrap()
        .to_rgba8();
    assert_eq!(px.get_pixel(0, 0).0, [0, 255, 0, 255]);
}

#[test]
fn adjustments_survive_the_native_file() {
    let mut s = session();
    red_rect(&mut s);
    s.execute("effect.apply", &json!({"effect": "adjust.curves", "params": {"points": "0,0 64,32 255,255", "channel": "green"}})).unwrap();
    let saved = s.execute("document.export", &json!({"format": "vectorcraft"})).unwrap()["dataBase64"].clone();
    let mut o = Session::new();
    o.execute("document.open", &json!({"name": "a.vectorcraft", "dataBase64": saved})).unwrap();
    let mut found = None;
    o.doc().unwrap().doc.walk(|n| {
        if let Some(e) = n.appearance.effects.first() {
            found = Some(e.clone());
        }
    });
    let e = found.expect("the effect is kept");
    assert_eq!(e.id, "adjust.curves");
    assert_eq!(e.params["points"], "0,0 64,32 255,255");
}

/// A Rendered 3D effect makes its image from the object with its color adjustments, and the SVG and PDF exports
/// recolor none of that art again: the white background behind it stays white, as on the canvas. That holds for an
/// object whose Vector Bevel makes no facets (an open path without a fill), also beside a halftone too fine to make
/// dots.
#[test]
fn an_export_recolors_rendered_3d_art_once() {
    let drawn = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render_region(d, craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true).pixels
    };
    let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 8).count();
    for halftone in [false, true] {
        let build = |adjusted: bool| {
            let mut s = session();
            s.execute("path.create", &json!({"d": "M20 100 L180 100"})).unwrap();
            s.execute("paint.setFill", &json!({"none": true})).unwrap();
            s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
            s.execute("stroke.set", &json!({"weight": 60})).unwrap();
            s.edit("t", |d, sel| {
                let n = d.node_mut(sel.objects[0]).unwrap();
                n.appearance.stroke_mut().unwrap().opacity = 0.5;
                let render = json!({"mode": "rendered", "quality": "low", "background": "white"});
                for (effect, params) in [
                    (effects::VECTOR_BEVEL, json!({})),
                    ("threeD.extrude", json!({"depth": 30.0, "render": render})),
                    (effects::addons::halftone::HALFTONE, json!({"frequency": 300.0})),
                    ("adjust.curves", json!({"points": "0,255 255,0"})),
                ] {
                    if (halftone || effect != effects::addons::halftone::HALFTONE) && (adjusted || effect != "adjust.curves") {
                        n.appearance.effects.push(effects::new_effect(effect, &params).unwrap());
                    }
                }
                Ok(())
            })
            .unwrap();
            s.doc().unwrap().doc.clone()
        };
        let doc = build(true);
        let (canvas, plain) = (drawn(&doc), drawn(&build(false)));
        let shown = differ(&canvas, &plain);
        assert!(shown > 0, "halftone {halftone}: the canvas shows the adjustment");
        // The baked group keeps the bevel and the halftone that made nothing, which writers leave out.
        let mut baked = effects::bake_document(&doc).unwrap();
        for art in baked.layers.iter_mut().flat_map(|l| Arc::make_mut(l).children_mut()).flatten() {
            Arc::make_mut(art).appearance.effects.clear();
        }
        let n = differ(&canvas, &drawn(&baked));
        assert!(n < shown / 10, "halftone {halftone}: {n} channels differ, and the adjustment changes {shown}");
    }
}

/// A Vector Halftone with a screen too fine to make dots of the object leaves the object as it is, with its color
/// adjustments: on the canvas as in the SVG and PDF exports, with and without an effect that builds faces. So does
/// Expand Appearance, where it expands the object. Shaded faces are recolored after they are shaded, as without the
/// halftone: an inverting curve tells the two orders apart. The facets of a Vector Bevel are drawn instead of the
/// dots also of a screen that makes some, and are recolored alike. So are the paths that an
/// effect makes of type with an inline graphic, which the adjustment does not reach before.
#[test]
fn an_adjustment_shows_beside_a_halftone_too_fine_to_draw() {
    let drawn = |d: &vectorcraft_doc::Document| {
        vectorcraft_render::Renderer::new().render_region(d, craft_geom::Rect::new(0.0, 0.0, 200.0, 200.0), 1.0, true).pixels
    };
    let differ = |a: &[u8], b: &[u8]| a.iter().zip(b).filter(|(x, y)| x.abs_diff(**y) > 8).count();
    let (hue, invert) = (("adjust.hueSaturation", json!({"hue": 120})), ("adjust.curves", json!({"points": "0,255 255,0"})));
    let (solid, bevel) = (("threeD.extrude", json!({"depth": 30.0})), (effects::VECTOR_BEVEL, json!({})));
    let offset = ("path.offsetPath", json!({"offset": 2}));
    for (what, faces, (adjustment, params), frequency) in [
        ("path", None, &hue, 300.0),
        ("group", None, &hue, 300.0),
        ("path", Some(&solid), &hue, 300.0),
        ("path", Some(&solid), &invert, 300.0),
        ("path", Some(&solid), &invert, 10.0),
        ("path", Some(&bevel), &hue, 300.0),
        ("path", Some(&bevel), &invert, 300.0),
        ("path", Some(&bevel), &invert, 10.0),
        ("type", Some(&offset), &invert, 300.0),
    ] {
        let case = format!("{what}, {:?}, {adjustment}, {frequency} lines", faces.map(|(id, _)| id));
        let build = |adjusted: bool| {
            let mut s = session();
            red_rect(&mut s);
            s.execute("object.setBounds", &json!({"x": 20, "y": 20, "width": 140, "height": 140})).unwrap();
            if what == "group" {
                s.execute("object.group", &json!({})).unwrap();
            }
            if what == "type" {
                s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
                s.execute("edit.clear", &json!({})).unwrap();
                let id = s.execute("text.create", &json!({"x": 20, "y": 150, "text": "I", "size": 120})).unwrap()["id"].clone();
                s.execute("text.insertInline", &json!({"id": id, "at": 1, "symbol": "Mark"})).unwrap();
                s.execute("select.set", &json!({"ids": [id]})).unwrap();
            }
            let mut apply = |effect: &str, params: serde_json::Value| {
                s.execute("effect.apply", &json!({"effect": effect, "item": null, "params": params})).unwrap();
            };
            if let Some((effect, params)) = faces {
                apply(effect, params.clone());
            }
            apply(effects::addons::halftone::HALFTONE, json!({"frequency": frequency}));
            if adjusted {
                apply(adjustment, params.clone());
            }
            s
        };
        let plain = drawn(&build(false).doc().unwrap().doc);
        let mut s = build(true);
        let doc = s.doc().unwrap().doc.clone();
        let canvas = drawn(&doc);
        let shown = differ(&canvas, &plain);
        assert!(shown > 0, "{case}: the canvas shows the adjustment");
        // The group of a bevel's facets keeps the halftone, which writers leave out.
        let mut baked = effects::bake_document(&doc).unwrap();
        for art in baked.layers.iter_mut().flat_map(|l| Arc::make_mut(l).children_mut()).flatten() {
            Arc::make_mut(art).appearance.effects.retain(|e| e.id != effects::addons::halftone::HALFTONE);
        }
        let n = differ(&canvas, &drawn(&baked));
        assert!(n < shown / 10, "{case}: exported, {n} of {shown} channels differ");
        // A screen too fine for dots leaves a beveled object as it is when expanded, and a coarser one gives
        // dots that the canvas does not draw (#17335), so neither is compared.
        if matches!(faces, Some((effects::VECTOR_BEVEL, _))) {
            continue;
        }
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let n = differ(&canvas, &drawn(&s.doc().unwrap().doc));
        assert!(n < shown / 10, "{case}: expanded, {n} of {shown} channels differ");
    }
}
