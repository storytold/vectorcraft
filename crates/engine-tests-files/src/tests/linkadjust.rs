//! Color adjustments (Effect > Color Adjustments) on linked images: recolored on the canvas and in
//! exports from the file's pixels, the link and the document's image left as they are.

use serde_json::json;

use super::links::{Folder, centre_colour, image, near, place, png, session, write};
use crate::*;

/// The straight RGBA of the PNG or other image `blob` holds, and its size.
fn pixels(blob: &vectorcraft_doc::ImageBlob) -> image::RgbaImage {
    image::load_from_memory(&blob.bytes).unwrap().to_rgba8()
}

/// A color adjustment recolors a linked image on the canvas and in an export, whose copy links to no
/// file; the document keeps the link and its pixels, and Edit Colors, an edit, leaves them alone.
#[test]
fn a_color_adjustment_recolors_a_linked_image_live_and_for_output() {
    const FILE: [u8; 3] = [30, 60, 220];
    let dir = Folder::new("adjust-linked");
    let pic = dir.file("photo.png");
    write(&pic, &png(600, 300, FILE));
    let mut s = session();
    let id = place(&mut s, &pic);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let before = image(&s, id);
    assert_eq!(s.execute("edit.colors.invert", &json!({})).unwrap()["changed"], json!(0));
    assert_eq!(image(&s, id), before);

    let effect = vectorcraft_doc::Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true };
    let map = vectorcraft_render::effects::color_map(std::slice::from_ref(&effect)).unwrap();
    s.execute("effect.apply", &json!({"effect": effect.id, "params": effect.params})).unwrap();
    assert!(near(centre_colour(&s.doc().unwrap().doc), map.apply_rgb8(FILE)), "recolored on the canvas");
    assert_eq!(image(&s, id), before, "still linked, its pixels its file's");

    let doc = s.doc().unwrap().doc.clone();
    let baked = vectorcraft_render::effects::bake_document(&doc).unwrap();
    let NodeKind::Image(im) = &baked.node(id).unwrap().kind else { panic!("not an image") };
    assert!(im.key != before.key && im.link.is_none(), "an embedded copy: {:?}", im.link);
    let px = pixels(&baked.images[&im.key]);
    assert_eq!(px.dimensions(), (600, 300), "at the file's size");
    let [r, g, b, _] = px.get_pixel(300, 150).0;
    assert!(near([r, g, b], map.apply_rgb8(FILE)));
    let NodeKind::Image(kept) = &doc.node(id).unwrap().kind else { panic!("not an image") };
    assert_eq!(**kept, before);

    // Expand Appearance makes it permanent: an embedded, recolored image.
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let mut found = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| found.push(im.clone()));
    assert!(matches!(&found[..], [im] if im.key != before.key && im.link.is_none()));
}

/// Two copies of a linked image in an adjusted group share one recolored copy, and both lose the link.
#[test]
fn linked_images_of_an_adjusted_group_share_the_recolored_copy() {
    let dir = Folder::new("adjust-group");
    let pic = dir.file("photo.png");
    write(&pic, &png(60, 30, [30, 60, 220]));
    let mut s = session();
    let (a, b) = (place(&mut s, &pic), place(&mut s, &pic));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let baked = vectorcraft_render::effects::bake_document(doc).unwrap();
    let mut shown = vec![];
    baked.visit_images(|_, im| shown.push((im.key.clone(), im.link.is_none())));
    assert!(matches!(&shown[..], [(k, true), (l, true)] if k == l), "{shown:?}");
}

/// The straight RGBA `d` draws at document point `at`, on nothing.
fn drawn_at(d: &vectorcraft_doc::Document, at: (f64, f64)) -> [u8; 4] {
    let r = vectorcraft_render::Renderer::new().render_region(d, craft_geom::Rect::new(at.0 - 0.5, at.1 - 0.5, at.0 + 0.5, at.1 + 0.5), 1.0, false);
    let px = r.to_straight();
    [px[0], px[1], px[2], px[3]]
}

/// A file of `size` pixels in `rgb`, placed linked at `scale` (%), the document saved and opened
/// again from its bytes with the file gone (as the web opens one) → the session and the image.
fn opened_without_its_file(name: &str, size: (u32, u32), rgb: [u8; 3], scale: f64) -> (Session, NodeId) {
    let dir = Folder::new(name);
    let pic = dir.file(&format!("{name}.png"));
    write(&pic, &png(size.0, size.1, rgb));
    let mut s = session();
    let id = place(&mut s, &pic);
    if scale != 100.0 {
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.scale", &json!({"sx": scale, "sy": scale})).unwrap();
    }
    reopen_without(&mut s, name, &pic);
    (s, id)
}

/// Save the document, delete the file `pic` and open the document again from its bytes, as the web opens one.
fn reopen_without(s: &mut Session, name: &str, pic: &str) {
    let saved = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    std::fs::remove_file(pic).unwrap();
    s.execute("document.open", &json!({"name": format!("{name}.vectorcraft"), "dataBase64": vectorcraft_format::base64_encode(&saved)})).unwrap();
}

