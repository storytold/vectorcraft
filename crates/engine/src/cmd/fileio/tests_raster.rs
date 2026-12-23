//! Raster export options: resolution (stored in the file), background, anti-aliasing and
//! interlacing, also on Export for Screens and Rasterize.

use serde_json::{Value, json};

use super::*;

fn session(width: f64, height: f64, artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height, "artboards": artboards})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

fn rgba(bytes: &[u8]) -> image::RgbaImage {
    craft_image_codecs::decode(bytes)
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
        .to_rgba8()
}

/// A chunk's data by type (first match) in a PNG file.
fn png_chunk<'a>(file: &'a [u8], ty: &[u8; 4]) -> Option<&'a [u8]> {
    let mut i = 8;
    while i + 8 <= file.len() {
        let len = u32::from_be_bytes(file[i..i + 4].try_into().unwrap()) as usize;
        if &file[i + 4..i + 8] == ty {
            return Some(&file[i + 8..i + 8 + len]);
        }
        i += 12 + len;
    }
    None
}

#[test]
fn raster_export_defaults_to_document_resolution() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 72, "height": 36, "rasterEffectsPpi": 300})).unwrap();
    assert_eq!(s.doc().unwrap().doc.raster_effects_ppi, 300.0);
    for format in ["png", "psd"] {
        for (options, size, ppi) in [
            (json!({}), (300, 150), 300.0),
            (json!({"scale": 1}), (72, 36), 72.0),
            (json!({"scale": 2}), (144, 72), 144.0),
            (json!({"ppi": 150, "scale": 2}), (150, 75), 150.0),
        ] {
            let mut params = options;
            params["format"] = json!(format);
            let bytes = b64(&s.execute("document.export", &params).unwrap());
            assert_eq!(super::ppi::resolution(&bytes), Some((ppi, ppi)), "{params}");
            let image = super::load::raster_image(&bytes).unwrap();
            assert_eq!((image.width, image.height), size, "{params}");
        }
    }
}

#[test]
fn raster_export_default_uses_the_sanitised_document_resolution() {
    // A stored resolution that isn't finite or is outside 1–2400 ppi exports at the resolution the
    // document reports (72 when not finite, else clamped), not at a zero, huge or failed size.
    for (stored, (width, height), size) in [(f64::NAN, (72, 36), (72, 36)), (0.0, (144, 72), (2, 1)), (1e9, (36, 18), (1200, 600))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": width, "height": height})).unwrap();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).raster_effects_ppi = stored;
        for format in ["png", "psd"] {
            let bytes = b64(&s.execute("document.export", &json!({"format": format})).unwrap());
            let image = super::load::raster_image(&bytes).unwrap();
            assert_eq!((image.width, image.height), size, "{format} with a stored {stored} ppi");
        }
    }
}

#[test]
fn png_options_resolution_background_interlace_and_anti_aliasing() {
    let mut s = session(40.0, 30.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 5.3, "y": 4.7, "width": 25.8, "height": 21.5})).unwrap();
    let png = |s: &mut Session, p: Value| b64(&s.execute("document.export", &p).unwrap());

    let hi = png(&mut s, json!({"format": "png", "ppi": 300}));
    let ppm = (300.0f64 / 0.0254).round() as u32;
    assert_eq!(&png_chunk(&hi, b"pHYs").unwrap()[..4], ppm.to_be_bytes(), "pHYs = ppi / 0.0254");
    assert_eq!(rgba(&png(&mut s, json!({"format": "png", "ppi": 144}))).dimensions(), (80, 60), "144 ppi doubles the size");
    // scale alone stores 72 × scale.
    let scaled = png(&mut s, json!({"format": "png", "scale": 2}));
    assert_eq!(&png_chunk(&scaled, b"pHYs").unwrap()[..4], ((144.0f64 / 0.0254).round() as u32).to_be_bytes());

    let white = rgba(&png(&mut s, json!({"format": "png", "background": "white"})));
    assert!(white.pixels().all(|p| p[3] == 255), "a white background has no alpha below 255");
    assert_eq!(white.get_pixel(0, 0).0, [255, 255, 255, 255]);
    assert_eq!(rgba(&png(&mut s, json!({"format": "png", "background": "black"}))).get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert_eq!(rgba(&png(&mut s, json!({"format": "png", "background": "#3366cc"}))).get_pixel(0, 0).0, [0x33, 0x66, 0xcc, 255]);
    assert_eq!(rgba(&png(&mut s, json!({"format": "png"}))).get_pixel(0, 0)[3], 0, "transparent by default");
    assert_eq!(rgba(&png(&mut s, json!({"format": "jpg", "background": "black"}))).get_pixel(0, 0)[0], 0);

    let laced = png(&mut s, json!({"format": "png", "interlaced": true}));
    assert_eq!(laced[28], 1, "IHDR interlace method: Adam7");
    assert_eq!(rgba(&laced), rgba(&png(&mut s, json!({"format": "png"}))), "the interlaced file decodes to the same image");

    let hard = rgba(&png(&mut s, json!({"format": "png", "antiAlias": "none"})));
    assert!(hard.pixels().all(|p| p[3] == 0 || p[3] == 255), "no anti-aliasing: alpha is 0 or 255");
    let soft = rgba(&png(&mut s, json!({"format": "png", "antiAlias": "art"})));
    assert!(soft.pixels().any(|p| p[3] != 0 && p[3] != 255));
    for bad in [
        json!({"antiAlias": "smooth"}),
        json!({"background": "plaid"}),
        json!({"interlaced": "yes"}),
        json!({"ppi": "high"}),
        json!({"ppi": 0}),
        json!({"ppi": -72}),
        json!({"scale": 0}),
        json!({"scale": -2}),
    ] {
        let mut p = bad.clone();
        p["format"] = json!("png");
        assert!(s.execute("document.export", &p).is_err(), "{bad}");
        assert!(s.execute("document.serialize", &p).is_err(), "serialize {bad}");
    }
}

#[test]
fn screens_and_rasterize_take_anti_aliasing() {
    let mut s = session(40.0, 30.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let id = s.execute("shape.ellipse", &json!({"x": 5.3, "y": 4.7, "width": 25.8, "height": 21.5})).unwrap()["id"].as_u64().unwrap();
    let hard = |img: &image::RgbaImage| img.pixels().all(|p| p[3] == 0 || p[3] == 255);
    let r = s
        .execute(
            "document.exportForScreens",
            &json!({"antiAlias": "none", "formats": [{"format": "png"}, {"format": "png", "scale": 2, "antiAlias": "art"}]}),
        )
        .unwrap();
    assert!(hard(&rgba(&b64(&r["files"][0]))), "the top-level mode applies to rows without their own");
    assert!(!hard(&rgba(&b64(&r["files"][1]))), "a row's own mode wins");

    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72, "antiAlias": "none", "background": "transparent"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let vectorcraft_doc::NodeKind::Image(im) = &doc.layers[0].children().unwrap()[0].kind else { panic!("rasterized to an image") };
    assert!(hard(&rgba(&doc.images[&im.key].bytes)));
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.rasterize", &json!({"ppi": 72, "background": "black"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let vectorcraft_doc::NodeKind::Image(im) = &doc.layers[0].children().unwrap()[0].kind else { panic!("rasterized to an image") };
    assert_eq!(rgba(&doc.images[&im.key].bytes).get_pixel(0, 0).0, [0, 0, 0, 255]);
    assert!(s.execute("object.rasterize", &json!({"antiAlias": "fuzzy"})).is_err());
}

/// Bitmap on a transparent background makes white art clear and dark art black, from Object ›
/// Rasterize and from a live Rasterize effect's Expand Appearance, and the image stays so in a
/// saved document, a PDF and an SVG. On an opaque background every pixel is black or white.
#[test]
fn rasterize_bitmap_is_black_and_clear_on_a_transparent_background() {
    for command in ["object.rasterize", "effect.apply"] {
        let mut s = session(40.0, 20.0, 1);
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        let mut ids = Vec::new();
        for (x, color) in [(0, "#ffffff"), (20, "#000000")] {
            s.execute("select.none", &json!({})).unwrap();
            s.execute("paint.setFill", &json!({"color": color})).unwrap();
            let result = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 20, "height": 20})).unwrap();
            ids.push(result["id"].as_u64().unwrap());
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let options = json!({"colorModel": "bitmap", "background": "transparent"});
        if command == "effect.apply" {
            s.execute(command, &json!({"effect": "rasterize", "params": options})).unwrap();
            s.execute("effect.expandAppearance", &json!({})).unwrap();
        } else {
            s.execute(command, &options).unwrap();
        }
        let doc = s.doc().unwrap().doc.clone();
        let mut images = vec![];
        doc.walk(|n| {
            if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
                images.push(rgba(&doc.images[&im.key].bytes));
            }
        });
        let [bitmap] = images.as_slice() else { panic!("{command}: {} images", images.len()) };
        let want = |x: u32| if x < 20 { 0 } else { 255 };
        assert!(bitmap.enumerate_pixels().all(|(x, _, p)| p[3] == want(x) && (x < 20 || p.0 == [0, 0, 0, 255])), "{command}");
        let files = [
            ("a.vectorcraft", vectorcraft_format::save_file(&doc)),
            ("a.pdf", b64(&s.execute("document.export", &json!({"format": "pdf"})).unwrap())),
            ("a.svg", b64(&s.execute("document.export", &json!({"format": "svg"})).unwrap())),
        ];
        for (name, bytes) in files {
            s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(&bytes)})).unwrap();
            let shown = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72})).unwrap()));
            assert_eq!((shown.get_pixel(10, 10)[3], shown.get_pixel(30, 10).0), (0, [0, 0, 0, 255]), "{command}, {name}");
        }
    }
    // A dark circle, whose edge covers part of some pixels.
    let mut s = session(40.0, 30.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#400000"})).unwrap();
    let id = s.execute("shape.ellipse", &json!({"x": 5.3, "y": 4.7, "width": 25.8, "height": 21.5})).unwrap()["id"].as_u64().unwrap();
    for (background, corner) in [("white", 255), ("#ffff00", 255), ("black", 0), ("#ff0000", 0)] {
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("object.rasterize", &json!({"ppi": 72, "colorModel": "bitmap", "background": background})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let vectorcraft_doc::NodeKind::Image(im) = &doc.layers[0].children().unwrap()[0].kind else { panic!("rasterized to an image") };
        let bitmap = rgba(&doc.images[&im.key].bytes);
        assert!(bitmap.pixels().all(|p| p.0 == [0, 0, 0, 255] || p.0 == [255; 4]), "{background}");
        assert_eq!((bitmap.get_pixel(0, 0)[0], bitmap.get_pixel(13, 11)[0]), (corner, 0), "{background}");
        s.execute("edit.undo", &json!({})).unwrap();
    }
}

fn transparent_bitmap(s: &mut Session, expand: bool) -> (image::RgbaImage, f32) {
    if expand {
        let params = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 72});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
    } else {
        s.execute("object.rasterize", &json!({"colorModel": "bitmap", "background": "transparent", "ppi": 72})).unwrap();
    }
    let doc = &s.doc().unwrap().doc;
    let node = &doc.layers[0].children().unwrap()[0];
    let vectorcraft_doc::NodeKind::Image(im) = &node.kind else { panic!("rasterized to an image (expand: {expand})") };
    (rgba(&doc.images[&im.key].bytes), node.opacity)
}

