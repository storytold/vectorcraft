//! SVG Options through the engine: every option changes the output, artboards write one file
//! each, junk is rejected, and Save writes SVG with remembered options.

use serde_json::{Value, json};

use super::*;

include!("../../../../engine/src/tests/support/cmd/fileio/tests_svg.rs");

fn session(artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": artboards})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10.123456, "y": 10, "width": 50, "height": 40})).unwrap();
    s
}

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-svgopts-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

/// A session whose document holds one embedded 2×2 PNG.
pub(super) fn image_session() -> Session {
    let mut png = Vec::new();
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(2, 2, image::Rgba([10, 200, 30, 255]))).into();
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
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "dot.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s
}

#[test]
fn every_option_changes_the_output() {
    let mut s = session(1);
    let plain = svg(&mut s, json!({}));
    assert!(plain.contains("fill=\"#") && plain.contains(" width=\"200\"") && plain.contains("id=\"Layer_1\""), "{plain}");
    let changed = |s: &mut Session, p: Value, check: &dyn Fn(&str) -> bool| {
        let out = svg(s, p.clone());
        assert_ne!(out, plain, "{p} changed nothing");
        assert!(check(&out), "{p}:\n{out}");
    };
    changed(&mut s, json!({"styling": "style"}), &|o| o.contains("style=\"fill:#"));
    changed(&mut s, json!({"styling": "entities"}), &|o| o.contains("<!ENTITY st1 ") && o.contains("style=\"&st1;\""));
    changed(&mut s, json!({"svg": {"styling": "css"}}), &|o| o.contains("<style>") && o.contains("class=\"cls-1\""));
    changed(&mut s, json!({"objectIds": "minimal"}), &|o| !o.contains(" id=\""));
    changed(&mut s, json!({"objectIds": "unique"}), &|o| o.contains(" id=\"u") && o.contains("-Layer_1\""));
    changed(&mut s, json!({"decimals": 1}), &|o| o.contains("x=\"10.1\"") && !o.contains("10.123"));
    changed(&mut s, json!({"decimals": 6}), &|o| o.contains("10.123456"));
    changed(&mut s, json!({"minify": true}), &|o| !o.trim_end().contains('\n') && !o.contains("<?xml"));
    changed(&mut s, json!({"responsive": true}), &|o| !o.contains(" width=\"200\"") && o.contains("viewBox=\"0 0 200 100\""));
    changed(&mut s, json!({"useArtboards": false}), &|o| !o.contains("viewBox=\"0 0 200 100\""));
    changed(&mut s, json!({"metadata": true}), &|o| o.contains("<metadata>") && o.contains("<dc:format>image/svg+xml</dc:format>"));
    changed(&mut s, json!({"preserveEditing": true}), &|o| o.contains(vectorcraft_svg::EDITING_NS));
    s.execute("text.create", &json!({"x": 20, "y": 80, "text": "Hi"})).unwrap();
    let with_text = svg(&mut s, json!({}));
    assert!(with_text.contains("<text"));
    assert!(!svg(&mut s, json!({"outlineText": true})).contains("<text"), "Fonts → outlines");
    // The nested object wins over the top level.
    assert!(svg(&mut s, json!({"styling": "style", "svg": {"styling": "css"}})).contains("<style>"));

    let mut s = image_session();
    assert!(svg(&mut s, json!({})).contains("href=\"data:image/png;base64,"));
    let r = s.execute("document.serialize", &json!({"format": "svg", "images": "link"})).unwrap();
    let name = r["linked"][0]["name"].as_str().unwrap().to_string();
    assert!(name.ends_with(".png") && r["text"].as_str().unwrap().contains(&format!("href=\"{name}\"")), "{r}");
}

/// The image that SVG export makes of a pixel effect in a CMYK document is a PNG with its own
/// transparency: opaque in the middle of the art, clear beside it and fading at its edge.
#[test]
fn a_pixel_effect_of_a_cmyk_document_is_one_png() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "colorMode": "cmyk"})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 50, "height": 40})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}, "ids": [id]})).unwrap();
    let out = svg(&mut s, json!({}));
    assert!(out.matches("data:image/png;base64,").count() == 1 && !out.contains("<mask"), "{out}");
    let data = out.split_once("data:image/png;base64,").unwrap().1.split_once('"').unwrap().0;
    let png = vectorcraft_format::base64_decode(data).unwrap();
    let pixels = image::load_from_memory_with_format(&png, image::ImageFormat::Png).unwrap().to_rgba8();
    let (width, height) = pixels.dimensions();
    let alpha = |x: u32, y: u32| pixels.get_pixel(x, y).0[3];
    assert_eq!((alpha(width / 2, height / 2), alpha(0, 0), alpha(width - 1, height - 1)), (255, 0, 0), "{width} × {height}");
    assert!(pixels.pixels().any(|p| (64..=192).contains(&p.0[3])), "the edge fades");
}