/// A color adjustment on a linked image with a color mask keeps what the mask hides hidden, on
/// the canvas and in output, where the masked pixels it shows link to no file.
#[test]
fn a_color_adjustment_keeps_a_linked_images_color_mask() {
    let dir = Folder::new("adjust-masked");
    let pic = dir.file("masked.png");
    // 12 × 10: white, a red block in the middle.
    let mut bytes = vec![];
    image::RgbaImage::from_fn(12, 10, |x, y| {
        image::Rgba(if (3..9).contains(&x) && (3..7).contains(&y) { [220, 30, 30, 255] } else { [255, 255, 255, 255] })
    })
    .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
    .unwrap();
    write(&pic, &bytes);
    let mut s = session();
    let id = place(&mut s, &pic);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("addon.image.colorMask", &json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0}))
        .unwrap();
    let corner = image(&s, id).xf * craft_geom::Point::new(0.5, 0.5);
    assert_eq!(drawn_at(&s.doc().unwrap().doc, (corner.x, corner.y))[3], 0, "white is hidden");
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    assert_eq!(drawn_at(&s.doc().unwrap().doc, (corner.x, corner.y))[3], 0, "still hidden once recolored");
    let st = s.doc().unwrap();
    let node = st.doc.node(id).unwrap().clone();
    let mut out = (*st.doc).clone();
    let NodeKind::Image(baked) = vectorcraft_render::effects::adjust_in_document(&mut out, &node, None).unwrap().kind else { panic!("an image") };
    assert!(baked.link.is_none(), "the masked pixels link to no file");
}

#[test]
fn a_mask_that_hides_nothing_keeps_the_link_when_expansion_changes_no_pixels() {
    let dir = Folder::new("adjust-clear-mask");
    let pic = dir.file("gray.png");
    write(&pic, &png(600, 300, [80; 3]));
    let mut s = session();
    let id = place(&mut s, &pic);
    let before = image(&s, id);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let mask = s.execute("addon.image.colorMask", &json!({"background":"colors", "colors":"white"})).unwrap();
    assert_eq!(mask["hidden"], 0);
    s.execute("effect.apply", &json!({"effect":"adjust.hueSaturation", "params":{"hue":120}})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let mut images = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| images.push(im.clone()));
    assert_eq!(images, [before]);
}

/// A session with a linked image whose file was never read, showing `placeholder` at (100, 100), under a hue
/// adjustment → it and the image.
fn adjusted_placeholder(placeholder: Vec<u8>) -> (Session, NodeId) {
    let mut s = session();
    let id = s
        .edit("t", |d, _| {
            let bytes = std::sync::Arc::new(placeholder);
            d.images.insert(
                "missing-art".into(),
                vectorcraft_doc::ImageBlob { mime: "image/png".into(), bytes: bytes.clone(), proxy: Some(bytes), file_font: Default::default() },
            );
            let im = vectorcraft_doc::ImageObject {
                key: "missing-art".into(),
                width: 64,
                height: 64,
                xf: craft_geom::Affine::translate((100.0, 100.0)),
                link: Some(vectorcraft_doc::LinkInfo::new("/nowhere/art.png")),
                placement: Default::default(),
                pixels: None,
            };
            let n = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)));
            let id = n.id;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, n)?;
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    (s, id)
}

/// A linked image showing a missing-file placeholder keeps it unrecolored, the one with a tile and the
/// see-through one: a broken link looks broken under a color adjustment too, and under two of them.
#[test]
fn a_missing_files_placeholder_is_not_recolored() {
    use vectorcraft_doc::links::{missing_placeholder, see_through_placeholder};
    for placeholder in [missing_placeholder(), see_through_placeholder()] {
        let (mut s, _) = adjusted_placeholder(placeholder.unwrap());
        for adjusted in ["once", "twice"] {
            let [r, g, b, _] = drawn_at(&s.doc().unwrap().doc, (100.5, 100.5));
            assert!(near([r, g, b], [200, 60, 60]), "the placeholder's red edge, adjusted {adjusted}: {:?}", [r, g, b]);
            s.execute("object.group", &json!({})).unwrap();
            s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 60}})).unwrap();
        }
    }
}

/// The file of an image that was drawn as a placeholder loads under the same key: the same renderer then
/// draws it recolored, though the image object is the one it drew before.
#[test]
fn a_file_that_loads_after_its_placeholder_was_drawn_is_recolored() {
    let (mut s, id) = adjusted_placeholder(vectorcraft_doc::links::missing_placeholder().unwrap());
    let mut renderer = vectorcraft_render::Renderer::new();
    let mut center = |s: &Session| {
        let px = renderer.render_region(&s.doc().unwrap().doc, craft_geom::Rect::new(109.5, 119.5, 110.5, 120.5), 1.0, false).to_straight();
        [px[0], px[1], px[2]]
    };
    assert!(near(center(&s), [236, 236, 236]), "the placeholder's tile: {:?}", center(&s));
    let before = s.doc().unwrap().doc.node_arc(id).cloned().unwrap();
    s.edit("t", |d, _| {
        d.images.insert("missing-art".into(), vectorcraft_doc::ImageBlob::new("image/png", png(64, 64, [255, 0, 0])));
        Ok(())
    })
    .unwrap();
    assert!(std::sync::Arc::ptr_eq(&before, s.doc().unwrap().doc.node_arc(id).unwrap()));
    assert!(near(center(&s), [0, 255, 0]), "red turned by 120 degrees: {:?}", center(&s));
}