#[test]
fn rasterize_transparent_bitmap_tests_alpha_on_fully_covered_pixels() {
    for expand in [false, true] {
        let mut s = session(20.0, 10.0, 1);
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        let mut ids = Vec::new();
        for (x, opacity) in [(0, 40), (10, 60)] {
            let shape = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap();
            let id = shape["id"].as_u64().unwrap();
            s.execute("transparency.set", &json!({"ids": [id], "opacity": opacity})).unwrap();
            ids.push(id);
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("object.group", &json!({})).unwrap();

        let (bitmap, _) = transparent_bitmap(&mut s, expand);
        assert_eq!(bitmap.get_pixel(5, 5)[3], 0, "40% child opacity clears a fully covered pixel (expand: {expand})");
        assert_eq!(bitmap.get_pixel(15, 5).0, [0, 0, 0, 255], "60% child opacity yields opaque black (expand: {expand})");
    }
}

#[test]
fn rasterize_after_a_copying_transform_uses_its_own_bitmap_options() {
    for (copies, move_h) in [(0, 0), (1, 44)] {
        let mut s = session(90.0, 20.0, 1);
        s.execute("document.rasterEffectsSettings", &json!({"background": "white"})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        let mut ids = Vec::new();
        for (x, opacity) in [(0, 40), (10, 60)] {
            let shape = s.execute("shape.rectangle", &json!({"x": x, "y": 0, "width": 10, "height": 10})).unwrap();
            let id = shape["id"].as_u64().unwrap();
            s.execute("transparency.set", &json!({"ids": [id], "opacity": opacity})).unwrap();
            ids.push(id);
        }
        s.execute("select.set", &json!({"ids": ids})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let shadow_offset = 22.0;
        let shadow = json!({"x": shadow_offset, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#000000"});
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": shadow})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": move_h, "copies": copies}})).unwrap();

        let (bitmap, _) = transparent_bitmap(&mut s, true);
        let doc = &s.doc().unwrap().doc;
        let node = &doc.layers[0].children().unwrap()[0];
        let vectorcraft_doc::NodeKind::Image(im) = &node.kind else { panic!("expanded to an image") };
        // The shadow can extend the image beyond the original artwork.
        let world_to_pixel = im.xf.inverse();
        let at = |x| {
            let p = world_to_pixel * craft_geom::Point::new(x, 5.0);
            assert!(p.x >= 0.0 && p.y >= 0.0, "the image covers the sampled artwork");
            bitmap.get_pixel(p.x.floor() as u32, p.y.floor() as u32).0
        };
        if copies == 0 {
            assert_eq!(at(5.0)[3], 255, "the combined stack uses the document's white background");
        } else {
            for x in [5.0, 49.0] {
                let source_x = x + 10.0;
                assert_eq!(at(x)[3], 0, "Rasterize clears the 40%-opaque art at x={x}");
                assert_eq!(at(source_x), [0, 0, 0, 255], "Rasterize makes the 60%-opaque art black at x={source_x}");
                assert_eq!(at(source_x + shadow_offset), [0, 0, 0, 255], "Rasterize keeps the shadow cast by the 60%-opaque art at x={source_x}");
            }
        }
    }
}

#[test]
fn copying_path_export_uses_rasterize_background_when_the_shadow_moves() {
    for fill_geometry in [false, true] {
        let mut s = session(90.0, 20.0, 1);
        s.execute("document.rasterEffectsSettings", &json!({"background": "white"})).unwrap();
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        if fill_geometry {
            // A fill geometry effect keeps the object-level shadow on the parent during baking.
            s.execute("effect.apply", &json!({"effect": "path.offsetPath", "item": 0, "params": {"offset": 1}})).unwrap();
        }
        let shadow = json!({"x": 22, "y": 0, "blur": 0, "opacity": 100, "mode": "normal", "color": "#000000"});
        s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "params": shadow})).unwrap();
        s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 44, "copies": 1}})).unwrap();
        let bitmap = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 72});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": bitmap})).unwrap();

        let files = ["pdf", "svg"].map(|format| {
            let exported = s.execute("document.export", &json!({"format": format, "preserveEditing": false})).unwrap();
            (format, b64(&exported))
        });
        let render =
            |s: &mut Session| rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap()));
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        assert_eq!(render(&mut s).get_pixel(16, 5).0, [255; 4], "Expand Appearance uses the document background in the gap");

        for (format, bytes) in files {
            let data = vectorcraft_format::base64_encode(&bytes);
            s.execute("document.open", &json!({"name": format!("copies.{format}"), "dataBase64": data})).unwrap();
            let shown = render(&mut s);
            for x in [5, 27, 49, 71] {
                assert_eq!(shown.get_pixel(x, 5).0, [0, 0, 0, 255], "{format} preserves art and shadows at x={x}");
            }
            let gap = shown.get_pixel(16, 5).0;
            if fill_geometry {
                assert_eq!(gap, [255; 4], "{format} uses the document background when the shadow stays on the parent");
            } else {
                assert_eq!(gap[3], 0, "{format} uses the Rasterize effect's transparent background when the shadow moves");
            }
        }
    }
}

#[test]
fn rasterize_transparent_bitmap_distinguishes_target_opacity_from_pixel_alpha() {
    for expand in [false, true] {
        let mut s = session(10.0, 10.0, 1);
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 40})).unwrap();

        let (bitmap, opacity) = transparent_bitmap(&mut s, expand);
        let center = bitmap.get_pixel(5, 5);
        if expand {
            assert_eq!(center.0, [0, 0, 0, 255], "Expand Appearance stores opaque black");
            assert_eq!(opacity, 0.4, "Expand Appearance keeps the target's opacity on the image");
        } else {
            assert_eq!(center[3], 0, "Object Rasterize clears the pixel at 40% rendered alpha");
            assert_eq!(opacity, 1.0, "Object Rasterize applies the source opacity to the pixels");
        }
    }
}

/// A live transparent Bitmap Rasterize whose image holds more than 8.4 million pixels (100 pt at
/// 2400 ppi) is cut off on the image's own pixels in exports, as Object › Rasterize cuts it off: 40%
/// black art is clear in a PNG, white in a JPEG, and clear in Expand Appearance and a PDF when a
/// Gaussian Blur follows the Rasterize.
#[test]
fn a_large_transparent_bitmap_effect_is_cut_off_on_its_own_pixels_in_exports() {
    for blur in [false, true] {
        let mut s = large_transparent_bitmap(blur);
        let out = s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap();
        assert_eq!(out["warnings"], json!([]), "a completed banded draw has no warning");
        let png = rgba(&b64(&out));
        assert_eq!(png.get_pixel(50, 50).0, [0; 4], "PNG (blur: {blur})");
        let jpeg = rgba(&b64(&s.execute("document.export", &json!({"format": "jpg", "ppi": 72})).unwrap()));
        let white = jpeg.get_pixel(50, 50).0;
        for c in white {
            assert!(c >= 250, "JPEG (blur: {blur}): {white:?}");
        }
        if !blur {
            continue;
        }
        let pdf = b64(&s.execute("document.export", &json!({"format": "pdf", "preserveEditing": false})).unwrap());
        s.execute("select.all", &json!({})).unwrap();
        s.execute("effect.expandAppearance", &json!({})).unwrap();
        let expanded = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap()));
        assert_eq!(expanded.get_pixel(50, 50).0, [0; 4], "Expand Appearance");
        s.execute("document.open", &json!({"name": "large.pdf", "dataBase64": vectorcraft_format::base64_encode(&pdf)})).unwrap();
        let shown = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap()));
        assert_eq!(shown.get_pixel(50, 50).0, [0; 4], "PDF");
    }
}

/// PDF 1.3 export flattens a large transparent Bitmap Rasterize on the image's own pixels: the
/// cleared 40% black art is left open and the opaque art stays black.
#[test]
fn pdf_1_3_flattening_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    let mut s = large_transparent_bitmap(false);
    let pdf = s
        .execute(
            "document.export",
            &json!({"format": "pdf", "compatibility": "1.3", "preserveEditing": false,
                    "flattener": {"balance": 0, "lineArtPpi": 72, "gradientPpi": 72}}),
        )
        .unwrap();
    s.execute("document.open", &json!({"name": "large.pdf", "dataBase64": pdf["dataBase64"]})).unwrap();
    let png = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap()));
    assert_eq!(png.get_pixel(50, 50).0, [0; 4], "PDF 1.3 leaves the cleared art open");
    assert_eq!(png.get_pixel(10, 10).0, [0, 0, 0, 255], "PDF 1.3 keeps the opaque black art");
}

/// The EPS TIFF preview shows the cleared 40% black art as white and keeps the opaque corner dark.
#[test]
fn eps_preview_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    let mut s = large_transparent_bitmap(false);
    let options = json!({"useArtboards": true, "previewFormat": "tiffColor", "transparentPreview": false, "thumbnails": false});
    let out = s.execute("document.exportEps", &options).unwrap();
    let preview = super::tests_eps::preview_tiff(&b64(&out));
    let center = preview.get_pixel(preview.width() / 2, preview.height() / 2).0;
    let corner = preview.get_pixel(preview.width() / 10, preview.height() / 10).0;
    let [r, g, b, _] = center;
    assert!(r.min(g).min(b) >= 250, "EPS preview shows white where the 40% black art clears: {center:?}");
    let [r, g, b, _] = corner;
    assert!(r.max(g).max(b) <= 5, "EPS preview keeps the opaque black art: {corner:?}");
}

/// The PDF page thumbnail shows the cleared 40% black art as white and keeps the opaque corner dark.
#[test]
fn pdf_thumbnail_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    let mut s = large_transparent_bitmap(false);
    let out = s.execute("document.exportPdf", &json!({"thumbnails": true, "preserveEditing": false})).unwrap();
    let mut thumbnails = super::tests_pdfwebview::thumbnails(&b64(&out));
    assert_eq!(thumbnails.len(), 1);
    let (width, height, rgb) = thumbnails.pop().unwrap();
    let thumbnail = image::RgbImage::from_raw(width, height, rgb).unwrap();
    let center = thumbnail.get_pixel(width / 2, height / 2).0;
    let corner = thumbnail.get_pixel(width / 10, height / 10).0;
    let [r, g, b] = center;
    assert!(r.min(g).min(b) >= 250, "PDF thumbnail shows white where the 40% black art clears: {center:?}");
    let [r, g, b] = corner;
    assert!(r.max(g).max(b) <= 5, "PDF thumbnail keeps the opaque black art: {corner:?}");
}