#[test]
fn junk_options_are_rejected() {
    let mut s = session(1);
    for p in [
        json!({"styling": "fancy"}),
        json!({"objectIds": true}),
        json!({"decimals": 0}),
        json!({"decimals": 8}),
        json!({"svg": {"bogus": 1}}),
        json!({"svg": "css"}),
        json!({"images": "inline"}),
        json!({"useArtboards": "yes"}),
        json!({"units": "furlong"}),
        json!({"units": 7}),
        json!({"units": null}),
        json!({"svg": {"units": null}}),
    ] {
        let mut q = p.clone();
        q["format"] = json!("svg");
        assert!(s.execute("document.export", &q).is_err(), "{p} was accepted");
    }
    // Other formats ignore the SVG options.
    assert!(s.execute("document.export", &json!({"format": "png", "styling": "fancy"})).is_ok());
}

/// #4462: width and height carry the chosen unit (the document is 200 × 100 pt, the viewBox stays
/// in points), px is today's bare numbers, and Responsive leaves the size out whatever the unit.
#[test]
fn svg_export_writes_width_height_with_the_requested_unit() {
    let mut s = session(1);
    let plain = svg(&mut s, json!({}));
    assert!(plain.contains(" width=\"200\" height=\"100\" viewBox=\"0 0 200 100\""), "{plain}");
    assert_eq!(svg(&mut s, json!({"units": "px"})), plain, "px keeps bare point coordinates");
    for unit in ["mm", "cm", "in", "pt"] {
        for decimals in [1, 3] {
            for p in [json!({"units": unit, "decimals": decimals}), json!({"svg": {"units": unit, "decimals": decimals}})] {
                let out = svg(&mut s, p);
                assert!(out.contains(&format!("{unit}\"")) && out.contains("viewBox=\"0 0 200 100\""), "{unit}:\n{out}");
                let back = vectorcraft_svg::import(&out).unwrap();
                let rect = back.artboards[0].rect;
                assert!((rect.width() - 200.0).abs() < 0.001 && (rect.height() - 100.0).abs() < 0.001, "{unit}: {rect:?}\n{out}");
            }
        }
    }
    let out = svg(&mut s, json!({"units": "mm", "responsive": true}));
    assert!(!out.contains("mm\"") && !out.contains("height=\"100\" viewBox") && out.contains("viewBox=\"0 0 200 100\""), "{out}");
    assert!(svg(&mut s, json!({"units": "mm", "decimals": 1})).contains("x=\"10.1\""), "coordinate precision is unchanged");
    // Omitted units retain main's document-unit save behavior, including serialized defaults.
    s.execute("document.setUnits", &json!({"units": "millimeters"})).unwrap();
    let defaults = serde_json::to_value(vectorcraft_svg::ExportOptions::default()).unwrap();
    assert!(svg(&mut s, json!({"svg": defaults})).contains("mm\""));
    for p in [json!({"units": "px"}), json!({"svg": {"units": "px"}})] {
        assert_eq!(svg(&mut s, p), plain, "explicit pixels override physical document units");
    }
    assert_eq!(svg(&mut s, json!({"units": "mm", "svg": {"units": "px"}})), plain, "nested units override flat units");
    assert_eq!(svg(&mut s, json!({"units": null, "svg": {"units": "px"}})), plain, "nested units override flat null");
}