/// Expand Appearance of a color adjustment on a linked image whose file's pixels aren't loaded
/// (only its preview shows) is refused: expanded, the adjustment would be dropped.
#[test]
fn expanding_an_adjusted_unloaded_link_is_refused() {
    let (mut s, id) = opened_without_its_file("adjust-unloaded", (640, 320), [28, 39, 50], 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let revision = s.doc().unwrap().revision;
    let e = s.execute("effect.expandAppearance", &json!({}));
    assert!(e.as_ref().is_err_and(|e| e.to_string().contains("aren't loaded")), "{e:?}");
    assert_eq!(s.doc().unwrap().revision, revision, "nothing expanded");
}

/// Only what recolors the unloaded image's pixels refuses Expand Appearance: an adjustment on a fill row of the
/// group around it, or one around a colorized image (its paint takes it), does not.
#[test]
fn an_adjustment_that_leaves_an_unloaded_links_pixels_alone_expands() {
    use vectorcraft_doc::Effect;
    let hue = || Effect { id: "adjust.hueSaturation".into(), params: json!({"hue": 120}), visible: true };
    let grouped = |name: &str| {
        let (mut s, id) = opened_without_its_file(name, (640, 320), [28, 39, 51], 100.0);
        let g = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
        s.execute("select.set", &json!({"ids": [g.0]})).unwrap();
        (s, id, g)
    };
    let expand = |s: &mut Session| {
        let result = s.execute("effect.expandAppearance", &json!({})).unwrap();
        assert!(!result["ids"].as_array().unwrap().is_empty(), "{result}");
        let mut links = vec![];
        s.doc().unwrap().doc.visit_images(|_, im| {
            if let Some(link) = &im.link {
                links.push(link.path.clone());
            }
        });
        assert_eq!(links.len(), 1, "the unloaded link stays in the expanded art");
    };
    let (mut s, _, g) = grouped("adjust-row");
    s.edit("t", |d, _| {
        let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
        let n = d.node_mut(g).unwrap();
        n.appearance = vectorcraft_doc::Appearance::basic(red, vectorcraft_color::Paint::None, 0.0).into();
        n.appearance.items[0].effects_mut().push(hue());
        Ok(())
    })
    .unwrap();
    expand(&mut s);

    let (mut s, id, g) = grouped("adjust-colorized");
    s.edit("t", |d, _| {
        let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
        d.node_mut(id).unwrap().extras_mut().colorize = Some(Box::new(blue));
        d.node_mut(g).unwrap().appearance.effects.push(hue());
        Ok(())
    })
    .unwrap();
    expand(&mut s);
}

#[test]
fn expanding_a_group_only_unlinks_the_images_that_changed() {
    let dir = Folder::new("adjust-same-result");
    let (red, green) = (dir.file("red.png"), dir.file("green.png"));
    let bytes = png(60, 30, [255, 0, 0]);
    write(&red, &bytes);
    let result = vectorcraft_doc::ImageBlob::png(bytes).map_rgb(|_| [0, 255, 0]).unwrap();
    write(&green, &result.bytes);
    let mut s = session();
    let a = place(&mut s, &red);
    let b = place(&mut s, &green);
    let before = image(&s, b);
    assert_eq!(before.key, result.content_key());
    s.execute("object.group", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.shiftToColor", "params": {"color": "#00ff00", "amount": 100, "preserveLightness": false}}))
        .unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let mut links = vec![];
    s.doc().unwrap().doc.visit_images(|_, im| {
        assert_eq!(im.key, before.key);
        links.extend(im.link.clone());
    });
    assert_eq!(links, [before.link.unwrap()]);
}

#[test]
fn a_group_adjustment_preserves_different_adjustments_on_copies_of_one_link() {
    let dir = Folder::new("nested-adjust");
    let pic = dir.file("photo.png");
    write(&pic, &png(60, 30, [30, 60, 220]));
    let mut s = session();
    let (a, b) = (place(&mut s, &pic), place(&mut s, &pic));
    s.execute("select.set", &json!({"ids": [a.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect":"adjust.hueSaturation", "params":{"hue":120}})).unwrap();
    s.execute("object.move", &json!({"dx":100,"dy":0})).unwrap();
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect":"adjust.hueSaturation", "params":{"hue":-60}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let baked = vectorcraft_render::effects::bake_document(doc).unwrap();
    let colors = |d: &Document| {
        [a, b].map(|id| {
            let p = doc.node(id).unwrap().geometric_bounds().unwrap().center();
            drawn_at(d, (p.x, p.y))
        })
    };
    let expected = colors(&baked);
    assert_ne!(expected[0], expected[1]);
    assert_eq!(colors(doc), expected);
}

/// A symbol instance that Expand Appearance leaves as it is keeps the adjusted unloaded image in its symbol, so
/// other objects expand beside it. An instance that expands is still refused.
#[test]
fn an_instance_that_stays_doesnt_stop_others_from_expanding() {
    let (mut s, id) = opened_without_its_file("adjust-symbol", (640, 320), [28, 39, 52], 100.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let instance = s.execute("symbol.new", &json!({"ids": [id.0], "name": "Photo"})).unwrap()["id"].clone();
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    let shadow = json!({"effect": "stylize.dropShadow", "params": {}});
    s.execute("select.set", &json!({"ids": [path]})).unwrap();
    s.execute("effect.apply", &shadow).unwrap();
    let node = |s: &Session| s.doc().unwrap().doc.node(NodeId(instance.as_u64().unwrap())).cloned();
    let before = node(&s);
    s.execute("effect.expandAppearance", &json!({"ids": [path, instance]})).unwrap();
    assert_eq!(node(&s), before, "the instance stays");
    s.execute("select.set", &json!({"ids": [instance]})).unwrap();
    s.execute("effect.apply", &shadow).unwrap();
    let e = s.execute("effect.expandAppearance", &json!({"ids": [instance]}));
    assert!(e.as_ref().is_err_and(|e| e.to_string().contains("aren't loaded")), "{e:?}");
}

/// A linked image whose file isn't loaded, with a color mask whose pixels are in the document, is drawn from those
/// pixels: Expand Appearance recolors them instead of waiting for the file.
#[test]
fn expand_recolors_the_masked_pixels_of_a_link_that_is_not_loaded() {
    let dir = Folder::new("adjust-masked-unloaded");
    let pic = dir.file("photo.png");
    // White, with a red half on the right.
    let mut bytes = vec![];
    image::RgbaImage::from_fn(640, 320, |x, _| image::Rgba(if x < 320 { [255; 4] } else { [255, 0, 0, 255] }))
        .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
        .unwrap();
    write(&pic, &bytes);
    let mut s = session();
    let id = place(&mut s, &pic);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("addon.image.colorMask", &json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0}))
        .unwrap();
    reopen_without(&mut s, "masked", &pic);
    let im = image(&s, id);
    assert!(s.doc().unwrap().doc.images[&im.key].is_proxy(), "only the preview of the file is loaded");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut images = vec![];
    doc.visit_images(|_, im| images.push(im.clone()));
    let [out] = &images[..] else { panic!("one image: {}", images.len()) };
    assert!(out.link.is_none());
    let [hidden, shown] = [160.5, 480.5].map(|x| im.xf * craft_geom::Point::new(x, 160.5)).map(|p| drawn_at(doc, (p.x, p.y)));
    assert_eq!(hidden[3], 0, "white stays hidden");
    assert!(near([shown[0], shown[1], shown[2]], [0, 255, 0]), "red turned by 120 degrees: {shown:?}");
}

/// The warnings of `r`, one string: the `warning` of an edit or the `warnings` of an export.
fn warning(r: &serde_json::Value) -> String {
    let listed = r["warnings"].as_array().into_iter().flatten();
    listed.chain([&r["warning"]]).filter_map(|w| w.as_str()).collect::<Vec<_>>().join("; ")
}

/// An unloaded linked image under a hue adjustment, and a rectangle with a drop shadow, both selected → the
/// session, the image and the rectangle.
fn unloaded_beside_a_shadow(name: &str) -> (Session, NodeId, NodeId) {
    let (mut s, id) = opened_without_its_file(name, (640, 320), [255, 0, 0], 25.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [path]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": {}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, path]})).unwrap();
    (s, id, NodeId(path))
}

/// Expand and Expand Appearance expand the other objects, leave the one whose adjusted linked image isn't loaded,
/// also inside a group, and name its file.
#[test]
fn expanding_leaves_only_the_object_whose_link_is_not_loaded() {
    for command in ["object.expand", "effect.expandAppearance"] {
        for grouped in [false, true] {
            let (mut s, id, path) = unloaded_beside_a_shadow("adjust-beside");
            if grouped {
                s.execute("object.group", &json!({})).unwrap();
            }
            let node = |s: &Session, id| s.doc().unwrap().doc.node(id).cloned();
            let image = node(&s, id).unwrap();
            let r = s.execute(command, &json!({})).unwrap();
            assert!(warning(&r).contains("adjust-beside.png"), "{command}, grouped {grouped}: {r}");
            assert_eq!(node(&s, id).as_ref(), Some(&image), "{command}, grouped {grouped}: the image stays");
            assert!(node(&s, path).is_none_or(|n| n.appearance.effects.is_empty()), "{command}, grouped {grouped}: the shadow expands");
        }
    }
}

/// Flatten Transparency writes the preview of a linked image that isn't loaded in its own colors, and warns that
/// the adjustment is missing.
#[test]
fn flatten_transparency_warns_of_an_adjustment_left_out() {
    let missing = vectorcraft_render::effects::ADJUSTMENTS_LEFT_OUT;
    for grouped in [false, true] {
        let (mut s, id) = opened_without_its_file("adjust-flatten", (640, 320), [255, 0, 0], 25.0);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
        let r = s.execute("object.flattenTransparency", &json!({})).unwrap();
        assert!(warning(&r).contains(missing), "grouped {grouped}: {r}");
    }
}

/// A PNG shows the recolored preview, as the canvas does. SVG and PDF write the preview in its own colors and warn
/// that the adjustment is missing. With the file loaded, neither warns.
#[test]
fn exports_say_when_a_preview_lacks_its_adjustment() {
    let missing = vectorcraft_render::effects::ADJUSTMENTS_LEFT_OUT;
    let adjust = json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}});
    let (mut s, id) = opened_without_its_file("adjust-formats", (640, 320), [255, 0, 0], 25.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &adjust).unwrap();
    let dir = Folder::new("adjust-formats-out");
    for (format, warns) in [("svg", true), ("pdf", true), ("png", false)] {
        let r = s.execute("document.export", &json!({"path": dir.file(&format!("out.{format}"))})).unwrap();
        assert_eq!(warning(&r).contains(missing), warns, "{format}: {r}");
    }
    let shown = centre_colour(&s.doc().unwrap().doc);
    assert!(near(shown, [0, 255, 0]), "{shown:?}");

    let pic = dir.file("loaded.png");
    write(&pic, &png(640, 320, [255, 0, 0]));
    let mut s = session();
    let id = place(&mut s, &pic);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &adjust).unwrap();
    let r = s.execute("document.export", &json!({"path": dir.file("loaded.svg")})).unwrap();
    assert!(!warning(&r).contains(missing), "{r}");
}

/// A group with more adjusted linked images than the renderer keeps names for between frames draws all of them
/// recolored, in the first frame and in later ones.
#[test]
fn a_group_of_very_many_adjusted_links_draws_them_all() {
    const ACROSS: usize = 40;
    const COUNT: usize = 1_200;
    let mut s = session();
    let group = s
        .edit("t", |d, _| {
            let mut children = vec![];
            for i in 0..COUNT {
                let key = format!("art-{i}");
                d.images.insert(key.clone(), vectorcraft_doc::ImageBlob::new("image/png", png(4, 4, [255, 0, 0])));
                let im = vectorcraft_doc::ImageObject {
                    key,
                    width: 4,
                    height: 4,
                    xf: craft_geom::Affine::translate(((i % ACROSS * 4) as f64, (i / ACROSS * 4) as f64)),
                    link: Some(vectorcraft_doc::LinkInfo::new(format!("/nowhere/{i}.png"))),
                    placement: Default::default(),
                    pixels: None,
                };
                children.push(std::sync::Arc::new(vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Image(Box::new(im)))));
            }
            let n = vectorcraft_doc::Node::new(d.alloc_id(), NodeKind::Group { children, clip: false });
            let id = n.id;
            let layer = d.layers[0].id;
            d.insert(Some(layer), 0, n)?;
            Ok(id)
        })
        .unwrap();
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let (width, height) = (ACROSS * 4, COUNT / ACROSS * 4);
    let mut renderer = vectorcraft_render::Renderer::new();
    for frame in 0..3 {
        let px =
            renderer.render_region(&s.doc().unwrap().doc, craft_geom::Rect::new(0.0, 0.0, width as f64, height as f64), 1.0, false).to_straight();
        let recolored = (0..COUNT)
            .filter(|i| {
                let at = ((i / ACROSS * 4 + 2) * width + i % ACROSS * 4 + 2) * 4;
                near([px[at], px[at + 1], px[at + 2]], [0, 255, 0])
            })
            .count();
        assert_eq!(recolored, COUNT, "frame {frame}");
    }
}

/// An adjustment whose values leave every color as it is doesn't wait for the file: it expands, and the image stays
/// linked as it was.
#[test]
fn a_neutral_adjustment_of_a_link_that_is_not_loaded_expands() {
    for (effect, params) in [
        ("adjust.brightnessContrast", json!({"brightness": 0, "contrast": 0})),
        ("adjust.curves", json!({"points": "0,0 255,255"})),
        ("adjust.levels", json!({"channel": "red"})),
        ("adjust.hueSaturation", json!({"hue": 360})),
        ("adjust.shiftToColor", json!({"amount": 0})),
        ("adjust.temperatureTint", json!({"temperature": 0, "tint": 0})),
    ] {
        let (mut s, id) = opened_without_its_file("adjust-neutral", (640, 320), [255, 0, 0], 25.0);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": effect, "params": params})).unwrap();
        let image = |s: &Session| {
            let mut images = vec![];
            s.doc().unwrap().doc.visit_stored(|n, _| {
                if let NodeKind::Image(im) = &n.kind {
                    images.push((im.key.clone(), im.link.is_some(), n.appearance.effects.len()));
                }
            });
            images
        };
        let [(key, true, 1)] = &image(&s)[..] else { panic!("{effect}: {:?}", image(&s)) };
        let key = key.clone();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        assert_eq!(image(&s), [(key, true, 0)], "{effect}");
    }
}

/// Expand Appearance keeps the key, the link and the color mask of an image that the adjustment doesn't change,
/// also when the mask hides some of the pixels.
#[test]
fn an_image_that_keeps_its_colors_keeps_its_link_and_its_color_mask() {
    for unloaded in [false, true] {
        let dir = Folder::new("adjust-gray-masked");
        let pic = dir.file("gray.png");
        // White, with a gray half on the right.
        let mut bytes = vec![];
        image::RgbaImage::from_fn(640, 320, |x, _| image::Rgba(if x < 320 { [255; 4] } else { [80, 80, 80, 255] }))
            .write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)
            .unwrap();
        write(&pic, &bytes);
        let mut s = session();
        let id = place(&mut s, &pic);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        let mask = json!({"background": "colors", "colors": "#ffffff", "contiguous": false, "tolerance": 0, "softness": 0});
        assert_ne!(s.execute("addon.image.colorMask", &mask).unwrap()["hidden"], 0);
        if unloaded {
            reopen_without(&mut s, "gray-masked", &pic);
            s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        }
        let of = |s: &Session| {
            let mut found = vec![];
            let doc = &s.doc().unwrap().doc;
            doc.layers[0].walk(&mut |n| {
                if let NodeKind::Image(im) = &n.kind {
                    found.push((im.clone(), vectorcraft_doc::Document::color_mask_of(n).cloned()));
                }
            });
            found
        };
        let before = of(&s);
        assert!(before[0].0.link.is_some() && before[0].1.is_some());
        s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        assert!(!s.doc().unwrap().doc.any_node(|n| !n.appearance.effects.is_empty()), "expanded");
        assert_eq!(of(&s), before, "unloaded {unloaded}");
    }
}