/// PDF export reports a Rasterize fallback once when only the page thumbnail needs it.
#[test]
fn pdf_export_reports_a_thumbnail_rasterize_band_fallback_once() {
    let mut s = session(f64::from(vectorcraft_pdf::THUMBNAIL_SIZE) * 100.0, 600.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 100, "y": 10, "width": 300, "height": 27})).unwrap();
    // At 2400 ppi the page makes the 10,000 by 900 image directly, within the 64-million-pixel limit.
    // A 100 pt thumbnail row covers the whole image, exceeding the 8.4-million-pixel band budget.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    for (command, options, expected) in [
        ("document.exportPdf", json!({"thumbnails": false, "preserveEditing": false}), 0),
        ("document.exportPdf", json!({"thumbnails": true, "preserveEditing": false}), 1),
        ("document.export", json!({"format": "pdf", "thumbnails": true, "preserveEditing": false}), 1),
    ] {
        let out = s.execute(command, &options).unwrap();
        let warnings = out["warnings"].as_array().unwrap();
        let fallbacks = warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))).count();
        assert_eq!(fallbacks, expected, "{command} with options {options} returned warnings {warnings:?}");
    }
}

/// Flatten Transparency measures coverage on the same grid as color: a 0.3 pt black stripe that a
/// large transparent Bitmap Rasterize keeps stays partly covered in the flattened image.
#[test]
fn flattening_uses_the_bitmap_effects_grid_for_coverage() {
    let mut s = session(100.0, 100.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100, "select": false})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10.3, "y": 0, "width": 0.3, "height": 100})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let params = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    let flat = s.execute("object.flattenTransparency", &json!({"balance": 0, "lineArtPpi": 72})).unwrap();
    assert_eq!(flat["rasterized"], 1);
    let png = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap()));
    // The 2400 ppi grid resolves the black stripe before the bitmap cutoff. At 72 ppi,
    // the stripe covers only 30% of the pixel, so the cutoff clears the mostly white pixel.
    let stripe = png.get_pixel(10, 10).0;
    assert!(stripe[3] > 0 && stripe[3] < 255 && stripe[0] < 128, "the stripe keeps partial black coverage: {stripe:?}");
    assert_eq!(png.get_pixel(50, 50)[3], 0, "the white background clears at the bitmap cutoff");
}

/// Flatten Transparency joins an undecodable image and a Rasterize band fallback in `warning` and
/// lists each in `warningDetails`.
#[test]
fn flattening_reports_decode_and_rasterize_band_warnings_separately() {
    let mut s = session(256.0, 256.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 256, "height": 256})).unwrap();
    let image = crate::tests_menucmds::place_undecodable_png(&mut s);
    s.execute("select.set", &json!({"ids": [image.0, art["id"]]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap();
    s.execute("transparency.set", &json!({"ids": [group["id"]], "opacity": 40})).unwrap();
    // The group's 2400 ppi image exceeds the band limits, so the fallback draws its children.
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    let flat = s.execute("object.flattenTransparency", &json!({"balance": 0, "lineArtPpi": 72, "preserveAlpha": true})).unwrap();
    let warnings = [
        "an image couldn't be decoded and is missing from the picture",
        "a Rasterize image could not be drawn on its own grid and was made at the resolution of the drawing around it",
    ];
    assert_eq!(flat["rasterized"], 1, "{flat}");
    assert_eq!(flat["warning"], json!(warnings.join("; ")));
    assert_eq!(flat["warningDetails"], json!(warnings));
}

/// Save As and Export of an EPS whose flattened Rasterize image is past the band limits each warn
/// once that the image was made at the resolution of the drawing around it.
#[test]
fn eps_save_and_export_report_a_rasterize_band_fallback_once() {
    let mut s = session(256.0, 256.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 256, "height": 256})).unwrap();
    s.execute("transparency.set", &json!({"ids": [art["id"]], "opacity": 40})).unwrap();
    // The transparent square needs flattening, and its 2400 ppi Rasterize image exceeds 64 million pixels.
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    let mut options = json!({"format": "eps", "previewFormat": "none", "thumbnails": false, "flattener": {"balance": 0, "lineArtPpi": 72}});
    let exported = s.execute("document.export", &options).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("eps-rasterize-fallback");
    options["path"] = json!(dir.join("large.eps").to_string_lossy());
    let saved = s.execute("file.saveAs", &options).unwrap();
    for (command, result) in [("document.export", exported), ("file.saveAs", saved)] {
        let warnings = result["warnings"].as_array().unwrap();
        let fallbacks = warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))).count();
        assert_eq!(fallbacks, 1, "{command} reports the Rasterize band fallback once: {warnings:?}");
    }
}

/// SVG export reports a Rasterize band fallback only on the artboard that contains the image.
#[test]
fn svg_export_reports_a_rasterize_band_fallback_only_on_its_artboard() {
    let mut s = session(1100.0, 80.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": second.x0 + 30.0, "y": second.y0 + 30.0, "width": 1000, "height": 1})).unwrap();
    // At 2400 ppi the image is wider than the band limit.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    for (board, expected) in [(0, 0), (1, 1)] {
        let out = s.execute("document.export", &json!({"format": "svg", "artboard": board})).unwrap();
        let fallbacks = out["warnings"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it")))
            .count();
        assert_eq!(fallbacks, expected, "artboard {board} returned warnings {}", out["warnings"]);
    }
}

/// Print reports a Rasterize band fallback only when an artboard it prints holds the image, in a
/// PDF and in PostScript.
#[test]
fn print_reports_a_rasterize_band_fallback_only_for_the_artboards_it_prints() {
    let mut s = session(1100.0, 80.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": second.x0 + 30.0, "y": second.y0 + 30.0, "width": 1000, "height": 1})).unwrap();
    // At 2400 ppi the image is wider than the band limit.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    for format in ["pdf", "postscript"] {
        for (range, expected) in [("1", 0), ("2", 1)] {
            let p = json!({"format": format, "settings": {"artboards": "range", "range": range}});
            let out = s.execute("file.print", &p).unwrap();
            let warnings = out["warnings"].as_array().cloned().unwrap_or_default();
            let fallbacks =
                warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))).count();
            assert_eq!(fallbacks, expected, "{format}, artboard {range}: {warnings:?}");
        }
    }
}

/// The warnings in `out` that contain `text`.
fn warnings_with(out: &Value, text: &str) -> usize {
    out["warnings"].as_array().into_iter().flatten().filter(|w| w.as_str().is_some_and(|w| w.contains(text))).count()
}

