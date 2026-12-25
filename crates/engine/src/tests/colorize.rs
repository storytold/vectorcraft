//! A fill color colorizes grayscale and 1-bit images (`paint.setFill` on the image).

use serde_json::json;
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{ImageBlob, Node, NodeKind};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 0, "m": 100, "y": 100, "k": 0}, "spot": true})).unwrap();
    s
}

fn png(img: image::DynamicImage) -> ImageBlob {
    let mut out = Vec::new();
    {
        let __dyn: image::DynamicImage = img;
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    ImageBlob::png(out)
}

/// A gray 2 × 1 image (black, white), with an alpha channel when `alpha`.
fn gray(alpha: bool) -> ImageBlob {
    if alpha {
        png(image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 255, 128]).unwrap()))
    } else {
        png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 255]).unwrap()))
    }
}

/// A selected embedded 2 × 1 image of `blob`.
fn image(s: &mut Session, key: &str, blob: ImageBlob) -> NodeId {
    let key = key.to_string();
    s.edit("Place", |d, sel| {
        d.images.insert(key.clone(), blob);
        let id = d.alloc_id();
        let im = vectorcraft_doc::ImageObject {
            key,
            width: 2,
            height: 1,
            xf: Default::default(),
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

fn colorize(s: &Session, id: NodeId) -> Option<Paint> {
    s.doc().unwrap().doc.node(id).unwrap().extras().colorize.as_deref().cloned()
}

fn image_key(s: &Session, id: NodeId) -> String {
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("not an image") };
    im.key.clone()
}

fn colorized_image_with_adjustment(alpha: bool) -> (Session, NodeId, Paint) {
    let mut s = session();
    let id = image(&mut s, "gray", gray(alpha));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let before = colorize(&s, id).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    (s, id, before)
}

fn assert_adjustment_expand_rejected(command: &str) {
    let (mut s, id, before) = colorized_image_with_adjustment(true);
    let doc_before = s.doc().unwrap().doc.clone();
    let undo_before = s.doc().unwrap().history.undo.len();
    let e = s.execute(command, &json!({})).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{command}: {e}");
    assert_eq!(colorize(&s, id), Some(before));
    assert_eq!(s.doc().unwrap().doc, doc_before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
}

fn assert_adjustment_expand_succeeds(command: &str) {
    let (mut s, id, before) = colorized_image_with_adjustment(false);
    s.execute(command, &json!({})).unwrap();
    assert_ne!(colorize(&s, id), Some(before));
    assert!(s.doc().unwrap().doc.node(id).unwrap().appearance.effects.is_empty());
}

#[test]
fn expand_appearance_rejects_adjusted_colorized_gray_image_with_alpha() {
    assert_adjustment_expand_rejected("effect.expandAppearance");
}

#[test]
fn expand_appearance_adjusts_colorized_gray_image_without_alpha() {
    assert_adjustment_expand_succeeds("effect.expandAppearance");
}

#[test]
fn object_expand_rejects_adjusted_colorized_gray_image_with_alpha() {
    assert_adjustment_expand_rejected("object.expand");
}

#[test]
fn object_expand_adjusts_colorized_gray_image_without_alpha() {
    assert_adjustment_expand_succeeds("object.expand");
}

#[test]
fn object_expand_still_expands_a_gradient_beside_an_effect_that_cannot_expand() {
    let mut s = session();
    let guide = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    s.execute("view.guides.make", &json!({})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"gradient": {"kind": "linear"}})).unwrap();
    s.execute("select.set", &json!({"ids": [guide, rect]})).unwrap();
    s.execute("object.expand", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(NodeId(rect)).is_none_or(|n| !matches!(n.appearance.fill_paint(), Paint::Gradient(_))), "the gradient expanded");
    assert_eq!(doc.node(NodeId(guide)).unwrap().appearance.effects.len(), 1, "the guide keeps its effect");
}

#[test]
fn object_expand_restores_earlier_expansions_when_adjusted_colorize_is_rejected() {
    let (mut s, id, before) = colorized_image_with_adjustment(true);
    let a = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    let blend = s.execute("object.blend.make", &json!({"ids": [a, b], "steps": 1})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id.0, blend]})).unwrap();
    let doc_before = s.doc().unwrap().doc.clone();
    let undo_before = s.doc().unwrap().history.undo.len();
    let e = s.execute("object.expand", &json!({})).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!(colorize(&s, id), Some(before));
    assert_eq!(s.doc().unwrap().doc, doc_before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
}

fn blend_with_colorized_middle(alpha: bool) -> (Session, NodeId, Paint) {
    let mut s = session();
    let back = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let back = NodeId(back["id"].as_u64().unwrap());
    let middle = image(&mut s, "gray", gray(alpha));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.transform", &json!({"ids": [middle.0], "matrix": [1, 0, 0, 1, 30, 0]})).unwrap();
    let before = colorize(&s, middle).unwrap();
    let front = s.execute("shape.rectangle", &json!({"x": 40, "y": 0, "width": 20, "height": 20})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    let front = NodeId(front["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [back.0, middle.0, front.0]})).unwrap();
    (s, middle, before)
}

#[test]
fn blend_rejects_a_process_color_on_a_colorized_gray_image_with_alpha() {
    let (mut s, middle, before) = blend_with_colorized_middle(true);
    let doc_before = s.doc().unwrap().doc.clone();
    let undo_before = s.doc().unwrap().history.undo.len();
    let e = s.execute("edit.colors.blendHorizontally", &json!({})).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!(colorize(&s, middle), Some(before));
    assert_eq!(s.doc().unwrap().doc, doc_before);
    assert_eq!(s.doc().unwrap().history.undo.len(), undo_before);
}

#[test]
fn blend_recolors_a_colorized_gray_image_without_alpha() {
    let (mut s, middle, _) = blend_with_colorized_middle(false);
    assert_eq!(s.execute("edit.colors.blendHorizontally", &json!({})).unwrap(), json!({"changed": 1}));
    assert_eq!(colorize(&s, middle), Some(Paint::solid(Color::rgb(0.5, 0.5, 0.5))));
}

/// A colorized image shows a fill and no stroke, so selecting it loads them for new art as any
/// object without a stroke does (the weight stays).
#[test]
fn selecting_a_colorized_image_gives_new_art_its_fill_and_no_stroke() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 5.0})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(s.paint.fill.color().map(|c| c.to_hex()), Some("#336699".into()));
    assert_eq!((s.paint.stroke.clone(), s.paint.stroke_width), (Paint::None, 5.0));
}

#[test]
fn fill_proxy_invert_recolors_a_colorized_gray_image_and_undo_restores_it() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    let before = colorize(&s, id).unwrap();
    assert_eq!(s.execute("paint.invert", &json!({})).unwrap(), json!({"changed": 1, "notChanged": {"locked": 0, "hidden": 0}}));
    assert_eq!(colorize(&s, id).and_then(|p| p.color()).map(|c| c.to_hex()), Some("#cc9966".into()));
    assert_eq!(s.proxy_paints().0.color().map(|c| c.to_hex()), Some("#cc9966".into()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), Some(before));
}

#[test]
fn fill_proxy_complement_recolors_a_colorized_gray_image_and_undo_restores_it() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = colorize(&s, id).unwrap();
    let expected = Paint::solid(Color::rgb8(0, 255, 255));
    assert_eq!(s.execute("paint.complement", &json!({})).unwrap(), json!({"changed": 1, "notChanged": {"locked": 0, "hidden": 0}}));
    assert_eq!(colorize(&s, id), Some(expected.clone()));
    assert_eq!(s.proxy_paints().0, expected);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), Some(before));
}