/// Expand leaves everything in an object whose adjusted linked image isn't loaded as it is, and gives the missing
/// file as the only reason.
#[test]
fn expand_leaves_all_of_a_group_whose_link_is_not_loaded() {
    let (mut s, id) = opened_without_its_file("adjust-group-stays", (640, 320), [255, 0, 0], 25.0);
    let text = s.execute("text.create", &json!({"x": 20, "y": 40, "text": "Stays type", "size": 24})).unwrap()["id"].clone();
    let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    s.execute("paint.setStroke", &json!({"ids": [path], "color": "#102030"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [path], "weight": 4})).unwrap();
    let mesh = s.execute("shape.rectangle", &json!({"x": 90, "y": 10, "width": 40, "height": 40})).unwrap()["id"].clone();
    s.execute("object.mesh.create", &json!({"ids": [mesh], "rows": 2, "cols": 2})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, text, path, mesh]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let group = s.doc().unwrap().selection.objects.clone();
    // Alone, and beside an object that expands.
    let other = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setStroke", &json!({"ids": [other], "color": "#102030"})).unwrap();
    s.execute("stroke.set", &json!({"ids": [other], "weight": 4})).unwrap();
    let before = s.doc().unwrap().doc.node(group[0]).unwrap().clone();
    s.execute("select.set", &json!({"ids": [group[0].0]})).unwrap();
    let error = s.execute("object.expand", &json!({"object": true, "fill": true, "stroke": true})).unwrap_err().to_string();
    assert!(error.contains("linked files") && error.contains("adjust-group-stays.png"), "{error}");
    assert_eq!(s.doc().unwrap().doc.node(group[0]), Some(&before), "alone");

    s.execute("select.set", &json!({"ids": [group[0].0, other]})).unwrap();
    let r = s.execute("object.expand", &json!({"object": true, "fill": true, "stroke": true})).unwrap();
    assert_eq!(s.doc().unwrap().doc.node(group[0]), Some(&before), "beside another object");
    assert!(s.doc().unwrap().doc.node(NodeId(other)).is_none_or(|n| n.appearance.items.len() < 2), "the other one expands");
    let details = r["warningDetails"].as_array().unwrap();
    assert!(matches!(&details[..], [only] if only.as_str().unwrap().contains("adjust-group-stays.png")), "{r}");
}