/// Two artboards side by side, with a 1000 by 1 pt Rasterize image past the band limits on the
/// second artboard.
fn band_fallback_on_the_second_artboard() -> Session {
    let mut s = session(1100.0, 80.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": second.x0 + 30.0, "y": second.y0 + 30.0, "width": 1000, "height": 1})).unwrap();
    // At 2400 ppi the image is wider than the band limit.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    s
}

const BAND_FALLBACK: &str = "made at the resolution of the drawing around it";

/// A hidden object's resource is omitted by ordinary exports. The same pattern is still written
/// when SVG explicitly keeps hidden objects, or when PDF writes a hidden layer as an optional layer.
#[test]
fn hidden_pattern_rasterize_band_warnings_follow_written_art() {
    let mut s = session(1100.0, 80.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let tile = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap()["id"].as_u64().unwrap();
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Wide", "width": 1000, "height": 10, "edit": false})).unwrap();
    s.execute("edit.clear", &json!({"ids": [tile]})).unwrap();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let patterned = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [patterned], "swatch": "Wide"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#108000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 20, "width": 20, "height": 20})).unwrap();

    let exports = [
        ("svg", "document.export", json!({"format": "svg"})),
        ("svg hidden", "document.export", json!({"format": "svg", "hiddenLayers": true})),
        ("pdf", "document.exportPdf", json!({"preserveEditing": false, "thumbnails": false})),
        ("pdf layers", "document.exportPdf", json!({"preserveEditing": false, "thumbnails": false, "createLayers": true})),
        ("emf", "document.export", json!({"format": "emf"})),
        ("wmf", "document.export", json!({"format": "wmf"})),
        ("pict", "document.export", json!({"format": "pict"})),
        ("eps", "document.export", json!({"format": "eps", "previewFormat": "none", "thumbnails": false})),
        ("print pdf", "file.print", json!({"format": "pdf", "settings": {"scaling": "fit"}})),
        ("print postscript", "file.print", json!({"format": "postscript", "settings": {"scaling": "fit"}})),
        ("print all layers", "file.print", json!({"format": "pdf", "settings": {"scaling": "fit", "printLayers": "all"}})),
    ];
    let mut found = vec![];
    let mut expected = vec![];
    for state in ["visible", "hidden object", "hidden layer"] {
        match state {
            "hidden object" => {
                s.execute("object.hide", &json!({"ids": [patterned]})).unwrap();
            }
            "hidden layer" => {
                s.execute("object.showAll", &json!({})).unwrap();
                s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
            }
            _ => {}
        }
        for (name, command, options) in &exports {
            let out = s.execute(command, options).unwrap();
            found.push((state, *name, warnings_with(&out, BAND_FALLBACK)));
            let kept = state == "visible" || *name == "svg hidden" || state == "hidden layer" && matches!(*name, "pdf layers" | "print all layers");
            expected.push((state, *name, usize::from(kept)));
        }
    }
    assert_eq!(found, expected, "(visibility, export, band warnings)");
}

/// EMF, WMF, PICT, EPS and version 7 `.ai` files of one artboard report a Rasterize band fallback
/// only when that artboard shows the image.
#[test]
fn vector_export_reports_a_rasterize_band_fallback_only_on_its_artboard() {
    let mut s = band_fallback_on_the_second_artboard();
    let formats = ["emf", "wmf", "pict", "eps", "ai"];
    let mut found = vec![];
    for format in formats {
        for board in [0, 1] {
            let p = match format {
                "eps" => json!({"format": format, "useArtboards": true, "artboard": board, "previewFormat": "none", "thumbnails": false}),
                "ai" => json!({"format": format, "aiVersion": 7, "artboard": board}),
                _ => json!({"format": format, "artboard": board}),
            };
            let out = s.execute("document.export", &p).unwrap();
            found.push((format, board, warnings_with(&out, BAND_FALLBACK)));
        }
    }
    let expected: Vec<_> = formats.into_iter().flat_map(|f| [(f, 0, 0), (f, 1, 1)]).collect();
    assert_eq!(found, expected, "(format, artboard, band warnings)");
}

/// A PDF reports a Rasterize band fallback only when a page it writes shows the image, on the
/// artboards chosen and in the layers it writes, also when it flattens transparency.
#[test]
fn pdf_export_reports_a_rasterize_band_fallback_only_on_its_pages_and_layers() {
    let mut s = band_fallback_on_the_second_artboard();
    let mut found = vec![];
    for command in ["document.exportPdf", "document.export"] {
        for board in [0, 1] {
            let mut p = json!({"artboard": board, "thumbnails": false, "preserveEditing": false});
            if command == "document.export" {
                p["format"] = json!("pdf");
            }
            let out = s.execute(command, &p).unwrap();
            found.push((command, board, warnings_with(&out, BAND_FALLBACK)));
        }
    }
    let expected = [("document.exportPdf", 0, 0), ("document.exportPdf", 1, 1), ("document.export", 0, 0), ("document.export", 1, 1)];
    assert_eq!(found, expected, "(command, artboard, band warnings)");

    // A PDF 1.3 flattens the transparent image; nothing on the first artboard overlaps it.
    let image = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id;
    s.execute("transparency.set", &json!({"ids": [image.0], "opacity": 40})).unwrap();
    let pdf13 = |s: &mut Session, board: usize| {
        let p = json!({"artboard": board, "compatibility": "1.3", "thumbnails": false, "preserveEditing": false});
        warnings_with(&s.execute("document.exportPdf", &p).unwrap(), BAND_FALLBACK)
    };
    assert_eq!([pdf13(&mut s, 0), pdf13(&mut s, 1)], [0, 1], "PDF 1.3 band warnings on artboards 1 and 2");

    // The same image on a layer that doesn't print, on the first artboard.
    let mut s = session(1100.0, 80.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let notes = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    s.execute("layer.setProps", &json!({"id": notes, "printable": false})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap();
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    let mut found = vec![];
    for (include, layers) in [(false, false), (true, false), (false, true)] {
        let p = json!({"includeNonPrinting": include, "createLayers": layers, "thumbnails": false, "preserveEditing": false});
        let out = s.execute("document.exportPdf", &p).unwrap();
        found.push((include, layers, warnings_with(&out, BAND_FALLBACK)));
    }
    // createLayers writes the layer, which doesn't print, as an optional content group.
    assert_eq!(found, [(false, false, 0), (true, false, 1), (false, true, 1)], "(includeNonPrinting, createLayers, band warnings)");

    // A non-printing sublayer of a printable layer contributes only when the PDF includes it.
    let mut s = session(1100.0, 80.0, 1);
    let parent = s.execute("layer.new", &json!({})).unwrap()["id"].clone();
    let notes = s.execute("layer.newSublayer", &json!({"parent": parent})).unwrap()["id"].clone();
    s.execute("layer.setProps", &json!({"id": notes, "printable": false})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap();
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    let out = s.execute("document.exportPdf", &json!({"artboard": 0})).unwrap();
    assert_eq!(warnings_with(&out, BAND_FALLBACK), 0, "the PDF leaves out the non-printing sublayer");
    let out = s.execute("document.exportPdf", &json!({"artboard": 0, "includeNonPrinting": true})).unwrap();
    assert_eq!(warnings_with(&out, BAND_FALLBACK), 1, "the PDF includes the non-printing sublayer");
}

/// A PDF reports no Rasterize band fallback for a pattern that only the fill or the opacity mask
/// of a layer it leaves out uses.
#[test]
fn pdf_export_reports_no_rasterize_band_fallback_in_a_pattern_of_a_layer_it_leaves_out() {
    use std::sync::Arc;
    use vectorcraft_color::Paint;
    use vectorcraft_doc::{NodeId, OpacityMask, PatternDef};

    let layer_using_the_pattern = |masked: bool| {
        let mut s = session(1100.0, 80.0, 1);
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        let tile = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap()["id"].as_u64().unwrap();
        // At 2400 ppi the image is wider than the band limit.
        let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        let notes = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("layer.setProps", &json!({"id": notes, "printable": false})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let mask = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();

        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let tile = doc.remove(NodeId(tile)).unwrap();
        doc.patterns.push(PatternDef::new("Wide", vec![tile]));
        let fill = Paint::Pattern { pattern: "Wide".into(), xf: Default::default() };
        let mut mask = (*doc.remove(NodeId(mask)).unwrap()).clone();
        let layer = doc.node_mut(NodeId(notes)).unwrap();
        if masked {
            mask.appearance.set_fill(fill);
            layer.extras_mut().mask = Some(Box::new(OpacityMask::new(mask, false)));
        } else {
            layer.appearance.set_fill(fill);
        }
        s
    };
    let mut found = vec![];
    for masked in [false, true] {
        let mut s = layer_using_the_pattern(masked);
        for include in [false, true] {
            let p = json!({"includeNonPrinting": include, "thumbnails": false, "preserveEditing": false});
            let out = s.execute("document.exportPdf", &p).unwrap();
            found.push((masked, include, warnings_with(&out, BAND_FALLBACK)));
        }
    }
    let expected = [(false, false, 0), (false, true, 1), (true, false, 0), (true, true, 1)];
    assert_eq!(found, expected, "(opacity mask, includeNonPrinting, band warnings)");
}

/// SVG, EMF, EPS, PDF and print report a Rasterize band fallback only for the images they write:
/// not for a symbol instance or a rasterized group that only another artboard shows.
#[test]
fn exports_report_a_rasterize_band_fallback_only_for_the_images_they_write() {
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    let symbol = || {
        use std::sync::Arc;
        use vectorcraft_doc::{Node, NodeId, NodeKind, Symbol};

        let mut s = session(1100.0, 80.0, 2);
        let second = s.doc().unwrap().doc.artboards[1].rect;
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40000, "height": 400})).unwrap();
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        // The group's Grain draws the 40,000 × 400 pixel image, past the band limits.
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"effect": "texture.grain", "params": {}})).unwrap();
        // The group becomes a symbol's art, placed at 1/50 of its size on the second artboard only.
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = doc.remove(NodeId(group)).unwrap();
        doc.symbols.push(Symbol { name: "Wide".into(), art, dynamic: false });
        let xf = craft_geom::Affine::translate((second.x0 + 30.0, second.y0 + 30.0)) * craft_geom::Affine::scale(0.02);
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf });
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(instance));
        s
    };
    let group = || {
        let mut s = session(1100.0, 80.0, 2);
        let second = s.doc().unwrap().doc.artboards[1].rect;
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        let wide = s.execute("shape.rectangle", &json!({"x": second.x0 + 30.0, "y": second.y0 + 30.0, "width": 1000, "height": 1})).unwrap();
        let dot = s.execute("shape.rectangle", &json!({"x": second.x0 + 30.0, "y": second.y0 + 40.0, "width": 1, "height": 1})).unwrap();
        s.execute("select.set", &json!({"ids": [wide["id"], dot["id"]]})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        // The group's 2400 ppi image is wider than the band limit.
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        s
    };
    let mut found = vec![];
    for (art, make) in [("symbol", &symbol as &dyn Fn() -> Session), ("group", &group)] {
        let mut s = make();
        for board in [0, 1] {
            let exports = [
                ("svg", "document.export", json!({"format": "svg", "artboard": board})),
                ("emf", "document.export", json!({"format": "emf", "artboard": board})),
                (
                    "eps",
                    "document.export",
                    json!({"format": "eps", "useArtboards": true, "artboard": board, "previewFormat": "none", "thumbnails": false}),
                ),
                ("pdf", "document.exportPdf", json!({"artboard": board, "thumbnails": false, "preserveEditing": false})),
                ("print", "file.print", json!({"format": "pdf", "settings": {"artboards": "range", "range": (board + 1).to_string()}})),
            ];
            // EPS export makes no image past the band limits for the scaled instance.
            for (format, command, p) in exports.into_iter().filter(|(format, ..)| art == "group" || *format != "eps") {
                let out = s.execute(command, &p).unwrap();
                found.push((art, format, board, warnings_with(&out, BAND_FALLBACK)));
            }
        }
    }
    let formats = |art| if art == "group" { vec!["svg", "emf", "eps", "pdf", "print"] } else { vec!["svg", "emf", "pdf", "print"] };
    let expected: Vec<_> = ["symbol", "group"]
        .into_iter()
        .flat_map(|art| [0, 1].into_iter().flat_map(move |board| formats(art).into_iter().map(move |f| (art, f, board, board))))
        .collect();
    assert_eq!(found, expected, "(art, format, artboard, band warnings)");

    // A non-printing sublayer of a printable layer that has a Transform effect of its own: the PDF
    // writes the sublayer's image only when it includes the layers that don't print.
    let mut s = session(1100.0, 80.0, 1);
    let parent = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    let notes = s.execute("layer.newSublayer", &json!({"parent": parent})).unwrap()["id"].clone();
    s.execute("layer.setProps", &json!({"id": notes, "printable": false})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 1000, "height": 1})).unwrap();
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let layer = doc.node_mut(vectorcraft_doc::NodeId(parent)).unwrap();
    layer.appearance.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({}), visible: true });
    let mut found = vec![];
    for include in [false, true] {
        let p = json!({"artboard": 0, "includeNonPrinting": include, "thumbnails": false, "preserveEditing": false});
        found.push((include, warnings_with(&s.execute("document.exportPdf", &p).unwrap(), BAND_FALLBACK)));
    }
    assert_eq!(found, [(false, 0), (true, 1)], "(includeNonPrinting, band warnings) under a layer with a Transform effect");
}

/// The Rasterize band warnings of SVG, EMF, EPS, PDF and PDF print exports of artboard `board`.
fn band_warnings_of_exports(s: &mut Session, board: usize) -> Vec<(&'static str, usize)> {
    let exports = [
        ("svg", "document.export", json!({"format": "svg", "artboard": board})),
        ("emf", "document.export", json!({"format": "emf", "artboard": board})),
        ("eps", "document.export", json!({"format": "eps", "useArtboards": true, "artboard": board, "previewFormat": "none", "thumbnails": false})),
        ("pdf", "document.exportPdf", json!({"artboard": board, "thumbnails": false, "preserveEditing": false})),
        ("print", "file.print", json!({"format": "pdf", "settings": {"artboards": "range", "range": (board + 1).to_string()}})),
    ];
    exports.into_iter().map(|(format, command, p)| (format, warnings_with(&s.execute(command, &p).unwrap(), BAND_FALLBACK))).collect()
}

/// A black 1000 × 1 pt rectangle at (`x`, `y`) with a 2400 ppi Rasterize, wider than the band
/// limit, followed by a Transform effect that moves its image by 1 pt. Returns its id.
fn wide_rasterize_moved(s: &mut Session, x: f64, y: f64) -> u64 {
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 1000, "height": 1})).unwrap()["id"].as_u64().unwrap();
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "params": {"moveH": 1}})).unwrap();
    id
}

/// Exports report a Rasterize band fallback held by an image that another image draws: a symbol's
/// Rasterize image, which a group's Grain draws on the second artboard. The symbol's own image
/// stays in the prepared document but is not written.
#[test]
fn exports_report_a_rasterize_band_fallback_drawn_into_another_image() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, Node, NodeId, NodeKind, Symbol};

    let mut s = session(1100.0, 80.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    let wide = wide_rasterize_moved(&mut s, 0.0, 0.0);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = doc.remove(NodeId(wide)).unwrap();
    doc.symbols.push(Symbol { name: "Wide".into(), art, dynamic: false });
    let xf = craft_geom::Affine::translate((second.x0 + 30.0, second.y0 + 30.0));
    let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf });
    let mut group = Node::new(doc.alloc_id(), NodeKind::Group { children: vec![Arc::new(instance)], clip: false });
    group.appearance.effects.push(Effect { id: "texture.grain".into(), params: json!({}), visible: true });
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(group));
    let found: Vec<_> = [0, 1].into_iter().map(|board| (board, band_warnings_of_exports(&mut s, board))).collect();
    let expected: Vec<_> = [0, 1].into_iter().map(|board| (board, ["svg", "emf", "eps", "pdf", "print"].map(|f| (f, board)).to_vec())).collect();
    assert_eq!(found, expected, "(artboard, (format, band warnings))");
}