#[test]
fn several_artboards_write_one_file_each() {
    let mut s = session(3);
    s.execute("artboard.setProps", &json!({"index": 0, "name": "Cover"})).unwrap();
    let dir = tmp_dir("boards");
    let path = dir.join("art.svg").to_string_lossy().to_string();
    let r = s.execute("document.export", &json!({"path": path, "range": "all"})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    let names: Vec<&str> = files.iter().map(|f| f.rsplit(['/', '\\']).next().unwrap()).collect();
    assert_eq!(names, ["art-Cover.svg", "art-Artboard-2.svg", "art-Artboard-3.svg"]);
    for f in &files {
        assert!(std::fs::read_to_string(f).unwrap().contains("viewBox=\"0 0 200 100\""), "{f}");
    }
    let r = s.execute("document.export", &json!({"format": "svg", "svg": {"range": "2-3"}})).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 2, "{r}");
    let r = s.execute("document.serialize", &json!({"format": "svg", "range": "all"})).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 3);
    assert!(r["files"][2]["text"].as_str().unwrap().starts_with("<?xml"));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn save_check_identifies_generated_images_left_untouched() {
    let mut s = image_session();
    let dir = tmp_dir("save-linked-check");
    let path = dir.join("pic.svg").to_string_lossy().into_owned();
    let params = json!({"path": path, "images": "link"});
    let saved = s.execute("file.saveCopy", &params).unwrap();
    let linked = saved["linked"][0].as_str().unwrap();
    let plan = save_plan(&s, SaveMode::Copy, &params).unwrap();
    let job = save_job(&mut s, plan).unwrap();

    let check = |expected_untouched: &[usize]| {
        let reply = job
            .write_unless_with_content_names(
                |paths, content_named, untouched| {
                    assert_eq!(paths, &[path.as_str(), linked]);
                    assert_eq!(&paths[content_named], &[linked]);
                    assert_eq!(untouched, expected_untouched);
                    Some(json!("checked"))
                },
                |_, _| panic!("the check stops the save"),
            )
            .unwrap();
        assert_eq!(reply, json!("checked"));
    };

    check(&[1]);
    let mut changed = std::fs::read(linked).unwrap();
    changed[0] ^= 1;
    std::fs::write(linked, changed).unwrap();
    check(&[]);
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn linked_images_are_written_next_to_the_svg() {
    let mut s = image_session();
    let dir = tmp_dir("linked");
    let path = dir.join("pic.svg").to_string_lossy().to_string();
    let r = s.execute("document.export", &json!({"path": path, "images": "link"})).unwrap();
    let linked = r["linked"][0].as_str().unwrap();
    assert!(
        craft_image_codecs::decode(&std::fs::read(linked).unwrap())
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
            .is_ok(),
        "{linked}"
    );
    let text = std::fs::read_to_string(&path).unwrap();
    let name = std::path::Path::new(linked).file_name().unwrap().to_string_lossy().to_string();
    assert!(text.contains(&format!("href=\"{name}\"")), "{text}");
    assert!(s.execute("document.exportSelection", &json!({"format": "svg", "images": "link"})).is_err(), "nowhere to put the images");
    let _ = std::fs::remove_dir_all(dir);
}

/// Radial Blur is an image in an SVG, made for every artboard. One that lacks a damaged image gives
/// the note raster exports give, once, only in a file that shows it. A blur that SVG draws itself
/// keeps the damaged image as it is stored and gives no note.
#[test]
fn svg_notes_an_image_missing_from_an_effect_made_into_an_image() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(2);
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let live = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 26, 13);
    let blur = json!({"effect": "blur.gaussian", "params": {"radius": 2}});
    super::tests_pdf::image_in_effect(&mut s, live, (boards[0].x0 + 100.0, boards[0].y0 + 20.0), &blur);
    let made = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 30, 15);
    let radial = json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
    super::tests_pdf::image_in_effect(&mut s, made, (boards[1].x0 + 80.0, boards[1].y0 + 30.0), &radial);
    let dir = tmp_dir("lost-in-effect");
    let path = dir.join("pic.svg").to_string_lossy().to_string();
    for (pick, count) in [
        (json!({"artboard": 0}), 0),
        (json!({"artboard": 1}), 1),
        (json!({"artboard": 0, "images": "link"}), 0),
        (json!({"artboard": 1, "images": "link"}), 1),
        (json!({"useArtboards": false}), 1),
    ] {
        let mut p = pick;
        p["path"] = json!(path);
        let r = s.execute("document.export", &p).unwrap_or_else(|e| panic!("{p}: {e}"));
        assert_eq!(r["warnings"].as_array().unwrap().iter().filter(|w| *w == NOTE).count(), count, "{p}: {}", r["warnings"]);
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// Radial Blur over an image whose pixels the document doesn't hold gives the note once, only in a
/// file that shows it.
#[test]
fn svg_notes_an_image_without_pixels_in_an_effect_made_into_an_image() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(2);
    let board = s.doc().unwrap().doc.artboards[1].rect;
    let missing = crate::tests_menucmds::place_png_sized(&mut s, 30, 15);
    let radial = json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
    super::tests_pdf::image_in_effect(&mut s, missing, (board.x0 + 80.0, board.y0 + 30.0), &radial);
    let notes = |s: &mut Session, p: &Value| {
        let r = s.execute("document.export", p).unwrap_or_else(|e| panic!("{p}: {e}"));
        r["warnings"].as_array().unwrap().iter().filter(|w| *w == NOTE).count()
    };
    let files = [(json!({"format": "svg", "artboard": 0}), 0), (json!({"format": "svg", "artboard": 1}), 1)];
    for (p, _) in &files {
        assert_eq!(notes(&mut s, p), 0, "{p} with the pixels");
    }
    crate::tests_menucmds::drop_pixels(&mut s, missing);
    for (p, count) in &files {
        assert_eq!(notes(&mut s, p), *count, "{p} without the pixels");
    }
}