/// Printing and a PDF export say that a linked image lacks its adjustment only when it is written: not when the
/// image, or a group that holds it, is hidden, and not when it lies outside the artboards that are written, also in
/// an adjusted group or a clipping group that reaches them.
#[test]
fn only_images_that_are_written_count_as_lacking_their_adjustment() {
    let missing = vectorcraft_render::effects::ADJUSTMENTS_LEFT_OUT;
    // The image alone, or in a group with a rectangle there or on the other artboard, which a clipping path over both
    // artboards can clip. The adjustment is on the image (`own`) or on the group.
    let cases = [(None, false, true), (Some(1100), false, false), (Some(100), false, false), (Some(100), true, false), (Some(100), true, true)];
    for (beside, clipped, own) in cases {
        let hue = json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}});
        let dir = Folder::new("adjust-written");
        let (pic, saved) = (dir.file("photo.png"), dir.file("poster.vectorcraft"));
        write(&pic, &png(640, 320, [255, 0, 0]));
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards[1].rect = craft_geom::Rect::new(1000.0, 0.0, 1300.0, 200.0);
        let mut ids = vec![s.execute("file.place", &json!({"path": pic, "at": [1150, 100]})).unwrap()["ids"][0].as_u64().unwrap()];
        s.execute("object.scale", &json!({"sx": 25, "sy": 25})).unwrap();
        if own {
            s.execute("effect.apply", &hue).unwrap();
        }
        if let Some(x) = beside {
            ids.push(s.execute("shape.rectangle", &json!({"x": x, "y": 50, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap());
            if clipped {
                let over_both = json!({"x": 0, "y": 0, "width": 1300, "height": 200});
                ids.push(s.execute("shape.rectangle", &over_both).unwrap()["id"].as_u64().unwrap());
            }
            s.execute("select.set", &json!({"ids": ids})).unwrap();
            s.execute(if clipped { "object.clippingMask.make" } else { "object.group" }, &json!({})).unwrap();
        }
        if !own {
            s.execute("effect.apply", &hue).unwrap();
        }
        s.execute("document.save", &json!({"path": saved})).unwrap();
        std::fs::remove_file(&pic).unwrap();
        s.execute("document.open", &json!({"path": saved})).unwrap();

        for visible in [true, false] {
            Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(ids[0])).unwrap().visible = visible;
            for board in [2, 1] {
                let settings = json!({"artboards": "range", "range": board.to_string()});
                let pdf = dir.file("out.pdf");
                for (command, params) in [
                    ("file.print", json!({"settings": settings, "format": "pdf"})),
                    ("file.print", json!({"settings": settings, "format": "postscript"})),
                    ("document.export", json!({"path": pdf, "artboards": [board - 1]})),
                ] {
                    let r = s.execute(command, &params).unwrap();
                    let warned = r["warnings"].as_array().is_some_and(|all| all.iter().any(|w| w == missing));
                    let case = format!("{command} {params}, visible {visible}, beside {beside:?}, clipped {clipped}, own {own}");
                    assert_eq!(warned, visible && board == 2, "{case}: {}", r["warnings"]);
                }
            }
        }
    }
}