/// Exports report a Rasterize band fallback whose image a color adjustment makes into a new image:
/// a Rasterize moved by a Transform effect after it, in a group with an inverting Curves.
#[test]
fn exports_report_a_rasterize_band_fallback_in_a_recolored_image() {
    let mut s = session(1100.0, 80.0, 1);
    wide_rasterize_moved(&mut s, 30.0, 30.0);
    s.execute("object.group", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "adjust.curves", "params": {"points": [[0, 255], [255, 0]]}})).unwrap();
    let found = band_warnings_of_exports(&mut s, 0);
    assert_eq!(found, ["svg", "emf", "eps", "pdf", "print"].map(|f| (f, 1)), "(format, band warnings)");
}

/// Exports report a Rasterize band fallback held by a symbol's image that an inverting Curves on
/// the instance, on the second artboard, makes into a new image, and only for that artboard. The
/// symbol stays in the prepared document, but no art uses it any more, so the file does not write
/// its image.
#[test]
fn exports_report_a_rasterize_band_fallback_in_a_recolored_symbol_instance() {
    use std::sync::Arc;
    use vectorcraft_doc::{Effect, Node, NodeId, NodeKind, Symbol};

    let mut s = session(1100.0, 80.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    let wide = wide_rasterize_moved(&mut s, 0.0, 0.0);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = doc.remove(NodeId(wide)).unwrap();
    doc.symbols.push(Symbol { name: "Wide".into(), art, dynamic: false });
    let xf = craft_geom::Affine::translate((second.x0 + 30.0, second.y0 + 30.0));
    let mut instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf });
    let curves = json!({"points": [[0, 255], [255, 0]]});
    instance.appearance.effects.push(Effect { id: "adjust.curves".into(), params: curves, visible: true });
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(instance));
    let found: Vec<_> = [0, 1].into_iter().map(|board| (board, band_warnings_of_exports(&mut s, board))).collect();
    let expected: Vec<_> = [0, 1].into_iter().map(|board| (board, ["svg", "emf", "eps", "pdf", "print"].map(|f| (f, board)).to_vec())).collect();
    assert_eq!(found, expected, "(artboard, (format, band warnings))");
}

/// PDF reports a Rasterize band fallback for an image that starts less than 1 pt past the right
/// edge of its artboard, as it writes the objects within 1 pt of the page. SVG and EMF do not write
/// it and do not report it. The image the EPS flattener makes of the same art starts more than 1 pt
/// past the edge: the EPS does not write or report it.
#[test]
fn pdf_export_reports_a_rasterize_band_fallback_within_1_pt_of_the_page() {
    let mut s = session(1100.0, 80.0, 1);
    let right = s.doc().unwrap().doc.artboards[0].rect.x1;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    // The image reaches about 2 pt to the left of the art (the flattener's about 1.3 pt): it
    // starts about 0.5 pt past the edge.
    s.execute("shape.rectangle", &json!({"x": right + 2.5, "y": 30, "width": 1000, "height": 1})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    // The group's 2400 ppi image is wider than the band limit.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    let found: Vec<_> = band_warnings_of_exports(&mut s, 0).into_iter().filter(|(format, _)| *format != "print").collect();
    assert_eq!(found, [("svg", 0), ("emf", 0), ("eps", 0), ("pdf", 1)], "(format, band warnings)");
}

/// EPS reports a Rasterize band fallback for a flattened image that starts less than 1 pt past the
/// right edge of its artboard when stroke trimming is off and the EPS writes the objects within
/// 1 pt of the page. It does not report an image that starts further away. With trimming on, the
/// export crops the art to the page first and reports neither.
#[test]
fn eps_export_reports_a_rasterize_band_fallback_within_1_pt_of_the_page_without_trimming() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let fallbacks = |past: f64| {
        let mut s = session(1100.0, 80.0, 1);
        let right = s.doc().unwrap().doc.artboards[0].rect.x1;
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        s.execute("shape.rectangle", &json!({"x": right + past, "y": 30, "width": 1000, "height": 1})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        // The group's 2400 ppi image is wider than the band limit.
        let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        [true, false].map(|on| {
            let p = json!({"format": "eps", "useArtboards": true, "artboard": 0, "previewFormat": "none", "thumbnails": false});
            let out = with_trim_inner_lobes(on, || s.execute("document.export", &p)).unwrap();
            warnings_with(&out, BAND_FALLBACK)
        })
    };
    // The flattener's 300 ppi image reaches about 1.3 pt to the left of the art: it starts about
    // 0.7 pt and 1.7 pt past the edge.
    let found = [2.0, 3.0].map(|past| (past, fallbacks(past)));
    assert_eq!(found, [(2.0, [0, 1]), (3.0, [0, 0])], "(pt from the edge to the art, band warnings with trimming on and off)");
}

/// With stroke trimming on, the export leaves out a plain path whose Rasterize image does not
/// reach the page and keeps a rasterized group. The PDF writes the kept image within 1 pt of the
/// page and warns for it, and the fallback drawn for a symbol on another artboard does not count.
#[test]
fn pdf_export_reports_a_rasterize_band_fallback_within_1_pt_of_the_page_only_for_art_it_keeps() {
    use std::sync::Arc;
    use vectorcraft_doc::{Node, NodeId, NodeKind, Symbol};
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let make_session = |grouped: bool| {
        let mut s = session(1100.0, 80.0, 2);
        let right = s.doc().unwrap().doc.artboards[0].rect.x1;
        let second = s.doc().unwrap().doc.artboards[1].rect;
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        // The image reaches about 2 pt to the left of the art: it starts about 0.5 pt past the edge.
        s.execute("shape.rectangle", &json!({"x": right + 2.5, "y": 30, "width": 1000, "height": 1})).unwrap();
        if grouped {
            s.execute("object.group", &json!({})).unwrap();
        }
        let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40000, "height": 400})).unwrap();
        let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        // The group's Grain draws the 40,000 × 400 pixel image, past the band limits.
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        s.execute("effect.apply", &json!({"effect": "texture.grain", "params": {}})).unwrap();
        // The group becomes a symbol's art, placed at 1/50 of its size on the second artboard only.
        let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let art = doc.remove(NodeId(group)).unwrap();
        doc.symbols.push(Symbol { name: "Wide".into(), art, dynamic: false });
        let xf = craft_geom::Affine::translate((second.x0 + 30.0, second.y0 + 30.0)) * craft_geom::Affine::scale(0.02);
        let instance = Node::new(doc.alloc_id(), NodeKind::SymbolInstance { symbol: "Wide".into(), xf });
        Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(instance));
        s
    };

    let mut found = Vec::new();
    for grouped in [false, true] {
        let mut s = make_session(grouped);
        for on in [true, false] {
            let p = json!({"artboard": 0, "thumbnails": false, "preserveEditing": false});
            let out = with_trim_inner_lobes(on, || s.execute("document.exportPdf", &p)).unwrap();
            found.push((grouped, on, warnings_with(&out, BAND_FALLBACK)));
        }
    }
    assert_eq!(found, [(false, true, 0), (false, false, 1), (true, true, 1), (true, false, 1)], "(grouped, trimming, band warnings)");
}

/// PDF 1.3 and EPS report a Rasterize band fallback in an image the transparency flattener makes
/// only for the page that holds the image, with stroke trimming on or off.
#[test]
fn pdf_and_eps_exports_report_a_flattened_rasterize_band_fallback_only_on_the_page_with_its_image() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    let mut s = session(1100.0, 80.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#108000"})).unwrap();
    // Opaque artwork spans both artboards and overlaps the transparent artwork.
    s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": second.x0 + 1040.0, "height": 30})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let image = s.execute("shape.rectangle", &json!({"x": second.x0 + 30.0, "y": 30, "width": 1000, "height": 1})).unwrap()["id"].as_u64().unwrap();
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    s.execute("transparency.set", &json!({"ids": [image], "opacity": 40})).unwrap();

    // The flattener keeps the opaque vector regions and the flattened image lies on the second artboard.
    for on in [true, false] {
        let pdf = [0, 1].map(|board| {
            let p = json!({"artboard": board, "compatibility": "1.3", "thumbnails": false, "preserveEditing": false});
            let out = with_trim_inner_lobes(on, || s.execute("document.exportPdf", &p)).unwrap();
            warnings_with(&out, BAND_FALLBACK)
        });
        assert_eq!(pdf, [0, 1], "PDF 1.3 band warnings on artboards 1 and 2 with trimming {on}");

        let eps = [0, 1].map(|board| {
            let p = json!({"artboard": board, "flattenerPreset": "high", "previewFormat": "none", "thumbnails": false});
            let out = with_trim_inner_lobes(on, || s.execute("document.exportEps", &p)).unwrap();
            warnings_with(&out, BAND_FALLBACK)
        });
        assert_eq!(eps, [0, 1], "EPS band warnings on artboards 1 and 2 with trimming {on}");
    }
}