#[test]
fn stroke_proxy_invert_leaves_a_colorized_image_fill_unchanged() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    let before = colorize(&s, id);
    let key = image_key(&s, id);
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().paint.color(), Some(Color::rgb8(255, 0, 0)));
    assert_eq!(s.execute("paint.invert", &json!({"stroke": true})).unwrap(), json!({"changed": 1, "notChanged": {"locked": 0, "hidden": 0}}));
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().paint.color(), Some(Color::rgb8(0, 255, 255)));
    assert_eq!(colorize(&s, id), before);
    assert_eq!(image_key(&s, id), key);
}

#[test]
fn edit_colors_invert_without_fill_recolors_a_colorized_images_stroke() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#ff0000"})).unwrap();
    let before = colorize(&s, id);
    let key = image_key(&s, id);
    assert_eq!(
        s.execute("edit.colors.invert", &json!({"fill": false, "stroke": true})).unwrap(),
        json!({"changed": 1, "notChanged": {"locked": 0, "hidden": 0}})
    );
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.stroke().unwrap().paint.color(), Some(Color::rgb8(0, 255, 255)));
    assert_eq!(colorize(&s, id), before);
    assert_eq!(image_key(&s, id), key);
}

#[test]
fn colorized_alpha_image_rejects_a_recolored_spot_but_accepts_inverted_black() {
    let mut s = session();
    let id = image(&mut s, "alpha", gray(true));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let before = colorize(&s, id);
    for cmd in ["paint.invert", "paint.complement", "edit.colors.invert"] {
        let e = s.execute(cmd, &json!({"includeImages": false})).unwrap_err().to_string();
        assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{cmd}: {e}");
        assert_eq!(colorize(&s, id), before, "{cmd}");
    }
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("paint.invert", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(255, 255, 255))));
}

#[test]
fn edit_colors_recolors_an_image_colorize_with_pixels_excluded() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let before = colorize(&s, id);
    assert_eq!(
        s.execute("edit.colors.invert", &json!({"includeImages": false})).unwrap(),
        json!({"changed": 1, "notChanged": {"locked": 0, "hidden": 0}})
    );
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(0, 255, 255))));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), before);
}

#[test]
fn edit_colors_invert_recolors_colorize_without_changing_pixels_and_undo_restores() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    let before = colorize(&s, id);
    let key = image_key(&s, id);
    assert_eq!(s.execute("edit.colors.invert", &json!({})).unwrap(), json!({"changed": 1, "notChanged": {"locked": 0, "hidden": 0}}));
    assert_eq!(colorize(&s, id).and_then(|p| p.color()).map(|c| c.to_hex()), Some("#cc9966".into()));
    assert_eq!(image_key(&s, id), key);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), before);
    assert_eq!(image_key(&s, id), key);
}

#[test]
fn edit_colors_invert_recolors_colorized_image_inside_group() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let shape = NodeId(shape["id"].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0, shape.0]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap();
    assert!(s.execute("edit.colors.invert", &json!({"ids": [group["id"]]})).unwrap()["changed"].as_u64().unwrap() >= 1);
    assert_eq!(colorize(&s, id).and_then(|p| p.color()).map(|c| c.to_hex()), Some("#cc9966".into()));
}

#[test]
fn edit_colors_invert_without_fill_leaves_colorized_image_unchanged() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#336699"})).unwrap();
    let before = colorize(&s, id);
    let key = image_key(&s, id);
    assert_eq!(s.execute("edit.colors.invert", &json!({"fill": false})).unwrap(), json!({"changed": 0, "notChanged": {"locked": 0, "hidden": 0}}));
    assert_eq!(colorize(&s, id), before);
    assert_eq!(image_key(&s, id), key);
}

#[test]
fn recolor_apply_recolors_a_colorized_image_and_checks_alpha() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    assert_eq!(s.execute("recolor.apply", &json!({"map": {"#ff0000": "#00ff00"}, "includeImages": false})).unwrap()["changed"], 1);
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(0, 255, 0))));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(255, 0, 0))));

    let mut s = session();
    let id = image(&mut s, "alpha", gray(true));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let before = colorize(&s, id);
    let e = s.execute("recolor.apply", &json!({"map": {"cmyk 0 100 100 0": "#00ff00"}, "includeImages": false})).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!(colorize(&s, id), before);
}

#[test]
fn proxy_invert_recolors_a_colorized_image_and_another_fill_in_one_undo_step() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let shape = NodeId(shape["id"].as_u64().unwrap());
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, shape.0]})).unwrap();
    let undo = s.doc().unwrap().history.undo.len();
    assert_eq!(s.execute("paint.invert", &json!({})).unwrap(), json!({"changed": 2, "notChanged": {"locked": 0, "hidden": 0}}));
    assert_eq!(s.doc().unwrap().history.undo.len(), undo + 1);
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(0, 255, 255))));
    assert_eq!(s.doc().unwrap().doc.node(shape).unwrap().appearance.fill().unwrap().paint.color(), Some(Color::rgb8(255, 255, 0)));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(255, 0, 0))));
    assert_eq!(s.doc().unwrap().doc.node(shape).unwrap().appearance.fill().unwrap().paint.color(), Some(Color::rgb8(0, 0, 255)));
}

#[test]
fn colorized_gray_image_is_flattened_for_pdf_13() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    assert!(!s.doc().unwrap().doc.layers[0].shows_transparency());
    let plain = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    assert!(
        plain["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("transparency is flattened")),
        "{}",
        plain["warnings"]
    );

    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    assert!(s.doc().unwrap().doc.layers[0].shows_transparency());
    let tinted = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    assert!(
        tinted["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened")),
        "{}",
        tinted["warnings"]
    );
    let bytes = vectorcraft_format::base64_decode(tinted["dataBase64"].as_str().unwrap()).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/SMask"), "PDF 1.3 has no soft mask");
}

#[test]
fn colorized_gray_image_is_flattened_for_pdf_x_1a() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    let out = s.execute("document.exportPdf", &json!({"standard": "pdfX1a"})).unwrap();
    assert!(out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened")), "{}", out["warnings"]);
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    assert!(!String::from_utf8_lossy(&bytes).contains("/SMask"), "PDF/X-1a has no soft mask");
}

/// A colorized image with a gray pixel is left out; one of black and white pixels is written as an
/// image mask and kept.
#[test]
fn colorized_gray_image_is_omitted_from_legacy_ai_when_requested() {
    let mut s = session();
    let mid = png(image::DynamicImage::ImageLuma8(image::GrayImage::from_raw(2, 1, vec![0, 128]).unwrap()));
    let id = image(&mut s, "mid", mid);
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    let out = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "omit"})).unwrap();
    assert!(out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("are left out")), "{}", out["warnings"]);
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    let out = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "omit"})).unwrap();
    assert!(!out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("are left out")), "{}", out["warnings"]);
}