/// The room around an effect's image holds only the background, whether the image in the effect
/// decodes or not. A file that shows nothing but that room holds the effect's image and gives no
/// note. Moved over the artboard, the same art gives one.
#[test]
fn an_effect_whose_padding_alone_reaches_the_artboard_gives_no_missing_image_note() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(1);
    let board = s.doc().unwrap().doc.artboards[0].rect;
    s.execute("document.rasterEffectsSettings", &json!({"resolution": 72, "background": "white", "clippingMask": false, "addAround": 20})).unwrap();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 30, 15);
    let radial = json!({"effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
    let group = super::tests_pdf::image_in_effect(&mut s, cut, (board.x1 + 12.0, board.y0 + 30.0), &radial);
    let dir = tmp_dir("padding-only");
    for (dx, count) in [(0.0, 0), (-30.0, 1)] {
        s.execute("object.move", &json!({"ids": [group], "dx": dx, "dy": 0.0})).unwrap();
        for format in ["svg", "emf"] {
            let path = dir.join(format!("pic.{format}"));
            let r = s.execute("document.export", &json!({"artboard": 0, "path": path.to_string_lossy()})).unwrap();
            let notes = r["warnings"].as_array().unwrap().iter().filter(|w| *w == NOTE).count();
            assert_eq!(notes, count, "{format} moved by {dx}: {}", r["warnings"]);
        }
        assert!(std::fs::read_to_string(dir.join("pic.svg")).unwrap().contains("<image"), "the effect's image, moved by {dx}");
        let emf = super::tests_metafile::emf_kinds(&std::fs::read(dir.join("pic.emf")).unwrap());
        assert!(emf.iter().any(|k| matches!(k, 81 | 114)), "the effect's image in the EMF, moved by {dx}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn preserve_editing_reopens_the_native_document() {
    let mut s = session(2);
    s.execute("artboard.setProps", &json!({"index": 1, "name": "Back"})).unwrap();
    let text = svg(&mut s, json!({"preserveEditing": true}));
    let r = s.execute("document.open", &json!({"name": "both.svg", "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())})).unwrap();
    assert_eq!(r["format"], "svg");
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.artboards.len(), 2, "both artboards came back");
    assert_eq!(doc.artboards[1].name, "Back");
    assert_eq!(doc.title, "both.svg");
    // Without it the SVG is imported (one artboard).
    let text = svg(&mut s, json!({}));
    s.execute("document.open", &json!({"name": "plain.svg", "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 1);
}

#[test]
fn saving_several_artboards_as_plain_svg_warns_they_are_lost() {
    let artboards = |r: &Value| r["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("artboards")).count();
    let mut s = session(3);
    let r = s.execute("document.save", &json!({"format": "svg"})).unwrap();
    assert_eq!(artboards(&r), 1, "{r}");
    // First: the status bar shows only the first warning.
    assert!(r["warnings"][0].as_str().unwrap().contains("1 of the document's 3 artboards"), "{r}");
    assert_eq!(artboards(&s.execute("file.saveAs", &json!({"format": "svgz"})).unwrap()), 1);
    // Preserve Editing keeps them all (they reopen); a single artboard loses none.
    for p in [json!({"format": "svg", "preserveEditing": true}), json!({"format": "svg", "svg": {"preserveEditing": true}})] {
        let r = s.execute("document.save", &p).unwrap();
        assert_eq!(artboards(&r), 0, "{p}: {r}");
    }
    assert_eq!(artboards(&session(1).execute("document.save", &json!({"format": "svg"})).unwrap()), 0);
}

/// #3867: a Preserve Editing SVG opened from disk and saved with plain Save keeps the full
/// document (every artboard), not just the artwork of the first.
#[test]
fn reopened_preserve_editing_svg_saves_as_the_full_document() {
    let dir = tmp_dir("reopen");
    let path = dir.join("keep.svg").to_string_lossy().to_string();
    session(3).execute("document.save", &json!({"path": path, "svg": {"preserveEditing": true}})).unwrap();
    let mut s = Session::new();
    s.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(s.doc().unwrap().doc.artboards.len(), 3);
    s.execute("document.save", &json!({})).unwrap();
    let mut t = Session::new();
    let r = t.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert_eq!(t.doc().unwrap().doc.artboards.len(), 3, "every artboard survives open and Save");
    let _ = std::fs::remove_dir_all(dir);
}

/// #3869: small capitals, superscript and subscript, and tab leaders, which SVG text can't draw,
/// are written as outlines (as vertical type and ruby are) rather than as plain text at full size;
/// type without them stays text.
#[test]
fn type_svg_text_cant_draw_is_written_as_outlines() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 500, "height": 200})).unwrap();
    s.execute("text.create", &json!({"x": 50, "y": 100, "text": "Small caps x2 H2O", "size": 30})).unwrap();
    let plain = svg(&mut s, json!({}));
    assert!(plain.contains("<text"), "plain type stays text: {plain}");
    for style in [json!({"smallCaps": true}), json!({"position": "superscript"}), json!({"position": "subscript"})] {
        let mut t = Session::new();
        t.execute("file.new", &json!({"width": 500, "height": 200})).unwrap();
        let id = t.execute("text.create", &json!({"x": 50, "y": 100, "text": "Small caps x2 H2O", "size": 30})).unwrap()["id"].clone();
        let mut p = style.clone();
        p["id"] = id;
        p["start"] = json!(0);
        p["end"] = json!(5);
        t.execute("text.setRangeStyle", &p).unwrap();
        let out = svg(&mut t, json!({}));
        assert!(!out.contains("<text") && out.contains("<path"), "{style}: {out}");
    }
}

#[test]
fn save_writes_svg_and_remembers_its_options() {
    let mut s = session(1);
    let dir = tmp_dir("save");
    let path = dir.join("doc.svg").to_string_lossy().to_string();
    let r = s.execute("document.save", &json!({"path": path, "svg": {"styling": "css", "decimals": 2}})).unwrap();
    assert_eq!(r["path"], json!(path));
    assert!(std::fs::read_to_string(&path).unwrap().contains("<style>"));
    let st = s.doc().unwrap();
    assert_eq!(st.path.as_deref(), Some(path.as_str()));
    assert!(!st.is_dirty());
    s.execute("shape.ellipse", &json!({"x": 100, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("<style>") && vectorcraft_testkit::svg_shapes(&text) == 2, "Save reuses the options: {text}");
    assert!(s.execute("document.save", &json!({"path": dir.join("x.png").to_string_lossy()})).is_err(), "PNG is an export");
    // A native save switches back.
    let native = dir.join("doc.vectorcraft").to_string_lossy().to_string();
    s.execute("document.save", &json!({"path": native})).unwrap();
    assert!(vectorcraft_format::sniff(&std::fs::read(&native).unwrap()));
    assert_eq!(
        Value::Object(s.doc().unwrap().save_options.clone()),
        json!({"pdfCompatible":true, "preview": true}),
        "a native save retains its PDF and preview choices without SVG options"
    );
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn formats_list_the_svg_options_with_their_defaults() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let svg = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "svg").unwrap();
    let defaults = serde_json::to_value(vectorcraft_svg::ExportOptions::default()).unwrap();
    for (k, v) in defaults.as_object().unwrap() {
        assert_eq!(&svg["options"][k]["default"], v, "{k}");
    }
    for k in ["useArtboards", "range", "svg"] {
        assert!(svg["options"].get(k).is_some(), "{k}");
    }
}

#[test]
fn fewer_tspans_reaches_the_writer() {
    let mut s = Session::new();
    let src = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><text x="10" y="40" font-size="12">plain <tspan fill="#ff0000">red</tspan> plain</text></svg>"##;
    s.execute("document.open", &json!({"name": "two-runs.svg", "dataBase64": vectorcraft_format::base64_encode(src.as_bytes())})).unwrap();
    let placed = |svg: &str| svg.matches("<tspan x=").count();
    assert_eq!(placed(&svg(&mut s, json!({}))), 3, "a tspan per style run");
    assert_eq!(placed(&svg(&mut s, json!({"fewerTspans": true}))), 1, "a tspan per line");
}

/// Gunzip SVGZ bytes.
fn gunzip(bytes: &[u8]) -> String {
    assert!(vectorcraft_svg::is_svgz(bytes), "gzip magic");
    vectorcraft_svg::text_of(bytes).unwrap().into_owned()
}

#[test]
fn svgz_is_the_svg_export_gzipped() {
    let mut s = session(2);
    let opts = json!({"styling": "css", "range": "2"});
    let mut p = opts.clone();
    p["format"] = json!("svgz");
    let svgz = vectorcraft_format::base64_decode(s.execute("document.serialize", &p).unwrap()["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(gunzip(&svgz), svg(&mut s, opts));
    // The format comes from the extension too, and Save writes it.
    let dir = tmp_dir("svgz");
    let path = dir.join("art.svgz").to_string_lossy().to_string();
    s.execute("document.export", &json!({"path": path, "range": "all"})).unwrap();
    assert!(gunzip(&std::fs::read(dir.join("art-Artboard-1.svgz")).unwrap()).contains("<svg"));
    let saved = dir.join("saved.svgz").to_string_lossy().to_string();
    s.execute("document.save", &json!({"path": saved, "svg": {}})).unwrap();
    assert!(gunzip(&std::fs::read(&saved).unwrap()).contains("<svg"));
    assert_eq!(s.doc().unwrap().path.as_deref(), Some(saved.as_str()));
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn svgz_opens_and_pastes_like_svg() {
    let mut s = session(1);
    s.execute("shape.ellipse", &json!({"x": 100, "y": 20, "width": 40, "height": 30})).unwrap();
    let text = svg(&mut s, json!({}));
    let open = |s: &mut Session, name: &str, bytes: &[u8]| {
        s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap();
        let mut doc = (*s.doc().unwrap().doc).clone();
        doc.title.clear();
        vectorcraft_format::save(&doc, false)
    };
    let plain = open(&mut s, "a.svg", text.as_bytes());
    // Detected by the magic bytes whatever the name says.
    assert_eq!(open(&mut s, "a.svg", &vectorcraft_svg::compress(&text)), plain);
    assert_eq!(open(&mut s, "a.svgz", &vectorcraft_svg::compress(&text)), plain);
    let r = s.execute("clipboard.importSvg", &json!({"dataBase64": vectorcraft_format::base64_encode(&vectorcraft_svg::compress(&text))})).unwrap();
    assert_eq!(r["count"], 2);
    assert!(s.execute("document.open", &json!({"name": "bad.svgz", "dataBase64": vectorcraft_format::base64_encode(&[0x1f, 0x8b, 1, 2])})).is_err());
}

#[test]
fn svg_darkness_preserves_source_model_and_gradient_appearance() {
    use craft_geom::Rect;
    use vectorcraft_color::{Color, Gradient, GradientKind, GradientPaint, GradientStop, Paint};
    use vectorcraft_doc::{ColorMode, Effect};
    for kind in ["rgb", "cmykSource", "gradient", "cmykDocument"] {
        let mut s = session(1);
        s.edit("paint source", |d, _| {
            if kind == "cmykDocument" {
                d.color_mode = ColorMode::Cmyk;
            }
            let id = d.layers[0].children().unwrap()[0].id;
            let n = d.node_mut(id).unwrap();
            n.appearance.fill_mut().unwrap().paint = match kind {
                "cmykSource" => Paint::solid(Color::cmyk(0.15, 0.3, 0.4, 0.2)),
                "gradient" => Paint::Gradient(Box::new(GradientPaint::new(Gradient::new(
                    GradientKind::Linear,
                    vec![GradientStop::new(0.0, Color::BLACK), GradientStop::new(1.0, Color::rgb(0.8, 0.4, 0.2))],
                )))),
                _ => Paint::solid(Color::rgb(0.8, 0.4, 0.2)),
            };
            n.appearance.items.retain(|i| i.is_fill());
            n.appearance.effects = vec![Effect {
                id: "stylize.dropShadow".into(),
                visible: true,
                params: json!({"shade":"darkness","darkness":25,"x":60,"y":0,"blur":0,"opacity":100,"mode":"normal"}),
            }];
            Ok(())
        })
        .unwrap();
        let native = s.doc().unwrap().doc.clone();
        let text = svg(&mut s, json!({}));
        if kind == "rgb" {
            assert!(text.contains("feComponentTransfer") && !text.contains("<image"));
        } else {
            assert!(text.contains("<image"), "{kind}: the shadow must preserve rendered appearance");
        }
        let back = vectorcraft_svg::import(&text).unwrap();
        let region = Rect::new(0.0, 0.0, 200.0, 100.0);
        let expected = vectorcraft_render::Renderer::new().render_region(&native, region, 1.0, true);
        let actual = vectorcraft_render::Renderer::new().render_region(&back, region, 1.0, true);
        for x in 80..115 {
            let (a, b) = (actual.pixel(x, 30), expected.pixel(x, 30));
            let diffs: Vec<u8> = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).collect();
            assert_eq!(diffs.len(), 4, "{kind} at {x}: {a:?} vs {b:?}");
            assert!(diffs.iter().all(|&d| d <= 8), "{kind} at {x}: {a:?} vs {b:?}");
        }
    }
}

#[test]
fn svg_darkness_uses_rendered_shadow_in_non_srgb_working_space() {
    // Color settings are process-wide: exercise this profile in a separate test process.
    if !crate::tests::in_own_process("cmd::fileio::tests_svg::svg_darkness_uses_rendered_shadow_in_non_srgb_working_space") {
        return;
    }
    use vectorcraft_color::{Color, Paint, cms};
    let settings = cms::ColorSettings { rgb: cms::WIDE_GAMUT_RGB.into(), ..Default::default() };
    cms::set_active(&settings).unwrap();
    assert!(!cms::active().rgb_is_srgb());
    let mut s = session(1);
    s.edit("RGB source", |d, _| {
        let id = d.layers[0].children().unwrap()[0].id;
        let n = d.node_mut(id).unwrap();
        n.appearance.fill_mut().unwrap().paint = Paint::solid(Color::rgb(0.8, 0.4, 0.2));
        n.appearance.items.retain(|i| i.is_fill());
        n.appearance.effects = vec![vectorcraft_doc::Effect {
            id: "stylize.dropShadow".into(),
            visible: true,
            params: json!({"shade":"darkness","darkness":25,"x":60,"y":0,"blur":0,"opacity":100,"mode":"normal"}),
        }];
        Ok(())
    })
    .unwrap();
    let region = craft_geom::Rect::new(0.0, 0.0, 200.0, 100.0);
    let expected = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, region, 1.0, true);
    let text = svg(&mut s, json!({}));
    assert!(text.contains("<image"), "a non-sRGB source must preserve its adjusted rendered colors");
    cms::set_active(&cms::ColorSettings::default()).unwrap();
    let back = vectorcraft_svg::import(&text).unwrap();
    let actual = vectorcraft_render::Renderer::new().render_region(&back, region, 1.0, true);
    for x in 80..115 {
        let (a, b) = (actual.pixel(x, 30), expected.pixel(x, 30));
        let diffs: Vec<u8> = a.iter().zip(b).map(|(a, b)| a.abs_diff(b)).collect();
        assert_eq!(diffs.len(), 4, "at {x}: {a:?} vs {b:?}");
        assert!(diffs.iter().all(|&d| d <= 8), "at {x}: {a:?} vs {b:?}");
    }
}

/// #864 / G11: SVG export preserves the document's physical units on the root `width`/`height` so
/// that the unit setting survives a save/open round-trip. The engine-level test covers the full
/// stack (file.new → document.setUnits → document.serialize → document.open).
#[test]
fn svg_round_trip_preserves_document_units() {
    // (unit name the engine accepts, expected unit after re-import)
    let cases: &[(&str, vectorcraft_doc::Unit)] = &[
        ("millimeters", vectorcraft_doc::Unit::Millimeters),
        ("centimeters", vectorcraft_doc::Unit::Centimeters),
        ("inches", vectorcraft_doc::Unit::Inches),
        ("picas", vectorcraft_doc::Unit::Picas),
        // Points and pixels both serialise as bare user-unit numbers, so both import as Pixels.
        ("pixels", vectorcraft_doc::Unit::Pixels),
    ];
    for (name, expected) in cases {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 1})).unwrap();
        s.execute("document.setUnits", &json!({"units": name})).unwrap();
        let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
        let svg_text = r["text"].as_str().unwrap();
        match *expected {
            vectorcraft_doc::Unit::Millimeters => assert!(svg_text.contains("mm\""), "mm suffix missing: {svg_text}"),
            vectorcraft_doc::Unit::Centimeters => assert!(svg_text.contains("cm\""), "cm suffix missing: {svg_text}"),
            vectorcraft_doc::Unit::Inches => assert!(svg_text.contains("in\""), "in suffix missing: {svg_text}"),
            vectorcraft_doc::Unit::Picas => assert!(svg_text.contains("pc\""), "pc suffix missing: {svg_text}"),
            _ => {}
        }
        let b64 = vectorcraft_format::base64_encode(svg_text.as_bytes());
        s.execute("document.open", &json!({"name": "test.svg", "dataBase64": b64})).unwrap();
        let doc_state = s.doc().unwrap();
        assert_eq!(doc_state.doc.units, *expected, "unit mismatch after round-trip for '{name}'");
    }

    // Points serialise without suffix and re-open as Pixels (equivalent in user units).
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100, "artboards": 1})).unwrap();
    s.execute("document.setUnits", &json!({"units": "points"})).unwrap();
    let r = s.execute("document.serialize", &json!({"format": "svg"})).unwrap();
    let svg_text = r["text"].as_str().unwrap();
    assert!(svg_text.contains("width=\"200\" height=\"100\""), "{svg_text}");
    let b64 = vectorcraft_format::base64_encode(svg_text.as_bytes());
    s.execute("document.open", &json!({"name": "test.svg", "dataBase64": b64})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, vectorcraft_doc::Unit::Pixels);
}

/// #11605: an SVG opened with its size in points serializes and saves in points without `units`.
#[test]
fn a_point_sized_svg_saves_in_points_again() {
    let src =
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="216pt" height="172.8pt" viewBox="0 0 216 172.8"><rect width="10" height="10"/></svg>"#;
    let mut s = Session::new();
    let b64 = vectorcraft_format::base64_encode(src.as_bytes());
    s.execute("document.open", &json!({"name": "figure.svg", "dataBase64": b64})).unwrap();
    assert_eq!(s.doc().unwrap().doc.units, vectorcraft_doc::Unit::Points);
    let sized = r#"width="216pt" height="172.8pt""#;
    assert!(svg(&mut s, json!({})).contains(sized), "{}", svg(&mut s, json!({})));
    let dir = tmp_dir("pt-root");
    let path = dir.join("figure.svg").to_string_lossy().to_string();
    s.execute("document.save", &json!({"path": path})).unwrap();
    let saved = std::fs::read_to_string(&path).unwrap();
    assert!(saved.contains(sized), "{saved}");
    // The document it carries keeps it: Preserve Editing without a root size, and a native save.
    s.execute("document.save", &json!({"path": path, "svg": {"preserveEditing": true, "responsive": true}})).unwrap();
    let mut t = Session::new();
    let r = t.execute("document.open", &json!({"path": path})).unwrap();
    assert_eq!(r["restored"], json!(true), "{r}");
    assert!(svg(&mut t, json!({})).contains(sized), "{}", svg(&mut t, json!({})));
    let native = dir.join("figure.vectorcraft").to_string_lossy().to_string();
    s.execute("document.save", &json!({"path": native})).unwrap();
    let mut n = Session::new();
    n.execute("document.open", &json!({"path": native})).unwrap();
    assert!(svg(&mut n, json!({})).contains(sized), "{}", svg(&mut n, json!({})));
    let _ = std::fs::remove_dir_all(dir);
}

/// Embedded documents from before point provenance was stored still keep a point-sized root.
#[test]
fn editing_svg_point_roots_keep_size_on_reopen() {
    for stored in [false, true] {
        let mut doc = vectorcraft_doc::Document::new(216.0, 144.0);
        doc.units = vectorcraft_doc::Unit::Points;
        doc.svg_size_in_points = stored;
        let native = vectorcraft_format::save(&doc, false);
        if !stored {
            assert!(!String::from_utf8_lossy(&native).contains("svg_size_in_points"), "legacy document has no provenance field");
        }
        for (units, responsive, expected) in
            [(Some(vectorcraft_svg::SizeUnit::Pt), false, true), (Some(vectorcraft_svg::SizeUnit::Px), false, stored), (None, true, stored)]
        {
            let opts = vectorcraft_svg::ExportOptions { preserve_editing: true, units, responsive, ..Default::default() };
            let text = vectorcraft_svg::export_full(&doc, &opts, Some(&native)).svg;
            let mut s = Session::new();
            let r = s
                .execute("document.open", &json!({"name": "editing.svg", "dataBase64": vectorcraft_format::base64_encode(text.as_bytes())}))
                .unwrap();
            assert_eq!(r["restored"], true, "{r}");
            let out = svg(&mut s, json!({}));
            let size = if expected { r#"width="216pt" height="144pt""# } else { r#"width="216" height="144""# };
            assert!(out.contains(size), "stored={stored}, responsive={responsive}, units={units:?}: {out}");
        }
    }
}