/// Print reports a Rasterize band fallback for an image that starts less than 1 pt past the right
/// edge of its artboard when it prints vector pages, which hold the objects within 1 pt of their
/// area. Print as Bitmap draws only the area, and neither reports an image 5 pt past the edge.
#[test]
fn print_reports_a_rasterize_band_fallback_within_1_pt_of_vector_pages() {
    let fallbacks = |past: f64| {
        let mut s = session(1100.0, 80.0, 1);
        let right = s.doc().unwrap().doc.artboards[0].rect.x1;
        s.execute("paint.setStroke", &json!({"none": true})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
        // The image reaches about 2 pt to the left of the art.
        s.execute("shape.rectangle", &json!({"x": right + past + 2.0, "y": 30, "width": 1000, "height": 1})).unwrap();
        s.execute("object.group", &json!({})).unwrap();
        let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
        s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
        // The paper is wider than the artboard, so the page does not cut the image off.
        [false, true].map(|bitmap| {
            let settings = json!({"media": "custom", "width": 1300, "height": 300, "advanced": {"printAsBitmap": bitmap}});
            warnings_with(&s.execute("file.print", &json!({"format": "pdf", "settings": settings})).unwrap(), BAND_FALLBACK)
        })
    };
    assert_eq!([0.5, 5.0].map(|past| (past, fallbacks(past))), [(0.5, [1, 0]), (5.0, [0, 0])], "(pt past the edge, [vector, bitmap])");
}

/// SVG export reports no Rasterize band fallback for a symbol that no art uses: the SVG writes
/// only the symbols its art places or its type shows as inline graphics.
#[test]
fn svg_export_reports_no_rasterize_band_fallback_in_an_unused_symbol() {
    let mut s = session(1100.0, 80.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 40000, "height": 400})).unwrap();
    let params = json!({"background": "transparent", "useDocumentResolution": false, "resolution": 72});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    // The group's Grain draws the 40,000 × 400 pixel image, past the band limits.
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"effect": "texture.grain", "params": {}})).unwrap();
    let fallbacks = |s: &mut Session, p: Value| {
        let out = s.execute("document.export", &p).unwrap();
        let warnings = out["warnings"].as_array().cloned().unwrap_or_default();
        warnings.iter().filter(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))).count()
    };
    let (board, whole) = (json!({"format": "svg", "artboard": 0}), json!({"format": "svg"}));
    assert_eq!(fallbacks(&mut s, board.clone()), 1, "the art on the artboard");
    // The same art as the art of a symbol that nothing places.
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let art = doc.remove(vectorcraft_doc::NodeId(group)).unwrap();
    doc.symbols.push(vectorcraft_doc::Symbol { name: "Wide".into(), art, dynamic: false });
    assert_eq!(fallbacks(&mut s, board.clone()), 0, "the artboard's SVG writes no instance");
    assert_eq!(fallbacks(&mut s, whole), 0, "the document's SVG writes no instance");
    // Type on the artboard that shows the symbol as an inline graphic draws it.
    let text = s.execute("text.create", &json!({"x": 10, "y": 40, "text": "x", "size": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.insertInline", &json!({"id": text, "at": 0, "symbol": "Wide"})).unwrap();
    assert_eq!(fallbacks(&mut s, board.clone()), 1, "the symbol shown inline");
    s.execute("object.hide", &json!({"ids": [text]})).unwrap();
    assert_eq!(fallbacks(&mut s, board), 0, "the hidden inline symbol is omitted");
    assert_eq!(
        fallbacks(&mut s, json!({"format": "svg", "artboard": 0, "hiddenLayers": true})),
        1,
        "SVG that explicitly keeps the hidden inline symbol reports its fallback"
    );
}

/// SVG export reports a Rasterize band fallback when the image's raster-effects padding reaches
/// the artboard from art outside it.
#[test]
fn svg_export_reports_a_rasterize_band_fallback_when_padding_reaches_the_artboard() {
    let mut s = session(100.0, 80.0, 1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    s.execute("document.rasterEffectsSettings", &json!({"background": "white", "clippingMask": false, "addAround": 4})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": board.x1 + 3.0, "y": board.y0 + 30.0, "width": 1000, "height": 1})).unwrap();
    // The 2400 ppi image exceeds the band width limit, and the fallback image's white padding reaches the artboard.
    let params = json!({"background": "transparent", "antiAlias": "none", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    let out = s.execute("document.export", &json!({"format": "svg", "artboard": 0})).unwrap();
    let svg = String::from_utf8(b64(&out)).unwrap();
    assert!(svg.contains("<image"), "the SVG includes the padded raster image");
    assert!(
        out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))),
        "warnings: {}",
        out["warnings"]
    );
}

/// SVG Tiny export reports a Rasterize band fallback in a group it bakes with an opacity mask.
#[test]
fn svg_tiny_export_reports_a_rasterize_band_fallback_in_a_baked_group_with_a_mask() {
    let mut s = rasterize_with_incomplete_mask();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 0.1}})).unwrap();

    let out = s.execute("document.export", &json!({"format": "svg", "profile": "tiny12", "artboard": 0})).unwrap();
    let svg = String::from_utf8(b64(&out)).unwrap();
    assert!(svg.contains("<image"), "the SVG includes the baked group image");
    assert!(
        out["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))),
        "warnings: {}",
        out["warnings"]
    );
}

/// A legacy `.ai` save flattens an image masked by a large transparent Bitmap Rasterize on the
/// effect's own pixels: the 40% black art shows nothing and the opaque art stays black.
#[test]
fn legacy_ai_export_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    use std::sync::Arc;

    use craft_geom::Affine;
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind, OpacityMask};
    use vectorcraft_render::Rendered;

    let mut s = large_transparent_bitmap(false);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let group = doc.layers[0].children().unwrap()[0].id;
    // The inverted, unclipped mask reveals the image wherever its black art survives Rasterize.
    // The effect stays live until the legacy image flattener draws the mask.
    let mut mask = OpacityMask::new((*doc.remove(group).unwrap()).clone(), false);
    mask.invert = true;
    let black = Rendered { width: 100, height: 100, pixels: [0, 0, 0, 255].repeat(100 * 100) };
    let key = "black".to_string();
    doc.images.insert(key.clone(), ImageBlob::new("image/png", black.to_png().unwrap()));
    let image = ImageObject { key, width: 100, height: 100, xf: Affine::IDENTITY, link: None, placement: Default::default(), pixels: None };
    let mut node = Node::new(doc.alloc_id(), NodeKind::Image(Box::new(image)));
    node.extras_mut().mask = Some(Box::new(mask));
    doc.insert(Some(doc.layers[0].id), 0, node).unwrap();

    let ai = s.execute("document.export", &json!({"format": "ai", "aiVersion": 7, "transparentImages": "flatten"})).unwrap();
    s.execute("document.open", &json!({"name": "large.ai", "dataBase64": ai["dataBase64"]})).unwrap();
    let png = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap()));
    assert_eq!(png.get_pixel(50, 50)[3], 0, "legacy .ai leaves the cleared art outside the flattened image's clip");
    assert_eq!(png.get_pixel(10, 10).0, [0, 0, 0, 255], "legacy .ai keeps the opaque black art");
}

/// An opaque black 20 pt square covers the top-left corner of a 100 pt square of 40% black.
/// The group has a transparent Bitmap Rasterize at 2400 ppi (more than 8.4 million pixels),
/// followed by a Gaussian Blur when `blur` is set.
fn large_transparent_bitmap(blur: bool) -> Session {
    let mut s = session(100.0, 100.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    let opaque = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [id], "opacity": 40})).unwrap();
    s.execute("select.set", &json!({"ids": [id, opaque]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let params = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();
    if blur {
        s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 0.1}})).unwrap();
    }
    s
}

/// Save for Web cuts a large transparent Bitmap Rasterize off on the image's own pixels: the 40%
/// black art is clear in a PNG-24.
#[test]
fn save_for_web_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    let mut s = large_transparent_bitmap(false);
    let out = s.execute("document.exportForWeb", &json!({"format": "png24"})).unwrap();
    let png = rgba(&vectorcraft_format::base64_decode(out["files"][0]["dataBase64"].as_str().unwrap()).unwrap());
    assert_eq!(png.dimensions(), (100, 100));
    assert_eq!(png.get_pixel(50, 50).0, [0; 4], "Save for Web PNG-24 cuts the art off on the image's own pixels");
    assert_eq!(png.get_pixel(10, 10).0, [0, 0, 0, 255], "Save for Web PNG-24 keeps the opaque art");
}

/// Print as Bitmap cuts a large transparent Bitmap Rasterize off on the image's own pixels: the
/// 40% black art leaves the printed image white.
#[test]
fn print_as_bitmap_cuts_a_large_bitmap_effect_off_on_its_own_pixels() {
    let s = large_transparent_bitmap(false);
    let set: vectorcraft_pdf::PrintSettings = serde_json::from_value(json!({"advanced": {"printAsBitmap": true}})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let bitmap = crate::cmd::printadvanced::prepare("file.print", doc, &set, &s.prefs.flattener_presets, false).unwrap().unwrap();
    let opts = vectorcraft_render::RenderOptions { background: Some([255; 4]), ..Default::default() };
    let img = vectorcraft_render::Renderer::new().render_region_with(&bitmap, craft_geom::Rect::new(0.0, 0.0, 100.0, 100.0), 1.0, &opts);
    let at = (50 * img.width as usize + 50) * 4;
    let printed: [u8; 4] = img.pixels[at..at + 4].try_into().unwrap();
    let [r, g, b, a] = printed;
    assert!(r.min(g).min(b).min(a) >= 250, "Print as Bitmap cuts the art off on the image's own pixels: {printed:?}");
    let at = (10 * img.width as usize + 10) * 4;
    let printed = &img.pixels[at..at + 4];
    assert!(printed[..3].iter().all(|&c| c <= 5) && printed[3] == 255, "Print as Bitmap keeps the opaque art: {printed:?}");
}

fn rasterize_with_incomplete_mask() -> Session {
    use std::sync::Arc;
    use vectorcraft_doc::{NodeId, OpacityMask};

    let mut s = session(100.0, 100.0, 1);
    let mask = crate::tests_menucmds::place_undecodable_png(&mut s);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [art]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    let params = json!({"colorModel": "bitmap", "background": "transparent", "useDocumentResolution": false, "resolution": 2400});
    s.execute("effect.apply", &json!({"effect": "rasterize", "params": params})).unwrap();

    // The mask belongs to the child, so the bands must render it as part of the Rasterize source.
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let mask = doc.remove(mask).unwrap();
    doc.node_mut(NodeId(art)).unwrap().extras_mut().mask = Some(Box::new(OpacityMask::new((*mask).clone(), false)));
    s
}

#[test]
fn a_raster_export_warns_when_an_incomplete_mask_discards_rasterize_bands() {
    let mut s = rasterize_with_incomplete_mask();
    let out = s.execute("document.export", &json!({"format": "png", "ppi": 72, "background": "transparent"})).unwrap();
    let warnings = out["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))),
        "an export reports a Rasterize band fallback: {warnings:?}"
    );
}

#[test]
fn export_pdf_warns_when_an_incomplete_mask_discards_rasterize_bands() {
    let mut s = rasterize_with_incomplete_mask();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 0.1}})).unwrap();

    let out = s.execute("document.exportPdf", &json!({"preserveEditing": false})).unwrap();
    let warnings = out["warnings"].as_array().unwrap();
    assert!(
        warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("made at the resolution of the drawing around it"))),
        "document.exportPdf warns when an incomplete mask makes a baked Rasterize image use the surrounding drawing's resolution: {warnings:?}"
    );
}

/// Appearance of Black › Printing / Exporting (#394): Output All Blacks as Rich Black makes an
/// RGB PNG of a CMYK document draw pure black ink as RGB black; Accurately (the default) shows it
/// through the CMYK profile. `blackOnScreen` does not change the export; a rich black is the same
/// either way.
#[test]
fn black_output_rich_draws_pure_cmyk_black_as_rgb_black_in_png() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 20, "height": 20, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    let centre = |s: &mut Session| {
        let png = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap()));
        png.get_pixel(10, 10).0
    };
    let accurate = centre(&mut s);
    let shown = vectorcraft_color::Color::cmyk(0.0, 0.0, 0.0, 1.0).to_rgba8(1.0);
    assert!(accurate.iter().zip(shown).all(|(a, b)| a.abs_diff(b) <= 1), "accurate: {accurate:?}");
    assert!(accurate[0] > 10, "accurate: dark grey, not RGB black");
    s.execute("prefs.set", &json!({"key": "blackOnScreen", "value": "rich"})).unwrap();
    assert_eq!(centre(&mut s), accurate, "blackOnScreen does not change exports");
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "rich"})).unwrap();
    assert_eq!(centre(&mut s), [0, 0, 0, 255], "rich: RGB black");
    s.execute("select.all", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0.6, "m": 0.4, "y": 0.4, "k": 1}})).unwrap();
    let rich = centre(&mut s);
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "accurate"})).unwrap();
    assert_eq!(centre(&mut s), rich, "a rich black shows the same either way");
}