#[test]
fn eps_export_writes_a_colorized_image_in_its_spot_ink_without_flattening() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink", "ids": [id.0]})).unwrap();
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    assert!(out["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("transparency is flattened")), "{}", out["warnings"]);
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let ps = String::from_utf8_lossy(&bytes);
    assert!(ps.contains("imagemask") && ps.contains("/Separation (Ink) cvn"), "the image prints on the Ink plate");
    assert!(ps.contains("%%DocumentCustomColors: (Ink)"));

    // Opacity still flattens it.
    s.execute("transparency.set", &json!({"ids": [id.0], "opacity": 50})).unwrap();
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    assert!(out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened")), "{}", out["warnings"]);
}

/// A colorized grayscale image with half-transparent pixels prints in its ink over art of a process
/// color.
#[test]
fn eps_export_writes_a_see_through_colorized_image_in_its_spot_ink() {
    let mut s = session();
    let half = png(image::DynamicImage::ImageLumaA8(image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 0, 128]).unwrap()));
    let id = image(&mut s, "gray", half);
    s.execute("paint.setFill", &json!({"swatch": "Ink", "ids": [id.0]})).unwrap();
    let under = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 2, "height": 1})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffdd00", "ids": [under]})).unwrap();
    s.execute("object.arrange.sendToBack", &json!({})).unwrap();
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    assert!(out["warnings"].as_array().unwrap().iter().all(|w| !w.as_str().unwrap().contains("transparency is flattened")), "{}", out["warnings"]);
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let ps = String::from_utf8_lossy(&bytes);
    assert!(ps.contains("/VCsp0 [/Separation (Ink) cvn"), "the Ink plate");
    // The color space set last before the image's own two pixels.
    let (before, _) = ps.split_once("/Width 2 /Height 1 ").expect("the image keeps its pixels");
    let (space, _) = before.rsplit_once(" setcolorspace").expect("the image's color space");
    assert!(space.ends_with("VCsp0"), "the image prints on the Ink plate");
}

#[test]
fn eps_export_still_flattens_a_colorize_paint_on_a_color_image() {
    let mut s = session();
    let rgb = png(image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 1, vec![0, 128, 255, 255, 0, 0]).unwrap()));
    let id = image(&mut s, "rgb", rgb);
    s.edit("Colorize", |d, _| {
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
        Ok(())
    })
    .unwrap();
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    assert!(out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened")), "{}", out["warnings"]);
}

/// A linked image showing the missing-link placeholder draws uncolorized, so its colorize paint
/// doesn't flatten it in EPS or PDF 1.3 export.
#[test]
fn a_colorized_missing_link_placeholder_is_not_flattened() {
    let mut s = session();
    let bytes = std::sync::Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
    let id = image(&mut s, "pic", ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() });
    s.edit("Colorize", |d, _| {
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
        Ok(())
    })
    .unwrap();
    let flattened =
        |out: &serde_json::Value| out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().unwrap().contains("transparency is flattened"));
    let eps = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    assert!(!flattened(&eps), "{}", eps["warnings"]);
    let pdf = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    assert!(!flattened(&pdf), "{}", pdf["warnings"]);
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(255, 0, 0))), "the image keeps its paint");
}

/// A fill color on a colorized image that shows the missing-link placeholder recolors the image,
/// as the Fill proxy shows its colorize paint, and adds no fill item.
#[test]
fn a_fill_color_recolors_a_colorized_missing_link_placeholder() {
    let mut s = session();
    let bytes = std::sync::Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
    let id = image(&mut s, "pic", ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() });
    s.edit("Colorize", |d, _| {
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0))));
        Ok(())
    })
    .unwrap();
    let appearance = s.doc().unwrap().doc.node(id).unwrap().appearance.clone();
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [id.0]})).unwrap();
    assert_eq!(colorize(&s, id).and_then(|p| p.color()).map(|c| c.to_hex()), Some("#0000ff".into()));
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance, appearance, "no fill item");
    assert_eq!(s.proxy_paints().0.color().map(|c| c.to_hex()), Some("#0000ff".into()));
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorize(&s, id), Some(Paint::solid(Color::rgb8(255, 0, 0))));
}

/// The pixels behind the placeholder may have an alpha channel, so a missing-link image colorized
/// with a spot color takes another spot color, black or white, and refuses a process color.
#[test]
fn a_colorized_missing_link_placeholder_in_a_spot_color_refuses_a_process_color() {
    let mut s = session();
    let bytes = std::sync::Arc::new(vectorcraft_doc::links::missing_placeholder().unwrap());
    let id = image(&mut s, "pic", ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() });
    s.execute("swatch.new", &json!({"name": "Ink 2", "color": {"c": 100, "m": 0, "y": 0, "k": 0}, "spot": true})).unwrap();
    s.edit("Colorize", |d, _| {
        let ink = Paint::Solid { color: Color::rgb8(255, 0, 0), swatch: Some("Ink".into()), tint: 1.0 };
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(ink));
        Ok(())
    })
    .unwrap();
    let before = colorize(&s, id);
    let e = s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [id.0]})).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!(colorize(&s, id), before);
    s.execute("paint.setFill", &json!({"swatch": "Ink 2", "ids": [id.0]})).unwrap();
    assert!(matches!(colorize(&s, id), Some(Paint::Solid { swatch: Some(w), .. }) if w == "Ink 2"), "{:?}", colorize(&s, id));
}