/// An image that is hidden doesn't count as lacking its adjustment because another one of the same file shows
/// without one.
#[test]
fn a_hidden_image_doesnt_count_for_a_shown_one_of_its_file() {
    let missing = vectorcraft_render::effects::ADJUSTMENTS_LEFT_OUT;
    let (mut s, id) = opened_without_its_file("adjust-twins", (640, 320), [255, 0, 0], 25.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let twin = NodeId(s.execute("edit.duplicate", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    s.execute("effect.apply", &json!({"ids": [twin.0], "effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0, twin.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 0}})).unwrap();
    for visible in [true, false] {
        Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(twin).unwrap().visible = visible;
        let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        assert_eq!(r.to_string().contains(missing), visible, "{}", r["warnings"]);
    }
}

/// A hidden image doesn't count as lacking the adjustment of its group because a colorized image of the same file
/// shows there: that one takes the adjustment in its paint. Without the colorize paint the shown one counts.
#[test]
fn a_hidden_image_doesnt_count_for_a_colorized_one_of_its_file() {
    let missing = vectorcraft_render::effects::ADJUSTMENTS_LEFT_OUT;
    let (mut s, id) = opened_without_its_file("adjust-colorized-twin", (640, 320), [80; 3], 25.0);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    let twin = NodeId(s.execute("edit.duplicate", &json!({})).unwrap()["ids"][0].as_u64().unwrap());
    s.execute("select.set", &json!({"ids": [id.0, twin.0]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.brightnessContrast", "params": {"brightness": 60}})).unwrap();
    let blue = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0));
    for (colorized, warns) in [(true, false), (false, true)] {
        let d = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.node_mut(twin).unwrap().visible = false;
        d.node_mut(id).unwrap().extras_mut().colorize = colorized.then(|| Box::new(blue.clone()));
        let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        assert_eq!(r.to_string().contains(missing), warns, "colorized {colorized}: {}", r["warnings"]);
    }
}

/// The fill of a group expands beside a symbol instance that stays one, whose symbol keeps the adjusted image that
/// isn't loaded. With an effect on the group, which makes other art of the instance, the group waits for the file.
#[test]
fn the_fill_of_a_group_expands_beside_an_instance_that_stays() {
    for (name, effect) in [
        ("adjust-beside-plain", None),
        ("adjust-beside-shadow", Some(json!({"effect": "stylize.dropShadow", "params": {}}))),
        ("adjust-beside-moved", Some(json!({"effect": "distort.transform", "params": {"moveH": 30, "copies": 2}}))),
    ] {
        let (mut s, id) = opened_without_its_file(name, (640, 320), [255, 0, 0], 25.0);
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("effect.apply", &json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
        let instance = s.execute("symbol.new", &json!({"ids": [id.0], "name": "Photo"})).unwrap()["id"].as_u64().unwrap();
        let path = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [instance, path]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let group = s.doc().unwrap().selection.objects[0];
        if let Some(effect) = &effect {
            s.execute("effect.apply", effect).unwrap();
        }
        s.edit("t", |d, _| {
            let red = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0));
            let filled = vectorcraft_doc::Appearance::basic(red, vectorcraft_color::Paint::None, 0.0);
            d.node_mut(group).unwrap().appearance.items.extend(filled.items);
            Ok(())
        })
        .unwrap();
        let before = s.doc().unwrap().doc.clone();
        let r = s.execute("effect.expandAppearance", &json!({"ids": [group.0]}));
        let after = &s.doc().unwrap().doc;
        if effect.is_some() {
            assert!(r.as_ref().is_err_and(|e| e.to_string().contains(&format!("{name}.png"))), "{name}: {r:?}");
            assert_eq!(after.node(group), before.node(group), "{name}");
            continue;
        }
        r.unwrap();
        assert_eq!(after.node(NodeId(instance)), before.node(NodeId(instance)), "the instance stays");
        assert_eq!(after.symbol("Photo").unwrap().art, before.symbol("Photo").unwrap().art);
        assert!(after.node(group).is_none_or(|n| n.appearance.items.is_empty()), "the fill expands");
    }
}

/// Expand Appearance leaves type as it is while an inline graphic of it shows an adjusted linked image that isn't
/// loaded, whether the type, its group or the graphic's symbol has the adjustment, and names the file. Type expands when
/// the image is loaded, when its frame has no room for the graphic, and when it has no graphic.
#[test]
fn expand_leaves_type_whose_inline_graphic_waits_for_its_file() {
    let hue = json!({"effect": "adjust.hueSaturation", "params": {"hue": 120}});
    let shadow = json!({"effect": "stylize.dropShadow", "params": {}});
    let point = json!({"x": 20, "y": 40, "text": "Hi", "size": 24});
    let words = "More words than the frame has room for";
    let area = json!({"x": 20, "y": 40, "text": words, "size": 12, "area": {"width": 60, "height": 20}});
    // The file's name, whether it is loaded, the type, the place of the graphic in it, where the adjustment is, and
    // whether the type expands.
    for (name, loaded, made, graphic, adjusted, expands) in [
        ("adjust-inline-type", false, &point, Some(1), "type", false),
        ("adjust-inline-group", false, &point, Some(1), "group", false),
        ("adjust-inline-symbol", false, &point, Some(1), "symbol", false),
        ("adjust-inline-loaded", true, &point, Some(1), "type", true),
        ("adjust-inline-overset", false, &area, Some(words.len()), "type", true),
        ("adjust-inline-none", false, &point, None, "type", true),
    ] {
        let dir = Folder::new(name);
        let pic = dir.file(&format!("{name}.png"));
        write(&pic, &png(640, 320, [255, 0, 0]));
        let mut s = session();
        let id = place(&mut s, &pic);
        if !loaded {
            reopen_without(&mut s, name, &pic);
        }
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        if adjusted == "symbol" {
            s.execute("effect.apply", &hue).unwrap();
        }
        s.execute("symbol.new", &json!({"ids": [id.0], "name": "Photo"})).unwrap();
        let text = s.execute("text.create", made).unwrap()["id"].as_u64().unwrap();
        if let Some(at) = graphic {
            s.execute("text.insertInline", &json!({"id": text, "at": at, "symbol": "Photo"})).unwrap();
        }
        s.execute("select.set", &json!({"ids": [text]})).unwrap();
        if adjusted == "group" {
            s.execute("object.group", &json!({})).unwrap();
        }
        s.execute("effect.apply", if adjusted == "symbol" { &shadow } else { &hue }).unwrap();
        let root = s.doc().unwrap().selection.objects[0];
        let before = s.doc().unwrap().doc.node(root).unwrap().clone();
        assert_eq!(before.appearance.effects.len(), 1, "{name}");
        let r = s.execute("effect.expandAppearance", &json!({"ids": [root.0]}));
        let after = s.doc().unwrap().doc.node(root);
        if expands {
            r.unwrap();
            assert!(after.is_none_or(|n| n.appearance.effects.is_empty()), "{name}: the type expands");
        } else {
            assert!(r.as_ref().is_err_and(|e| e.to_string().contains(&format!("{name}.png"))), "{name}: {r:?}");
            assert_eq!(after, Some(&before), "{name}: the type stays");
        }
    }
}

/// A file saved while a pattern is edited holds all the pixels of a linked image that only the original tile shows:
/// opening the file reads no links of that tile. Canceling the edit then brings the image back whole.
#[test]
fn an_image_that_only_the_original_of_an_edited_pattern_shows_is_saved_whole() {
    let dir = Folder::new("pattern-original");
    let (pic, saved) = (dir.file("photo.png"), dir.file("tile.vectorcraft"));
    write(&pic, &png(640, 320, [30, 60, 220]));
    let mut s = session();
    let id = place(&mut s, &pic);
    s.execute("object.pattern.make", &json!({"ids": [id.0], "name": "Tile", "edit": false})).unwrap();
    s.execute("object.pattern.edit", &json!({"name": "Tile"})).unwrap();
    s.edit("t", |d, _| {
        let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0));
        let square = vectorcraft_doc::Node::path(d.alloc_id(), square, vectorcraft_doc::Appearance::default_art());
        d.pattern_mut("Tile").unwrap().art = vec![Arc::new(square)];
        for layer in &mut d.layers {
            Arc::make_mut(layer).children_mut().unwrap().clear();
        }
        Ok(())
    })
    .unwrap();
    s.execute("document.save", &json!({"path": saved})).unwrap();
    s.execute("document.open", &json!({"path": saved})).unwrap();
    s.execute("object.pattern.cancel", &json!({})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut shown = vec![];
    d.visit_images(|_, im| shown.push((d.images[&im.key].is_proxy(), pixels(&d.images[&im.key]).dimensions())));
    assert_eq!(shown, [(false, (640, 320))]);
}

/// Expand Appearance also leaves a group that a raster effect would draw with the opacity mask of a member, when an
/// image in that mask waits for its file.
#[test]
fn expand_leaves_a_group_drawn_with_a_mask_whose_link_is_not_loaded() {
    let (mut s, id) = opened_without_its_file("adjust-in-mask", (640, 320), [255, 0, 0], 25.0);
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "adjust.hueSaturation", "params": {"hue": 120}})).unwrap();
    let art = s.doc().unwrap().doc.node(id).unwrap().clone();
    let at = art.geometric_bounds().unwrap();
    let rect = json!({"x": at.x0, "y": at.y0, "width": at.width(), "height": at.height()});
    let ids = [0, 1].map(|_| s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap());
    s.edit("t", |d, _| {
        d.node_mut(NodeId(ids[0])).unwrap().extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(art, true)));
        d.remove(id)?;
        Ok(())
    })
    .unwrap();
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    let before = s.doc().unwrap().doc.node(group).unwrap().clone();
    let error = s.execute("effect.expandAppearance", &json!({})).unwrap_err().to_string();
    assert!(error.contains("adjust-in-mask.png"), "{error}");
    assert_eq!(*s.doc().unwrap().doc.node(group).unwrap(), before);
    // Without the mask in use nothing waits.
    s.edit("t", |d, _| {
        d.node_mut(NodeId(ids[0])).unwrap().extras_mut().mask.as_mut().unwrap().disabled = true;
        Ok(())
    })
    .unwrap();
    s.execute("effect.expandAppearance", &json!({})).unwrap();
}