/// Output All Blacks as Rich Black reaches a CMYK document, which is composed from ink planes (here
/// with a blending mode), and leaves CMYK-model exports alone: only RGB output changes.
#[test]
fn black_output_rich_covers_ink_plane_documents_and_leaves_cmyk_exports_alone() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 40, "height": 20, "colorMode": "cmyk"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": {"c": 0, "m": 0, "y": 0, "k": 1}})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 20, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 30, "y": 0, "width": 10, "height": 20})).unwrap();
    s.execute("transparency.set", &json!({"blendMode": "multiply"})).unwrap();
    let png =
        |s: &mut Session| rgba(&b64(&s.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap())).get_pixel(10, 10).0;
    let cmyk = |s: &mut Session, format: &str| b64(&s.execute("document.export", &json!({"format": format, "colorModel": "cmyk"})).unwrap());
    let accurate = png(&mut s);
    assert!(accurate[0] > 10, "accurate: dark grey, {accurate:?}");
    let inks = [cmyk(&mut s, "tiff"), cmyk(&mut s, "jpg")];
    s.execute("prefs.set", &json!({"key": "blackOutput", "value": "rich"})).unwrap();
    assert_eq!(png(&mut s), [0, 0, 0, 255], "rich: RGB black through the ink planes too");
    assert!(inks == [cmyk(&mut s, "tiff"), cmyk(&mut s, "jpg")], "CMYK exports keep the document's inks");
}

#[test]
fn png_says_it_is_srgb_unless_embed_icc_is_false() {
    let mut s = session(40.0, 30.0, 1);
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    let png = |s: &mut Session, p: Value| b64(&s.execute("document.export", &p).unwrap());
    let on = png(&mut s, json!({"format": "png"}));
    assert_eq!(png_chunk(&on, b"sRGB"), Some(&[0u8][..]), "an sRGB chunk, perceptual intent");
    let off = png(&mut s, json!({"format": "png", "embedIcc": false}));
    assert!(png_chunk(&off, b"sRGB").is_none());
    assert_eq!(rgba(&on), rgba(&off), "same pixels either way");
    let r = s.execute("document.formats", &json!({})).unwrap();
    let f = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "png").unwrap();
    assert!(f["options"].get("embedIcc").is_some(), "png lists embedIcc");
}

/// WebP, lossless or lossy, holds the sRGB profile in an `ICCP` chunk unless `embedIcc` is false,
/// in Export As and in Export for Screens' `settings.webp`, without a note on an unused option.
#[test]
fn webp_embeds_the_srgb_profile_unless_embed_icc_is_false() {
    let mut s = session(40.0, 30.0, 1);
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    let has_iccp = |file: &[u8]| file.windows(4).any(|w| w == b"ICCP");
    for lossless in [true, false] {
        let on = s.execute("document.export", &json!({"format": "webp", "lossless": lossless})).unwrap();
        assert!(has_iccp(&b64(&on)), "lossless {lossless}");
        let off = s.execute("document.export", &json!({"format": "webp", "lossless": lossless, "embedIcc": false})).unwrap();
        assert!(!has_iccp(&b64(&off)), "lossless {lossless}");
        assert_eq!(off["warnings"], json!([]), "lossless {lossless}: embedIcc is a WebP option");
    }
    let screens = |s: &mut Session, settings: Value| {
        let r = s.execute("document.exportForScreens", &json!({"formats": [{"format": "webp"}], "settings": settings})).unwrap();
        b64(&r["files"][0])
    };
    assert!(has_iccp(&screens(&mut s, json!({}))));
    assert!(!has_iccp(&screens(&mut s, json!({"webp": {"embedIcc": false}}))));
    let r = s.execute("document.formats", &json!({})).unwrap();
    let f = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "webp").unwrap();
    assert!(f["options"].get("embedIcc").is_some(), "webp lists embedIcc");
}

#[test]
fn formats_list_the_raster_options() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let opts = |id: &str| r["formats"].as_array().unwrap().iter().find(|f| f["id"] == id).unwrap()["options"].clone();
    for k in ["ppi", "scale", "width", "height", "background", "antiAlias", "interlaced"] {
        assert!(opts("png").get(k).is_some(), "png lists {k}");
    }
    assert_eq!(opts("png")["antiAlias"]["default"], "art");
    assert_eq!(opts("png")["ppi"]["default"], Value::Null);
    assert!(opts("jpg").get("quality").is_some() && opts("jpg").get("interlaced").is_none());
    assert!(opts("webp").get("antiAlias").is_some() && opts("svg").get("antiAlias").is_none());
}

#[test]
fn screens_rows_with_a_resolution_name_their_scale() {
    let mut s = session(40.0, 30.0, 1);
    let r = s.execute("document.exportForScreens", &json!({"formats": [{"format": "png", "ppi": 144}, {"format": "svg", "ppi": 144}]})).unwrap();
    assert_eq!((r["files"][0]["name"].as_str(), r["files"][1]["name"].as_str()), (Some("Artboard-1@2x.png"), Some("Artboard-1.svg")), "{r}");
    assert_eq!(rgba(&b64(&r["files"][0])).dimensions(), (80, 60));
}

#[test]
fn a_300_ppi_export_places_back_at_its_physical_size() {
    let mut s = session(72.0, 36.0, 1);
    let png = b64(&s.execute("document.export", &json!({"format": "png", "ppi": 300, "background": "white"})).unwrap());
    assert_eq!(rgba(&png).dimensions(), (300, 150));
    assert_eq!(super::ppi::resolution(&png), Some((300.0, 300.0)), "the place reader reads the writer's pHYs");
    let r = s.execute("file.place", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    assert!((r["width"].as_f64().unwrap() - 72.0).abs() < 1e-6 && (r["height"].as_f64().unwrap() - 36.0).abs() < 1e-6, "100%: {r}");
}

#[test]
fn the_document_background_is_the_default_export_background() {
    let mut s = session(40.0, 30.0, 1);
    s.execute("document.setup", &json!({"backgroundContents": "white"})).unwrap();
    let png = |s: &mut Session, p: Value| rgba(&b64(&s.execute("document.export", &p).unwrap()));
    assert_eq!(png(&mut s, json!({"format": "png"})).get_pixel(0, 0).0, [255, 255, 255, 255], "a white document exports opaque");
    assert_eq!(png(&mut s, json!({"format": "png", "background": "transparent"})).get_pixel(0, 0)[3], 0, "the option wins");
    assert_eq!(png(&mut s, json!({"format": "webp", "background": "black"})).get_pixel(0, 0).0, [0, 0, 0, 255]);
}

#[test]
fn an_image_opens_at_the_size_its_resolution_declares() {
    let mut s = session(72.0, 36.0, 1);
    let hi = b64(&s.execute("document.export", &json!({"format": "png", "ppi": 300, "background": "white"})).unwrap());
    let lo = b64(&s.execute("document.export", &json!({"format": "png", "background": "white"})).unwrap());
    let lo = super::ppi::with_png_resolution(&lo, (72.0, 72.0));
    for (png, w, h, what) in [(hi, 72.0, 36.0, "300 ppi: 300 x 150 px is 1 x 0.5 in"), (lo, 72.0, 36.0, "72 ppi: 1 px = 1 pt")] {
        s.execute("document.open", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
        let doc = &s.doc().unwrap().doc;
        let ab = doc.artboards[0].rect;
        assert!((ab.width() - w).abs() < 1e-6 && (ab.height() - h).abs() < 1e-6, "{what}: artboard {ab:?}");
        let art = doc.art_bounds().expect("the image");
        assert!((art.width() - w).abs() < 1e-6 && (art.height() - h).abs() < 1e-6, "{what}: the image fills it, {art:?}");
    }
}

#[test]
fn a_raster_export_says_nothing_of_images_another_thread_could_not_decode() {
    // While another thread keeps exporting a document whose image can't be decoded (two exports at
    // once, or the canvas drawing such a document), PNG exports of art with no image report
    // nothing, and every export on the other thread still reports its own image.
    use std::sync::atomic::{AtomicBool, Ordering};
    use vectorcraft_doc::{ImageBlob, ImageObject, Node, NodeKind};
    let mut broken = vectorcraft_doc::Document::new(40.0, 20.0);
    broken.images.insert("broken".into(), ImageBlob::new("image/png", b"\x89PNG\r\n\x1a\n".to_vec()));
    let im = ImageObject {
        key: "broken".into(),
        width: 2,
        height: 1,
        xf: craft_geom::Affine::scale(20.0),
        link: None,
        placement: Default::default(),
        pixels: None,
    };
    let (id, layer) = (broken.alloc_id(), broken.layers[0].id);
    broken.insert(Some(layer), 0, Node::new(id, NodeKind::Image(Box::new(im)))).unwrap();
    let mut s = session(400.0, 400.0, 1);
    s.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 360, "height": 360})).unwrap();
    let says_so = |w: &[Value]| w.iter().any(|w| w.as_str().is_some_and(|w| w.contains("couldn't be decoded")));
    let stop = AtomicBool::new(false);
    let (tx, rx) = std::sync::mpsc::channel();
    // Nothing in the scope panics, so the other thread is always told to stop.
    let (theirs, ours) = std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            let mut warned = vec![];
            while !stop.load(Ordering::Relaxed) {
                let w = encode_with_warnings(&broken, "png", &json!({})).map(|(_, w)| w.into_iter().map(Value::from).collect::<Vec<_>>());
                warned.push(w.is_ok_and(|w| says_so(&w)));
                let _ = tx.send(());
            }
            warned
        });
        let started = rx.recv_timeout(std::time::Duration::from_secs(60)).is_ok();
        let ours: Vec<Option<bool>> = (0..5)
            .map(|_| s.execute("document.export", &json!({"format": "png"})).ok().map(|r| says_so(r["warnings"].as_array().map_or(&[], |w| w))))
            .collect();
        stop.store(true, Ordering::Relaxed);
        (other.join().ok(), started.then_some(ours))
    });
    let theirs = theirs.expect("the other thread's exports");
    assert!(!theirs.is_empty() && theirs.iter().all(|w| *w), "the other thread's exports: {theirs:?}");
    assert_eq!(ours.expect("the other thread started"), vec![Some(false); 5], "exports with no image");
}

#[test]
fn a_raster_export_says_when_an_image_could_not_be_decoded() {
    // A PNG whose header reads but whose pixel data is cut short: the renderer can't decode it
    // and draws nothing, which the export must say.
    let mut s = session(72.0, 36.0, 1);
    crate::tests_menucmds::place_undecodable_png(&mut s);
    let r = s.execute("document.export", &json!({"format": "png", "background": "transparent"})).unwrap();
    let warnings = r["warnings"].as_array().cloned().unwrap_or_default();
    assert!(warnings.iter().any(|w| w.as_str().is_some_and(|w| w.contains("couldn't be decoded"))), "{r}");
}