#[test]
fn flattened_colorized_image_shows_the_art_under_white_pixels() {
    let mut s = session();
    let background = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff", "ids": [background]})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true, "ids": [background]})).unwrap();
    let id = image(&mut s, "gray", gray(false));
    s.edit("Scale image", |d, _| {
        if let NodeKind::Image(im) = &mut d.node_mut(id).unwrap().kind {
            im.xf = craft_geom::Affine::scale(20.0);
        }
        Ok(())
    })
    .unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000", "ids": [id.0]})).unwrap();
    s.execute("object.arrange.bringToFront", &json!({"ids": [id.0]})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    let flat = crate::cmd::flatten::flatten_document(doc, &options).unwrap().unwrap();
    let region = craft_geom::Rect::new(0.0, 0.0, 40.0, 20.0);
    let before = vectorcraft_render::Renderer::new().render_region(doc, region, 1.0, true);
    let after = vectorcraft_render::Renderer::new().render_region(&flat, region, 1.0, true);
    for (x, expected) in [(10, [255, 0, 0]), (30, [0, 0, 255])] {
        let a = before.pixel(x, 10);
        let b = after.pixel(x, 10);
        for channel in 0..3 {
            assert!((i16::from(a[channel]) - i16::from(b[channel])).abs() <= 10, "x={x}: {a:?} became {b:?}");
            assert!((i16::from(b[channel]) - expected[channel]).abs() <= 10, "x={x}: {b:?}");
        }
    }
}

#[test]
fn a_fill_color_colorizes_a_gray_image_and_none_takes_it_off() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink", "tint": 40})).unwrap();
    let Some(Paint::Solid { swatch, tint, .. }) = colorize(&s, id) else { panic!("not colorized: {:?}", colorize(&s, id)) };
    assert_eq!((swatch.as_deref(), tint), (Some("Ink"), 0.4));
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert!(n.appearance.items.is_empty(), "no fill item over the image");
    assert_eq!(s.proxy_paints().0, colorize(&s, id).unwrap(), "the Fill proxy shows the color");
    // A process color too.
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert!(matches!(colorize(&s, id), Some(Paint::Solid { swatch: None, .. })));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(matches!(colorize(&s, id), Some(Paint::Solid { swatch: Some(_), .. })), "undo restores the spot color");
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert_eq!(colorize(&s, id), None);
    // `none` takes the color off after an edit that leaves the image pixels gray.
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let key = image_key(&s, id);
    s.execute("edit.colors.invert", &json!({"includeImages": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(im.key, key);
    assert!(d.image_blob(im).and_then(|b| b.gray_source()).is_some(), "the pixels remain gray");
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert_eq!(colorize(&s, id), None);

    // `none` also takes the color off when a colorized image has color pixels.
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.edit("Replace Image", |d, _| {
        d.images.insert("rgb".into(), png(image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap())));
        if let Some(node) = d.node_mut(id)
            && let NodeKind::Image(im) = &mut node.kind
        {
            im.key = "rgb".into();
        }
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!() };
    assert_eq!(d.image_blob(im).and_then(|b| b.gray_source()), None, "the pixels are no longer gray");
    assert!(colorize(&s, id).is_some());
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert_eq!(colorize(&s, id), None);
}

#[test]
fn an_image_with_alpha_takes_a_spot_color_black_or_white_only() {
    let mut s = session();
    let id = image(&mut s, "alpha", gray(true));
    let e = s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap_err().to_string();
    assert!(e.contains("a process color can't colorize a grayscale image with transparency"), "{e}");
    assert_eq!(colorize(&s, id), None);
    s.execute("paint.setFill", &json!({"color": {"gray": 100}})).unwrap();
    assert!(colorize(&s, id).is_some(), "black");
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    assert!(matches!(colorize(&s, id), Some(Paint::Solid { swatch: Some(_), .. })));
}

/// A swatch edit that would leave an image with alpha in a process color is refused, as
/// `paint.setFill` refuses one.
#[test]
fn swatch_edits_keep_an_image_with_alpha_out_of_process_colors() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Other", "color": {"c": 100, "m": 0, "y": 0, "k": 0}, "global": true})).unwrap();
    let id = image(&mut s, "alpha", gray(true));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let before = colorize(&s, id);
    let message = "a process color can't colorize a grayscale image with transparency";
    for (cmd, p) in [
        ("swatch.edit", json!({"name": "Ink", "spot": false})),
        ("swatch.edit", json!({"name": "Ink", "spot": false, "global": false})),
        ("swatch.setSpot", json!({"name": "Ink", "spot": false})),
        ("swatch.delete", json!({"names": ["Ink"]})),
        ("swatch.merge", json!({"names": ["Other", "Ink"]})),
        ("swatch.resetDefaults", json!({"replace": true})),
    ] {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains(message), "{cmd} {p}: {e}");
        assert_eq!(colorize(&s, id), before, "{cmd} {p} left the image as it was");
    }
    // A new color for the spot swatch keeps it a spot color.
    s.execute("swatch.edit", &json!({"name": "Ink", "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    // An image without alpha takes a process color.
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("swatch.edit", &json!({"name": "Ink", "spot": false})).unwrap();
    assert!(colorize(&s, id).is_some());
}

/// With the Appearance panel's active item on a fill of the image, the paint goes to that fill.
#[test]
fn the_active_fill_item_takes_the_paint_instead() {
    let mut s = session();
    let id = image(&mut s, "alpha", gray(true));
    s.execute("appearance.addFill", &json!({})).unwrap();
    let index = s.doc().unwrap().doc.node(id).unwrap().appearance.items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": index})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_eq!(colorize(&s, id), None);
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    let blue = vectorcraft_color::Color::rgb(0.0, 0.0, 1.0);
    assert_eq!(n.appearance.fill().and_then(|f| f.paint.color()), Some(blue), "the fill item took the color");
}

/// `none` on a gray image without a color takes the paint off its fill item.
#[test]
fn none_on_a_gray_image_without_a_color_clears_its_fill_item() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("appearance.addFill", &json!({})).unwrap();
    let index = s.doc().unwrap().doc.node(id).unwrap().appearance.items.iter().position(|it| it.is_fill()).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": index})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("appearance.setActiveItem", &json!({"index": null})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert_eq!(colorize(&s, id), None);
    let n = s.doc().unwrap().doc.node(id).unwrap().clone();
    assert_eq!(n.appearance.fill().map(|f| &f.paint), Some(&Paint::None), "the fill item's paint is none");
}

#[test]
fn a_color_image_takes_a_fill_item_as_before() {
    let mut s = session();
    let rgb = png(image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 1, vec![255, 0, 0, 0, 0, 255]).unwrap()));
    let id = image(&mut s, "rgb", rgb);
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_eq!(colorize(&s, id), None);
    assert!(s.doc().unwrap().doc.node(id).unwrap().appearance.fill().is_some(), "a fill item, as before");
}

#[test]
fn overprint_fill_makes_a_colorized_images_color_overprint() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    let overprints = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().colorize_overprints();
    // Before the image is colorized it has no fill to overprint.
    let r = s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert_eq!(r["changed"], 0);
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let r = s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert_eq!(r["changed"], 1);
    assert!(overprints(&s));
    assert_eq!(s.execute("attributes.info", &json!({})).unwrap()["overprintFill"], true);
    // A second time nothing changes, and no undo step is recorded.
    let r = s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert_eq!(r["changed"], 0);

    // Native files keep it.
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert!(back.node(id).unwrap().colorize_overprints());

    // EPS turns overprinting on for the image's ink.
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": false})).unwrap();
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let ps = String::from_utf8_lossy(&bytes);
    let (Some(on), Some(mask)) = (ps.find("true op"), ps.find("imagemask")) else { panic!("{ps}") };
    assert!(on < mask, "overprint is on before the image is drawn");

    // A legacy .ai file writes the image mask with its fill overprint, which opens again.
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    let mut t = Session::new();
    t.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let mut opened = vec![];
    t.doc().unwrap().doc.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            opened.push(n.colorize_overprints());
        }
    });
    assert_eq!(opened, [true]);

    s.execute("edit.undo", &json!({})).unwrap();
    assert!(!overprints(&s), "undo makes it knock out again");
    assert_eq!(s.execute("attributes.info", &json!({})).unwrap()["overprintFill"], false);

    // Taking the color off drops its overprint, so a new color knocks out.
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    assert!(!s.doc().unwrap().doc.node(id).unwrap().extras().colorize_overprint);
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    assert!(!overprints(&s), "a new color starts knocking out");
}

/// Overprint Black and Print Ink Fixes' Remove White Overprint treat a colorized image's color as
/// its fill.
#[test]
fn overprint_black_and_print_fixes_reach_a_colorized_images_color() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200, "colorMode": "cmyk"})).unwrap();
    let id = image(&mut s, "gray", gray(false));
    let overprints = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().colorize_overprints();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    let v = s.execute("edit.colors.overprintBlack", &json!({})).unwrap();
    assert!(overprints(&s), "a black image overprints: {v}");
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert!(overprints(&s), "a new color keeps the flag");
    let v = s.execute("addon.color.printFixes", &json!({"removeWhiteOverprint": true})).unwrap();
    assert_eq!(v["whiteOverprintRemoved"], 1, "{v}");
    assert!(!overprints(&s), "white knocks out again");
    // A white spot ink is an ink: Remove White Overprint leaves its overprint.
    s.execute("swatch.new", &json!({"name": "Opaque White", "color": {"c": 0, "m": 0, "y": 0, "k": 0}, "spot": true})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Opaque White"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert!(overprints(&s), "the spot white overprints");
    let v = s.execute("addon.color.printFixes", &json!({"removeWhiteOverprint": true})).unwrap();
    assert_eq!(v["whiteOverprintRemoved"], 0, "{v}");
    assert!(overprints(&s), "the spot white keeps overprinting");
}

/// A flattening for a file that writes colorized images in their ink (EPS) keeps the image, and
/// without Preserve Overprints its color knocks out again, as fills do; with it, the color keeps
/// overprinting.
#[test]
fn flattening_without_preserve_overprints_drops_a_colorized_images_overprint() {
    let mut s = session();
    image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    // A translucent square elsewhere gives the flattener something to flatten.
    let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    let overprints = |preserve: bool| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        (options.keeps_colorize, options.preserve_overprints) = (true, preserve);
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        let mut found = vec![];
        flat.walk(|n| {
            if matches!(n.kind, NodeKind::Image(_)) {
                found.push(n.colorize_overprints());
            }
        });
        found
    };
    assert_eq!(overprints(true), [true]);
    assert_eq!(overprints(false), [false]);
}

/// Flattening without Preserve Overprints also clears the overprint an image keeps after its
/// color was removed, so a color given to it later knocks out.
#[test]
fn flattening_without_preserve_overprints_clears_an_uncolored_images_overprint() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    let mut d = (*s.doc().unwrap().doc).clone();
    let Some(n) = d.node_mut(id) else { panic!("the image") };
    n.extras_mut().colorize = None;
    assert!(n.extras().colorize_overprint && !n.colorize_overprints(), "the flag outlives the color");
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    (options.keeps_colorize, options.preserve_overprints) = (true, false);
    let flat = crate::cmd::flatten::flatten_document(&d, &options).unwrap().unwrap();
    let mut found = vec![];
    flat.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) {
            found.push(n.extras().colorize_overprint);
        }
    });
    assert_eq!(found, [false]);
}

/// The colorized images of `flat`: each one's id, whether its color overprints and whether it is
/// opaque.
fn colorized_images(flat: &vectorcraft_doc::Document) -> Vec<(NodeId, bool, bool)> {
    let mut found = vec![];
    flat.walk(|n| {
        if matches!(n.kind, NodeKind::Image(_)) && n.extras().colorize.is_some() {
            found.push((n.id, n.colorize_overprints(), n.colorize_opaque()));
        }
    });
    found
}

/// A flattening for a file without transparency (PDF 1.3, PDF/X-1a) with Preserve Overprints keeps
/// an image whose color overprints in its ink, made opaque so its white pixels need no soft mask.
/// Without Preserve Overprints, without the overprint, or under translucent art, it is rasterized.
#[test]
fn flattening_with_preserve_overprints_keeps_an_overprinting_colorized_image_in_its_ink() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let flatten = |s: &Session, preserve: bool| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        options.no_transparency = Some(Default::default());
        (options.clip_complex_regions, options.preserve_overprints) = (true, preserve);
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        colorized_images(&flat)
    };
    assert_eq!(flatten(&s, true), [], "a color that knocks out is rasterized");
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert_eq!(flatten(&s, true), [(id, true, true)]);
    assert_eq!(flatten(&s, false), [], "without Preserve Overprints it is rasterized");
    assert!(!s.doc().unwrap().doc.node(id).unwrap().colorize_opaque(), "the document is unchanged");
    // Translucent art over it makes it part of the transparency.
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    assert_eq!(flatten(&s, true), []);
}

/// Object › Flatten Transparency with Preserve Overprints keeps an overprinting colorized image in
/// its ink and makes it opaque, as one undo step.
#[test]
fn flatten_transparency_keeps_an_overprinting_colorized_image_opaque() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    let out = s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(out["rasterized"], 0, "{out}");
    assert_eq!(colorized_images(&s.doc().unwrap().doc), [(id, true, true)]);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(colorized_images(&s.doc().unwrap().doc), [(id, true, false)]);
}

/// Rediscovering the text in a placed Repeat must retain the planned opacity of an unrelated image.
#[test]
fn flatten_repeat_text_keeps_the_planned_opaque_image_sibling() {
    let mut s = session();
    let image = overprinting_image(&mut s);
    s.execute("text.create", &json!({"x": 80, "y": 70, "size": 18, "text": "Hi"})).unwrap();
    let repeat = s.execute("object.repeat.grid", &json!({"rows": 2, "cols": 2, "hSpacing": 8, "vSpacing": 8})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [image.0, repeat]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let out = s.execute("object.flattenTransparency", &json!({"ids": [group], "textToOutlines": true})).unwrap();
    assert_eq!(out["rasterized"], 0, "{out}");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(colorized_images(doc), [(image, true, true)]);
    doc.node(NodeId(group)).unwrap().walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Text(_))));
}

/// The planner conservatively rasterizes a colorized image within a Repeat, whose ink coverage
/// cannot be classified separately from the containing Repeat.
#[test]
fn flatten_repeat_text_keeps_the_conservative_image_rasterization() {
    let mut s = session();
    let image = overprinting_image(&mut s);
    let text = s.execute("text.create", &json!({"x": 45, "y": 40, "size": 18, "text": "Hi"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [image.0, text]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let repeat = s.execute("object.repeat.grid", &json!({"rows": 2, "cols": 2, "hSpacing": 8, "vSpacing": 8})).unwrap()["id"].as_u64().unwrap();
    let out = s.execute("object.flattenTransparency", &json!({"ids": [repeat], "textToOutlines": true})).unwrap();
    assert_eq!(out["rasterized"], 1, "{out}");
    let doc = &s.doc().unwrap().doc;
    assert!(colorized_images(doc).is_empty());
    let result = NodeId(out["ids"][0].as_u64().unwrap());
    doc.node(result).unwrap().walk(&mut |n| assert!(!matches!(n.kind, NodeKind::Repeat(_) | NodeKind::Text(_))));
}

/// The pixels the canvas draws for `s`'s document at 20 px a point, with Overprint Preview `on` or
/// off.
fn canvas(s: &Session, on: bool) -> vectorcraft_render::Rendered {
    let opts = vectorcraft_render::RenderOptions { overprint_preview: on, smooth_images: false, ..Default::default() };
    vectorcraft_render::Renderer::new().render(&s.doc().unwrap().doc, 40, 20, craft_geom::Affine::scale(20.0), &opts)
}

/// An overprinting colorized image over a cyan square, which Flatten Transparency keeps in its ink
/// and makes opaque, still shows the square through its white pixel on the canvas with Overprint
/// Preview off, as it did before. With Overprint Preview on, its color still overprints the cyan.
#[test]
fn flatten_transparency_keeps_the_canvas_of_an_overprinting_colorized_image() {
    let mut s = session();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 2, "height": 1})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let id = s
        .edit("Place", |d, sel| {
            d.images.insert("gray".into(), gray(false));
            let id = d.alloc_id();
            let im = vectorcraft_doc::ImageObject {
                key: "gray".into(),
                width: 2,
                height: 1,
                xf: Default::default(),
                link: None,
                placement: Default::default(),
                pixels: None,
            };
            let layer = d.default_layer();
            let top = layer.and_then(|l| d.node(l)).and_then(|l| l.children()).map_or(0, |c| c.len());
            d.insert(layer, top, Node::new(id, NodeKind::Image(Box::new(im))))?;
            sel.set([id]);
            Ok(id)
        })
        .unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    let (before, previewed) = (canvas(&s, false), canvas(&s, true));
    let cyan = before.pixel(30, 10);
    assert!(cyan[0] < 64 && cyan[2] > 192, "the white pixel shows the square before flattening, got {cyan:?}");
    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(colorized_images(&s.doc().unwrap().doc), [(id, true, true)], "kept in its ink and opaque");
    let after = canvas(&s, false);
    for x in [10, 30] {
        assert_eq!(after.pixel(x, 10), before.pixel(x, 10), "Overprint Preview off: pixel {x} draws as before flattening");
    }
    let after = canvas(&s, true);
    for x in [10, 30] {
        let (now, then) = (after.pixel(x, 10), previewed.pixel(x, 10));
        let most = now.iter().zip(then).map(|(a, b)| a.abs_diff(b)).max();
        assert!(most.is_some_and(|d| d <= 2), "Overprint Preview on: pixel {x} is {now:?}, before flattening {then:?}");
    }
    let (knocked, overprinted) = (before.pixel(10, 10), after.pixel(10, 10));
    assert!(knocked[0] > 128 && overprinted[0] < 128, "the ink overprints the cyan: {overprinted:?}, knocking out {knocked:?}");
    assert!(after.pixel(30, 10)[2] > 192, "the white pixel shows the square with Overprint Preview on");
}

/// An overprinting colorized image with see-through pixels is flattened: made opaque, those
/// pixels would stay see-through.
#[test]
fn flatten_transparency_flattens_an_overprinting_colorized_image_with_pixel_alpha() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(true));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [id.0], "preserveAlpha": false})).unwrap();
    assert!(colorized_images(&s.doc().unwrap().doc).iter().all(|(_, _, opaque)| !opaque), "not made opaque");
}