#[test]
fn export_rect_writes_that_page_area_and_leaves_the_document_alone() {
    let mut s = session(200.0, 400.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 40, "width": 40, "height": 300})).unwrap();
    let boards = s.doc().unwrap().doc.artboards.len();
    let r = s.execute("document.export", &json!({"format": "png", "rect": [20, 40, 40, 300], "ppi": 72})).unwrap();
    let img = rgba(&b64(&r));
    assert_eq!((img.width(), img.height()), (40, 300));
    assert_eq!(img.get_pixel(20, 150).0[3], 255, "the strip is all art");
    assert_eq!(s.doc().unwrap().doc.artboards.len(), boards, "no helper artboard is left");
    // Twice the resolution, and a window that holds both art and empty page.
    let img = rgba(&b64(&s.execute("document.export", &json!({"format": "png", "rect": [0.0, 40.0, 40.0, 10.0], "scale": 2})).unwrap()));
    assert_eq!((img.width(), img.height()), (80, 20));
    assert_eq!((img.get_pixel(10, 10).0[3], img.get_pixel(60, 10).0[3]), (0, 255));
}

#[test]
fn export_rect_refuses_what_cannot_be_exported() {
    let mut s = session(200.0, 400.0, 1);
    s.execute("shape.rectangle", &json!({"x": 20, "y": 40, "width": 40, "height": 300})).unwrap();
    let bad = [
        json!({"format": "png", "rect": [0, 0, 0, 10]}),
        json!({"format": "png", "rect": [0, 0, -5, 10]}),
        json!({"format": "png", "rect": [0, 0, 10]}),
        json!({"format": "png", "rect": [0, 0, "a", 10]}),
        json!({"format": "png", "rect": "20,40,40,300"}),
        json!({"format": "png", "rect": [1e308, 0, 1e308, 10]}),
        json!({"format": "png", "rect": [0, 0, 100000, 100000]}),
        json!({"format": "png", "rect": [0, 0, 10, 10], "artboard": 0}),
        json!({"format": "png", "rect": [0, 0, 10, 10], "useArtboards": true}),
        json!({"format": "svg", "rect": [0, 0, 10, 10]}),
    ];
    for p in bad {
        assert!(s.execute("document.export", &p).is_err(), "{p}");
    }
}

#[test]
fn width_or_height_sets_the_pixel_size_of_a_raster_export() {
    let mut s = session(200.0, 100.0, 1);
    let size = |s: &mut Session, p: Value| rgba(&b64(&s.execute("document.export", &p).unwrap())).dimensions();
    assert_eq!(size(&mut s, json!({"format": "png", "width": 512})), (512, 256));
    assert_eq!(size(&mut s, json!({"format": "png", "height": 128})), (256, 128));
    assert_eq!(size(&mut s, json!({"format": "png", "width": 512, "height": 50})), (512, 256), "width wins over height");
    assert_eq!(size(&mut s, json!({"format": "png", "width": 512, "scale": 4, "ppi": 300})), (512, 256), "width wins over scale and ppi");
    assert_eq!(size(&mut s, json!({"format": "png", "height": 50, "ppi": 300})), (100, 50), "height wins over ppi");
    assert_eq!(size(&mut s, json!({"format": "webp", "width": 400, "height": null})), (400, 200), "a null height is no height");
    assert_eq!(size(&mut s, json!({"format": "png", "width": 1})), (2, 1), "the scale stays at 0.01 pixels per point or more");
}

#[test]
fn raster_pixel_size_clamping_reports_the_requested_and_written_size() {
    for (points, axis, requested, written, limit, direction) in [
        ((16.0, 8.0), "width", 1920, 1024, "more than 64", "wide"),
        ((16.0, 8.0), "height", 1920, 512, "more than 64", "high"),
        ((200.0, 100.0), "width", 1, 2, "less than 0.01", "wide"),
        ((100.0, 200.0), "height", 1, 2, "less than 0.01", "high"),
    ] {
        let mut s = session(points.0, points.1, 1);
        s.paint.stroke = vectorcraft_color::Paint::None;
        s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": points.0, "height": points.1})).unwrap();
        for extra in [json!({}), json!({"rect": [0, 0, points.0, points.1]}), json!({"useArtboards": false})] {
            let mut p = json!({"format": "png"});
            p[axis] = json!(requested);
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let r = s.execute("document.export", &p).unwrap();
            let size = rgba(&b64(&r)).dimensions();
            assert_eq!(if axis == "width" { size.0 } else { size.1 }, written, "{p}");
            let note = format!("{axis} {requested} px needs {limit} pixels per point: artboard 1 was written {written} px {direction}");
            assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str() == Some(note.as_str())), "{p}: {r}");
        }
    }
}

#[test]
fn a_ppi_or_scale_over_the_limit_reports_the_written_size() {
    let mut s = session(8.0, 4.0, 1);
    s.paint.stroke = vectorcraft_color::Paint::None;
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 8, "height": 4})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    for command in ["document.export", "document.serialize", "document.exportSelection"] {
        for (extra, key, requested) in
            [(json!({"ppi": 10000}), "ppi", 10000), (json!({"scale": 100}), "scale", 100), (json!({"ppi": 10000, "scale": 1}), "ppi", 10000)]
        {
            let mut p = json!({"format": "png"});
            p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            let r = s.execute(command, &p).unwrap();
            assert_eq!(rgba(&b64(&r)).dimensions(), (512, 256), "{command} {p}");
            let note = format!("{key} {requested} needs more than 64 pixels per point: artboard 1 was written 512 × 256 px");
            assert!(r["warnings"].as_array().unwrap().iter().any(|w| w.as_str() == Some(note.as_str())), "{command} {p}: {r}");
        }
    }
    // At the limit, or when `width` wins over them, nothing is said about `ppi` or `scale`.
    for p in [json!({"format": "png", "scale": 64}), json!({"format": "png", "ppi": 4608}), json!({"format": "png", "width": 16, "ppi": 10000})] {
        let r = s.execute("document.export", &p).unwrap();
        assert!(!r["warnings"].as_array().unwrap().iter().any(|w| w.as_str().is_some_and(|w| w.contains("pixels per point"))), "{p}: {r}");
    }
}

#[test]
fn a_width_or_height_that_is_not_a_positive_number_is_refused() {
    let mut s = session(200.0, 100.0, 1);
    for (p, msg) in [
        (json!({"width": 0}), "width must be a positive number, not 0"),
        (json!({"width": -1}), "width must be a positive number, not -1"),
        (json!({"height": -2.5}), "height must be a positive number, not -2.5"),
        (json!({"width": -1, "height": 100}), "width must be a positive number, not -1"),
    ] {
        let mut p = p.clone();
        p["format"] = json!("png");
        let e = s.execute("document.export", &p).unwrap_err().to_string();
        assert!(e.contains(msg), "{p}: {e}");
    }
}

#[test]
fn each_artboard_file_gets_its_own_scale_for_a_width() {
    let mut s = session(200.0, 100.0, 1);
    s.execute("artboard.new", &json!({"x": 300, "y": 0, "width": 100, "height": 400})).unwrap();
    let r = s.execute("document.export", &json!({"format": "png", "useArtboards": true, "width": 512})).unwrap();
    let sizes: Vec<(u32, u32)> = r["files"].as_array().unwrap().iter().map(|f| rgba(&b64(f)).dimensions()).collect();
    assert_eq!(sizes, [(512, 256), (512, 2048)], "{r}");
}

#[test]
fn a_file_sized_by_width_stores_the_resolution_that_results() {
    let mut s = session(200.0, 100.0, 1);
    // 512 px over 200 pt is 2.56 pixels per point: 184.32 ppi.
    for format in ["jpg", "png"] {
        let file = b64(&s.execute("document.export", &json!({"format": format, "width": 512})).unwrap());
        let (x, y) = super::ppi::resolution(&file).unwrap();
        assert!((x - 184.32).abs() < 0.6 && (y - 184.32).abs() < 0.6, "{format}: {x} × {y}");
    }
}

#[test]
fn export_for_screens_rows_keep_their_own_size() {
    let mut s = session(200.0, 100.0, 1);
    let r = s
        .execute(
            "document.exportForScreens",
            &json!({"formats": [{"format": "png", "scale": "512w"}], "settings": {"png": {"height": 10, "width": 30}}}),
        )
        .unwrap();
    assert_eq!(rgba(&b64(&r["files"][0])).dimensions(), (512, 256), "{r}");
}

/// File › Open's raster path reads images through craft-image-codecs (#778) as it read them with
/// the image crate: each format the image crate decoded for it (BMP, TGA, TIFF at 8 and 16 bits,
/// gray and color, with and without alpha; a PNG, JPEG, GIF and WebP stored as they are) gives
/// the same size, sample depth and pixels.
#[test]
fn opened_rasters_are_the_pixels_the_image_crate_read() {
    use image::{DynamicImage as D, ImageFormat as F};
    let rgba = image::RgbaImage::from_fn(11, 6, |x, y| image::Rgba([(x * 23) as u8, (y * 41) as u8, ((x ^ y) * 13) as u8, 255 - (x * y * 3) as u8]));
    let deep = image::ImageBuffer::<image::Rgba<u16>, _>::from_fn(11, 6, |x, y| {
        image::Rgba([(x * 5_003) as u16, (y * 9_011) as u16, 77, 65_535 - (x * y) as u16])
    });
    let images = [
        D::ImageRgba8(rgba.clone()),
        D::ImageRgb8(D::ImageRgba8(rgba.clone()).to_rgb8()),
        D::ImageLuma8(D::ImageRgba8(rgba.clone()).to_luma8()),
        D::ImageLumaA8(D::ImageRgba8(rgba).to_luma_alpha8()),
        D::ImageRgba16(deep.clone()),
        D::ImageRgb16(D::ImageRgba16(deep.clone()).to_rgb16()),
        D::ImageLuma16(D::ImageRgba16(deep).to_luma16()),
    ];
    let mut checked = 0;
    for img in &images {
        for f in [F::Bmp, F::Tga, F::Tiff, F::Png, F::Jpeg, F::Gif, F::WebP] {
            let mut bytes = Vec::new();
            if img.write_to(&mut std::io::Cursor::new(&mut bytes), f).is_err() {
                continue;
            }
            let what = format!("{f:?} {:?}", img.color());
            let mut want = image::load_from_memory_with_format(&bytes, f).unwrap();
            let opened = super::load::raster_image(&bytes).unwrap_or_else(|e| panic!("{what}: {e}"));
            assert_eq!((opened.width, opened.height), (want.width(), want.height()), "{what}");
            if opened.blob.mime != "image/png" {
                // Stored as they are: the file's own bytes.
                assert_eq!(opened.blob.bytes.as_slice(), bytes.as_slice(), "{what}");
                checked += 1;
                continue;
            }
            if f == F::Tga {
                let mut px = want.to_rgba8();
                super::tgaread::fix_alpha(&bytes, &mut px);
                want = D::ImageRgba8(px);
            }
            let got = image::load_from_memory_with_format(&opened.blob.bytes, F::Png).unwrap();
            let deep_samples = |c: image::ColorType| c.bytes_per_pixel() > c.channel_count();
            assert_eq!(deep_samples(got.color()), deep_samples(want.color()), "{what}: {:?} {:?}", got.color(), want.color());
            assert_eq!(got.to_rgba16().as_raw(), want.to_rgba16().as_raw(), "{what}");
            checked += 1;
        }
    }
    assert!(checked >= 25, "{checked}");
}