/// Flattening only an overprinting colorized image leaves it transparency when transparent art
/// outside the flattening reaches it: made opaque, it would change what that art composites with.
#[test]
fn flatten_transparency_leaves_an_overprinting_colorized_image_under_unselected_transparency() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert!(colorized_images(&s.doc().unwrap().doc).iter().all(|(_, _, opaque)| !opaque), "not made opaque");
}

/// An overprinting colorized image whose header reads but whose pixels can't be decoded is not
/// made opaque: its pixels were never checked for alpha.
#[test]
fn flatten_transparency_leaves_an_overprinting_colorized_image_it_cannot_decode() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    crate::tests::menucmds::cut_pixels(&mut s, id);
    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert!(colorized_images(&s.doc().unwrap().doc).iter().all(|(_, _, opaque)| !opaque), "not made opaque");
}

/// Translucent art over a white overprinting colorized image keeps it transparency, although the
/// white puts down no ink.
#[test]
fn flatten_transparency_leaves_a_white_overprinting_colorized_image_under_unselected_transparency() {
    let mut s = session();
    s.execute("document.setup", &json!({"discardWhiteOverprint": false})).unwrap();
    let id = overprinting_image(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("transparency.set", &json!({"ids": [square], "opacity": 50})).unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert!(colorized_images(&s.doc().unwrap().doc).iter().all(|(_, _, opaque)| !opaque), "not made opaque");
}

/// An opaque colorized image whose pixels have alpha (one relinked to such a file) composites
/// them with the art below, so an overprinting colorized image under it stays transparency.
#[test]
fn flatten_transparency_leaves_an_overprinting_colorized_image_under_an_opaque_image_with_alpha() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Other", "color": {"c": 0, "m": 0, "y": 100, "k": 0}, "spot": true})).unwrap();
    let id = overprinting_image(&mut s);
    let above = image(&mut s, "alpha", gray(true));
    s.execute("paint.setFill", &json!({"swatch": "Other"})).unwrap();
    s.edit("Opaque", |d, _| {
        d.node_mut(above).unwrap().extras_mut().colorize_opaque = true;
        Ok(())
    })
    .unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    let images = colorized_images(&s.doc().unwrap().doc);
    assert!(images.contains(&(above, false, true)), "the image above is left as it is: {images:?}");
    assert!(!images.iter().any(|(n, _, opaque)| *n != above && *opaque), "not made opaque: {images:?}");
}

/// Preserve Overprints keeps only an image whose color really overprints: a white color that
/// Discard White Overprint knocks out is rasterized, and the image is not made opaque.
#[test]
fn flattening_rasterizes_a_white_colorized_image_that_discard_white_overprint_knocks_out() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    assert!(s.doc().unwrap().doc.node(id).unwrap().colorize_overprints(), "the flag is set");
    let flatten = |s: &Session| {
        let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        options.no_transparency = Some(Default::default());
        options.clip_complex_regions = true;
        let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
        colorized_images(&flat)
    };
    s.execute("document.setup", &json!({"discardWhiteOverprint": true})).unwrap();
    assert_eq!(flatten(&s), [], "a white that knocks out is rasterized");
    s.execute("document.setup", &json!({"discardWhiteOverprint": false})).unwrap();
    assert_eq!(flatten(&s), [(id, true, true)], "a white that overprints is kept");
}

/// Flatten Transparency leaves a hidden overprinting colorized image inside a group as it is: the
/// group has no transparency, so the command changes nothing.
#[test]
fn flatten_transparency_leaves_a_hidden_overprinting_colorized_image_alone() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id.0, square]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.hide", &json!({"ids": [id.0]})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let out = s.execute("object.flattenTransparency", &json!({"ids": [group]})).unwrap();
    assert_eq!((out["rasterized"].as_u64(), out["vector"].as_u64()), (Some(0), Some(0)), "{out}");
    assert_eq!(colorized_images(&s.doc().unwrap().doc), [(id, true, false)]);
    assert!(std::sync::Arc::ptr_eq(&s.doc().unwrap().doc, &before), "no edit was made");
}

/// The flattening of the document with the low preset, as PDF 1.3 export flattens it.
fn flattened(s: &Session) -> vectorcraft_doc::Document {
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap()
}

/// A selected grayscale image colorized with the Ink swatch, overprinting.
fn overprinting_image(s: &mut Session) -> NodeId {
    let id = image(s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    id
}

/// Inside a knockout group an overprinting colorized image stays transparency: the group's
/// knockout is flattened with it instead of being dropped.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_in_a_knockout_group() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap();
    // Not in the image's ink, which new art takes from the image's color.
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept outside a knockout group");
    s.execute("select.set", &json!({"ids": [id.0, square]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"knockout": "on"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized inside one");
}

/// An overprinting colorized image in a blend object whose translucent steps knock each other out
/// stays transparency, as in a knockout group. Opaque steps, or steps that show through each other,
/// leave it in its ink.
#[test]
fn an_overprinting_colorized_image_in_a_blend_that_knocks_out_stays_transparency() {
    use vectorcraft_doc::{BlendSpec, Knockout};

    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1, "height": 1})).unwrap()["id"].as_u64().unwrap();
    let kept = |knockout: Knockout, opacity: f32| {
        let mut d = (*s.doc().unwrap().doc).clone();
        let mut square = d.node(NodeId(square)).unwrap().clone();
        square.opacity = opacity;
        let children = vec![d.node(id).unwrap().clone().into(), square.into()];
        let mut blend = Node::new(d.alloc_id(), NodeKind::Blend { children, spec: Box::new(BlendSpec::default()) });
        blend.knockout = knockout;
        let (blend_id, layer) = (blend.id, d.layers[0].id);
        d.insert(Some(layer), 0, blend).unwrap();
        let options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
        let mut out = Default::default();
        let white = vectorcraft_doc::overprint::DiscardWhite::of(&d);
        options.overprinting_colorize_of(&d, blend_id, &white, &mut Default::default(), &mut out);
        out.contains_key(&id)
    };
    assert!(!kept(Knockout::On, 0.5), "the steps knock out");
    assert!(kept(Knockout::On, 1.0), "opaque steps");
    assert!(kept(Knockout::Off, 0.5), "steps that show through each other");
}

/// Preserve Overprints keeps an overprinting colorized image in its ink over art that prints on
/// other plates, and rasterizes it when art reaching it prints on one of its plates: made opaque,
/// its white pixels would hide that ink.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_over_art_on_its_plates() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept over cyan");
    s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized over its own ink");
    // A process color: black art reaches the black plate of an image colorized in black.
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "cyan kept over black");
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "black rasterized over black");
}

/// A box much wider than the other art, starting far left of an overprinting colorized image,
/// still counts where it reaches the image.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_a_wide_box_in_its_ink() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    for x in [40, 60, 80, 100, 120] {
        let small = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"ids": [small], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [small], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    }
    let wide = s.execute("shape.rectangle", &json!({"x": -400, "y": 0, "width": 405, "height": 5})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [wide], "none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [wide], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept under cyan");
    s.execute("paint.setFill", &json!({"ids": [wide], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized under its own ink");
}

/// Art in an overprinting colorized image's ink inside a clip group counts only where the
/// clipping path shows it.
#[test]
fn flattening_keeps_an_overprinting_colorized_image_under_art_its_clip_hides() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let ink = |s: &mut Session, clip_at: f64| {
        let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"ids": [square], "none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
        let clip = s.execute("shape.rectangle", &json!({"x": clip_at, "y": clip_at, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
        s.execute("object.clippingMask.make", &json!({"ids": [square, clip]})).unwrap();
    };
    ink(&mut s, 50.0);
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept where the clip hides the ink");
    ink(&mut s, 0.0);
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized where the clip shows it");
}

/// A symbol instance counts as reaching every plate where its art draws, which can be far from
/// the instance's origin.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_a_symbols_art() {
    let beside = |size: f64| {
        let mut s = session();
        let id = overprinting_image(&mut s);
        s.execute("object.move", &json!({"ids": [id.0], "dx": 180, "dy": 180})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": size, "height": size})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
        s.execute("symbol.new", &json!({"name": "Big"})).unwrap();
        (id, colorized_images(&flattened(&s)))
    };
    let (id, kept) = beside(100.0);
    assert_eq!(kept, [(id, true, true)], "kept beside the art");
    assert_eq!(beside(195.0).1, [], "rasterized under it");
}

/// Art that a Transform effect moves under an overprinting colorized image reaches it there.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_art_a_transform_effect_moves() {
    let moved = |dx: f64| {
        let mut s = session();
        let id = overprinting_image(&mut s);
        let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": dx}, "ids": [square], "item": null})).unwrap();
        (id, colorized_images(&flattened(&s)))
    };
    let (id, kept) = moved(20.0);
    assert_eq!(kept, [(id, true, true)], "kept when the art stays away");
    assert_eq!(moved(-100.0).1, [], "rasterized when the art is moved over it");
}

/// With Preserve Alpha an overprinting colorized image stays transparency: made opaque, its white
/// pixels would draw.
#[test]
fn flattening_with_preserve_alpha_keeps_an_overprinting_colorized_image_transparent() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    let flat =
        |o: &crate::cmd::flatten::FlattenOptions, s: &Session| crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, o).unwrap().unwrap();
    assert_eq!(colorized_images(&flat(&options, &s)), [(id, true, true)], "kept without Preserve Alpha");
    options.preserve_alpha = true;
    assert!(colorized_images(&flat(&options, &s)).iter().all(|(_, _, opaque)| !opaque), "not made opaque with it");
}

/// When the file converts process colors to another CMYK space, a process color can print on
/// every process plate: an image in a process color is rasterized under other process art.
#[test]
fn flattening_for_a_color_conversion_rasterizes_a_process_colorized_image_under_other_art() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    let flat =
        |o: &crate::cmd::flatten::FlattenOptions, s: &Session| crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, o).unwrap().unwrap();
    assert_eq!(colorized_images(&flat(&options, &s)), [(id, true, true)], "cyan kept over black");
    options.converts_process = true;
    assert_eq!(colorized_images(&flat(&options, &s)), [], "rasterized when the colors are converted");
    // A spot ink keeps its own plate through the conversion.
    s.execute("paint.setFill", &json!({"ids": [id.0], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flat(&options, &s)), [(id, true, true)], "a spot ink kept");
}

/// Composite printing with a flattener preset counts a process color as printing on every process
/// plate when an RGB printer profile converts the PDF it prints. PostScript prints the document's
/// colors without the profile.
#[test]
fn printing_to_an_rgb_profile_rasterizes_a_process_colorized_image_under_other_art() {
    use crate::cmd::printadvanced::JobFormat;

    let mut s = session();
    let id = overprinting_image(&mut s);
    s.execute("paint.setFill", &json!({"ids": [id.0], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 100}})).unwrap();
    let print = |s: &Session, profile: &str, format: JobFormat| {
        let set: vectorcraft_pdf::PrintSettings =
            serde_json::from_value(json!({"advanced": {"flattenerPreset": "low"}, "color": {"profile": profile}})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let saved = s.prefs.flattener_presets.clone();
        let flat = crate::cmd::printadvanced::prepare_noting(
            "file.print",
            doc,
            &set,
            &saved,
            false,
            format,
            &mut crate::cmd::printadvanced::PreparedNotes::default(),
        )
        .unwrap()
        .unwrap();
        colorized_images(&flat)
    };
    let pdf = JobFormat::Pdf(vectorcraft_pdf::DocumentColors::Profile);
    let postscript = JobFormat::PostScript(vectorcraft_eps::Level::Three);
    assert_eq!(print(&s, "", pdf), [(id, true, true)], "cyan kept over black without a printer profile");
    assert_eq!(print(&s, vectorcraft_color::cms::SRGB, pdf), [], "rasterized for an RGB printer profile");
    assert_eq!(print(&s, vectorcraft_color::cms::SRGB, postscript), [(id, true, true)], "kept when PostScript prints the document's colors");
}

/// Separations that convert a spot ink to process count an image colorized with that ink as
/// printing on the process plates too.
#[test]
fn separations_converting_spots_rasterize_a_spot_colorized_image_over_process_art() {
    let mut s = session();
    s.execute("swatch.new", &json!({"name": "Other", "color": {"c": 0, "m": 0, "y": 100, "k": 0}, "spot": true})).unwrap();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let print = |s: &Session, output: serde_json::Value| {
        let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"advanced": {"flattenerPreset": "low"}, "output": output})).unwrap();
        let saved = s.prefs.flattener_presets.clone();
        let flat = crate::cmd::printadvanced::prepare("file.print", &s.doc().unwrap().doc, &set, &saved, false).unwrap().unwrap();
        colorized_images(&flat)
    };
    assert_eq!(print(&s, json!({"mode": "separations"})), [(id, true, true)], "the spot ink kept over cyan");
    let other = json!({"mode": "separations", "inks": [{"name": "Other", "convertToProcess": true}]});
    assert_eq!(print(&s, other), [(id, true, true)], "kept when only another spot ink converts");
    let ink = json!({"mode": "separations", "inks": [{"name": "Ink", "convertToProcess": true}]});
    assert_eq!(print(&s, ink), [], "rasterized when its spot ink prints on the process plates");
    assert_eq!(print(&s, json!({"mode": "separations", "spotsToProcess": true})), [], "rasterized when every spot ink converts");
}

/// A brushed stroke can paint inks of the brush's own art, so it counts as reaching every plate of
/// an overprinting colorized image it overlaps.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_under_a_brushed_stroke() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "color": {"c": 0, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept under a cyan stroke");
    s.execute("select.set", &json!({"ids": [square]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized under a brushed stroke");
}

/// A brushed stroke near an overprinting colorized image counts as far as its brush art can paint
/// past the path.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_beside_a_brushed_stroke() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 12, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "none": true})).unwrap();
    s.execute("paint.setStroke", &json!({"ids": [square], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept beside a plain stroke");
    s.execute("select.set", &json!({"ids": [square]})).unwrap();
    s.execute("brush.apply", &json!({"name": "Arrow"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized beside a brushed stroke");
}

/// A linked image whose shown pixels don't take its color draws them as they are, on any plate.
#[test]
fn flattening_rasterizes_an_overprinting_colorized_image_over_an_image_whose_pixels_refuse_its_color() {
    let mut s = session();
    let rgb = png(image::DynamicImage::ImageRgb8(image::RgbImage::from_raw(2, 1, vec![0, 128, 255, 255, 0, 0]).unwrap()));
    let under = image(&mut s, "rgb", rgb);
    s.edit("Colorize", |d, _| {
        d.node_mut(under).unwrap().extras_mut().colorize = Some(Box::new(Paint::solid(Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 })));
        Ok(())
    })
    .unwrap();
    let id = overprinting_image(&mut s);
    assert_eq!(colorized_images(&flattened(&s)).iter().find(|c| c.0 == id), None, "rasterized over pixels on every plate");
}

/// Art in an overprinting colorized image's ink on a template layer, which does not print, leaves
/// the image in its ink.
#[test]
fn flattening_keeps_an_overprinting_colorized_image_under_template_art_in_its_ink() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let template = s.execute("layer.new", &json!({"name": "Trace"})).unwrap()["id"].as_u64().unwrap();
    let square = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [square], "swatch": "Ink"})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [], "rasterized under printing art in its ink");
    s.execute("layer.setProps", &json!({"id": template, "template": true})).unwrap();
    assert_eq!(colorized_images(&flattened(&s)), [(id, true, true)], "kept under a template layer");
}

/// Two overlapping overprinting images colorized with the same spot ink stay transparency: the
/// upper one's white pixels would hide the lower one's ink on that plate.
#[test]
fn flattening_rasterizes_overlapping_overprinting_colorized_images_in_one_ink() {
    let mut s = session();
    let a = overprinting_image(&mut s);
    let b = overprinting_image(&mut s);
    let images = colorized_images(&flattened(&s));
    assert!(!images.contains(&(a, true, true)) && !images.contains(&(b, true, true)), "{images:?}");
}

/// An overprinting colorized image that its clipping path hides entirely is removed, as other
/// transparent art is.
#[test]
fn flatten_transparency_removes_an_overprinting_colorized_image_its_clip_hides() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let clip = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.clippingMask.make", &json!({"ids": [id.0, clip]})).unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [id.0]})).unwrap();
    assert_eq!(colorized_images(&s.doc().unwrap().doc), []);
}

/// An overprinting colorized image that a flattened group is composited over, as the backdrop of
/// art inside a painted clipping path, is not kept in its ink: the image would show differently
/// in the raster and outside it.
#[test]
fn flattening_keeps_no_overprinting_colorized_image_a_raster_is_composited_over() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [art], "opacity": 50})).unwrap();
    let clip = s.execute("shape.rectangle", &json!({"x": 1, "y": 0, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [clip], "color": {"c": 0, "m": 0, "y": 0, "k": 50}})).unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [id.0, art], "preserveAlpha": false})).unwrap();
    let images = colorized_images(&s.doc().unwrap().doc);
    assert!(!images.contains(&(id, true, true)), "{images:?}");
}

/// An overprinting colorized image in a group a flattened group is composited over stays in its
/// ink when it is outside the area the flattened group covers.
#[test]
fn flattening_keeps_an_overprinting_colorized_image_away_from_a_raster_over_its_group() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let square = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id.0, square]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [art], "opacity": 50})).unwrap();
    let clip = s.execute("shape.rectangle", &json!({"x": 101, "y": 100, "width": 10, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap();
    s.execute("paint.setFill", &json!({"ids": [clip], "color": {"c": 0, "m": 0, "y": 0, "k": 50}})).unwrap();
    s.execute("object.flattenTransparency", &json!({"ids": [group, art], "preserveAlpha": false})).unwrap();
    assert_eq!(colorized_images(&s.doc().unwrap().doc), [(id, true, true)]);
}

/// The Flattener Preview counts an overprinting colorized image that flattening keeps in its ink
/// among the transparent objects.
#[test]
fn flattener_preview_counts_an_overprinting_colorized_image_as_transparent() {
    let mut s = session();
    let id = overprinting_image(&mut s);
    let v = s.execute("flattener.preview", &json!({"ids": [id.0], "highlight": "transparentObjects"})).unwrap();
    assert_eq!(v["counts"]["transparentObjects"], 1, "{v}");
}

/// A placed document whose colorized image has the id of an overprinting colorized image in the
/// document is still transparency: the flattening keeps the document's image in its ink and
/// flattens the placed document, whose image knocks out.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn flattening_tells_a_placed_documents_image_from_one_with_the_same_id() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    // The placed file: one black colorized image, not overprinting, with the same id.
    let mut source = vectorcraft_doc::Document::new(20.0, 20.0);
    source.images.insert("gray".into(), gray(false));
    let same = loop {
        let next = source.alloc_id();
        if next.0 >= id.0 {
            break next;
        }
    };
    assert_eq!(same, id, "the placed image has the same id");
    let im = vectorcraft_doc::ImageObject {
        key: "gray".into(),
        width: 2,
        height: 1,
        xf: Default::default(),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let mut placed_image = Node::new(same, NodeKind::Image(Box::new(im)));
    placed_image.extras_mut().colorize = Some(Box::new(Paint::solid(Color::BLACK)));
    let layer = source.default_layer();
    source.insert(layer, 0, placed_image).unwrap();
    let dir = crate::tests_links::Folder::new("colorize-placed-same-id");
    let path = dir.file("placed.vectorcraft");
    crate::tests_links::write(&path, &vectorcraft_format::save_file(&source));
    let r = s.execute("file.place", &json!({"path": path, "at": [150, 150]})).unwrap();
    assert_eq!(r["linked"], true, "{r}");
    let mut options = crate::cmd::flatten::FlattenOptions::preset("low").unwrap();
    options.no_transparency = Some(Default::default());
    options.clip_complex_regions = true;
    let flat = crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &options).unwrap().unwrap();
    let mut placed = 0;
    flat.walk(|n| placed += usize::from(matches!(n.kind, NodeKind::PlacedDocument(_))));
    assert_eq!(placed, 0, "the placed document is flattened");
    assert!(colorized_images(&flat).contains(&(id, true, true)), "the document's image stays in its ink");
}

/// A PDF/X-1a file writes an overprinting colorized image in its spot ink, overprinting, without a
/// soft mask.
#[test]
fn pdf_x_1a_writes_an_overprinting_colorized_image_in_its_ink() {
    let mut s = session();
    image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    s.execute("object.setOverprint", &json!({"fill": true})).unwrap();
    let out = s.execute("document.exportPdf", &json!({"standard": "pdfX1a"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let text = String::from_utf8_lossy(&bytes);
    assert!(!text.contains("/SMask"), "PDF/X-1a has no soft mask");
    assert!(text.contains("/Separation/Ink"), "the image is in its ink");
    assert!(text.contains("/OP true/op true"), "it overprints");
}

#[test]
fn colorized_images_save_and_open_with_their_color() {
    let mut s = session();
    let id = image(&mut s, "gray", gray(false));
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let back = vectorcraft_format::load(&vectorcraft_format::save(d, false)).unwrap();
    assert_eq!(&back.layers, &d.layers);
    assert!(back.node(id).unwrap().extras().colorize.is_some());
    // Swatch edits reach it as they reach fills.
    s.execute("swatch.edit", &json!({"name": "Ink", "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    let Some(Paint::Solid { color, .. }) = colorize(&s, id) else { panic!() };
    assert_eq!(color, vectorcraft_color::Color::Cmyk { c: 1.0, m: 0.0, y: 0.0, k: 0.0 });
}
