//! Export As: `useArtboards` writes one file per artboard (all or a range) or, off, the bounds of
//! the visible art.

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

fn tmp_dir(tag: &str) -> std::path::PathBuf {
    let d = std::env::temp_dir().join(format!("vc-exportas-{tag}-{}", std::process::id()));
    std::fs::create_dir_all(&d).unwrap();
    d
}

#[test]
fn use_artboards_writes_one_file_per_artboard_in_the_range() {
    let mut s = session(60.0, 40.0, 5);
    let dir = tmp_dir("range");
    let path = dir.join("Logo.png").to_string_lossy().to_string();
    let r = s.execute("document.export", &json!({"path": path, "useArtboards": true, "range": "1-3,5"})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    let names: Vec<&str> = files.iter().map(|f| f.rsplit(['/', '\\']).next().unwrap()).collect();
    assert_eq!(names, ["Logo-Artboard-1.png", "Logo-Artboard-2.png", "Logo-Artboard-3.png", "Logo-Artboard-5.png"], "{r}");
    assert_eq!(r["path"], files[0]);
    for f in files {
        assert_eq!(rgba(&std::fs::read(f).unwrap()).dimensions(), (60, 40));
    }
    // Without a range: every artboard; without a path the files come back named after the document.
    let r = s.execute("document.export", &json!({"format": "jpg", "useArtboards": true})).unwrap();
    let files = r["files"].as_array().unwrap();
    assert_eq!(files.len(), 5);
    assert_eq!(files[0]["name"], "Untitled-1-Artboard-1.jpg");
    assert_eq!(&b64(&files[4])[..2], [0xFF, 0xD8]);
    // One artboard is one file, written where asked; a PDF holds the range as pages of one file.
    let r = s.execute("document.export", &json!({"format": "webp", "useArtboards": true, "artboards": [3]})).unwrap();
    assert!(r.get("files").is_none() && !b64(&r).is_empty(), "{r}");
    let r = s.execute("document.export", &json!({"format": "pdf", "useArtboards": true, "range": "2-4"})).unwrap();
    assert_eq!(vectorcraft_pdf::import(&b64(&r)).unwrap().artboards.len(), 3);
    // Without Use Artboards a raster export holds one artboard.
    assert!(s.execute("document.export", &json!({"format": "png", "range": "1-2"})).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn per_artboard_names_keep_the_folder_and_extension() {
    let mut s = session(20.0, 20.0, 3);
    s.execute("artboard.setProps", &json!({"index": 0, "name": "Hero / Wide"})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 1, "name": "hero---wide"})).unwrap();
    let doc = s.doc().unwrap().doc.clone();
    let enc = encode_all(&doc, "jpg", &json!({"useArtboards": true})).unwrap();
    let names: Vec<String> = enc.named(&doc, "C:\\out\\shot.jpeg").into_iter().map(|(n, _)| n).collect();
    assert_eq!(names, ["C:\\out\\shot-Hero---Wide.jpeg", "C:\\out\\shot-hero---wide-2.jpeg", "C:\\out\\shot-Artboard-3.jpeg"]);
}

/// A Flatpak file chooser's answer is a path in a folder of the document portal, which keeps only
/// the name answered: an export that also writes files beside it is refused before any is written.
#[test]
fn an_export_of_several_files_into_a_document_portal_folder_is_refused() {
    let mut s = session(20.0, 20.0, 2);
    // The same folder spelled with a `.` component or a doubled separator is refused the same way.
    for portal in ["/run/user/1000/doc/a1b2c3d4/poster.png", "/run/user/1000/doc/a1b2c3d4/./poster.png", "/run/user/1000//doc/a1b2c3d4/poster.png"] {
        let error = s.execute("document.export", &json!({"path": portal, "useArtboards": true})).unwrap_err().to_string();
        assert!(error.contains("only “poster.png”") && error.contains("2 other files"), "{portal}: {error}");
    }
    // Save writes a central EPS file and a file per artboard beside it: refused the same way.
    let eps = "/run/flatpak/doc/a1b2c3d4/poster.eps";
    let error = s.execute("file.saveAs", &json!({"path": eps, "format": "eps", "useArtboards": true})).unwrap_err().to_string();
    assert!(error.contains("only “poster.eps”") && error.contains("2 other files"), "{error}");
    // The same export into an ordinary folder writes every file.
    let dir = tmp_dir("portal");
    let path = dir.join("poster.png").to_string_lossy().to_string();
    let r = s.execute("document.export", &json!({"path": path, "useArtboards": true})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn document_portal_paths_are_one_file_in_a_portal_folder() {
    for path in ["/run/user/1000/doc/a1b2/poster.png", "/run/flatpak/doc/a1b2/poster.png"] {
        assert!(in_document_portal(path), "{path}");
        assert!(export_names::portal_grants_only(path, [path]).is_ok(), "{path}");
        assert!(export_names::portal_grants_only(path, [path, "/run/user/1000/doc/a1b2/poster.html"]).is_err(), "{path}");
    }
    // Empty and `.` components name the same file, in the path and in the files written for it.
    for path in ["/run/user/1000/doc/a1b2/./poster.png", "/run/user/1000//doc/a1b2/poster.png", "/run/flatpak/doc/./a1b2//poster.png"] {
        assert!(in_document_portal(path), "{path}");
        assert!(export_names::portal_grants_only(path, [path]).is_ok(), "{path}");
        let canonical = if path.starts_with("/run/flatpak") { "/run/flatpak/doc/a1b2/poster.png" } else { "/run/user/1000/doc/a1b2/poster.png" };
        assert!(export_names::portal_grants_only(path, [canonical]).is_ok(), "{path}");
        assert!(export_names::portal_grants_only(canonical, [path]).is_ok(), "{path}");
        assert!(export_names::portal_grants_only(path, [path, "/run/user/1000/doc/a1b2/./poster-2.png"]).is_err(), "{path}");
    }
    for path in [
        "/home/me/run/user/1000/doc/a1b2/poster",
        "/run/user/me/doc/a1b2/poster",
        "/run/user/1000/doc/a1b2/sub/poster",
        "/run/user/1000/doc/a1b2/sub/./poster",
        "/run/user/1000/doc/a1b2/",
        "/run/user/1000/doc/a1b2/./",
        "/run/user/1000/doc/a1b2/poster/.",
        "/run/user/1000/doc/a1b2/../a1b2/poster",
        // `..` as the folder or the file: `/run/user/1000/doc/../poster.png` is `/run/user/1000/poster.png`.
        "/run/user/1000/doc/../poster.png",
        "/run/flatpak/doc/../poster.png",
        "/run/user/1000/doc/a1b2/..",
    ] {
        assert!(!in_document_portal(path), "{path}");
        assert!(export_names::portal_grants_only(path, [path, "/tmp/other.png"]).is_ok(), "{path}");
    }
}

#[test]
fn bad_artboard_choices_error() {
    let mut s = session(20.0, 20.0, 3);
    for p in [
        json!({"useArtboards": true, "range": ""}),
        json!({"useArtboards": true, "range": "4"}),
        json!({"useArtboards": true, "artboards": []}),
        json!({"useArtboards": "yes"}),
        json!({"format": "pdf", "useArtboards": "yes"}),
    ] {
        assert!(s.execute("document.export", &p).is_err(), "{p}");
    }
}

#[test]
fn without_artboards_the_export_covers_the_visible_art() {
    let mut s = session(200.0, 100.0, 1);
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 10, "width": 30, "height": 20})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 90, "y": 40, "width": 40, "height": 35})).unwrap();
    let hidden = s.execute("shape.rectangle", &json!({"x": 150, "y": 0, "width": 40, "height": 99})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [hidden]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    // The union of the two visible rectangles: 20..130 × 10..75.
    let png = b64(&s.execute("document.export", &json!({"format": "png", "useArtboards": false})).unwrap());
    let img = rgba(&png);
    assert_eq!(img.dimensions(), (110, 65));
    assert_eq!(img.get_pixel(0, 0)[3], 255, "the art starts at the corner");
    assert_eq!(
        rgba(&b64(&s.execute("document.export", &json!({"format": "png", "useArtboards": false, "ppi": 144})).unwrap())).dimensions(),
        (220, 130)
    );
    // A PDF takes the art's bounds too (SVG has its own `useArtboards` option).
    let pdf = vectorcraft_pdf::import(&b64(&s.execute("document.export", &json!({"format": "pdf", "useArtboards": false})).unwrap())).unwrap();
    let page = pdf.artboards[0].rect;
    assert_eq!((page.width().round(), page.height().round()), (110.0, 65.0));
    let mut empty = session(50.0, 50.0, 1);
    let e = empty.execute("document.export", &json!({"format": "png", "useArtboards": false})).unwrap_err().to_string();
    assert!(e.contains("no visible art"), "{e}");
}

#[test]
fn formats_list_use_artboards() {
    let mut s = Session::new();
    let r = s.execute("document.formats", &json!({})).unwrap();
    let opts = |id: &str| r["formats"].as_array().unwrap().iter().find(|f| f["id"] == id).unwrap()["options"].clone();
    for id in ["svg", "pdf", "png", "jpg", "webp"] {
        assert!(opts(id).get("useArtboards").is_some(), "{id} lists useArtboards");
        assert!(opts(id).get("range").is_some(), "{id} lists range");
    }
    assert!(opts("vectorcraft").get("useArtboards").is_none());
}

/// An export's reply gives what the file loses before its notes on the options: the type the
/// export drew in the fallback font comes before the note on an option WebP doesn't read. With
/// only notes on the options, they keep their order.
#[test]
fn what_the_file_loses_comes_before_a_note_on_the_options() {
    let unused = "`interlaced` was not used: WebP files don't read it";
    let warnings = |s: &mut Session, p: Value| -> Vec<String> {
        let r = s.execute("document.export", &p).unwrap();
        r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect()
    };
    let mut s = session(60.0, 40.0, 1);
    assert_eq!(warnings(&mut s, json!({"format": "webp", "interlaced": true})), [unused]);
    s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap();
    let w = warnings(&mut s, json!({"format": "webp", "interlaced": true}));
    assert_eq!(w.len(), 2, "{w:?}");
    assert!(w[0].contains("fallback font") && w[0].contains("Nonexistent Sans Probe"), "{w:?}");
    assert_eq!(w[1], unused);
    // document.serialize gives them in the same order.
    let r = s.execute("document.serialize", &json!({"format": "webp", "interlaced": true})).unwrap();
    assert_eq!(r["warnings"], json!(w));
}

/// Whether the reply of an export of `s` with `p` warns about type in the font that
/// [`missing_font_text`] sets.
fn warns_of_missing_font(s: &mut Session, p: Value) -> bool {
    let r = s.execute("document.serialize", &p).unwrap();
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().expect("warning must be a string")).any(|w| w.contains("Nonexistent Sans Probe"))
}

/// Adds type in a font that isn't available to the current layer of `s`, with a visible rectangle
/// beside it → the type's id.
fn missing_font_text(s: &mut Session) -> u64 {
    s.execute("shape.rectangle", &json!({"x": 30, "y": 5, "width": 20, "height": 10})).unwrap();
    s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap()
}

/// Exports warn about type written in the fallback font only for the type they write: hidden
/// type, and type on a hidden layer, give no warning (#13143), while the same type shown does.
#[test]
fn the_fallback_font_warning_leaves_out_hidden_type() {
    for format in ["pdf", "png", "eps"] {
        let mut s = session(60.0, 40.0, 1);
        let id = missing_font_text(&mut s);
        assert!(warns_of_missing_font(&mut s, json!({"format": format})), "{format}: shown type warns");
        s.execute("select.set", &json!({"ids": [id]})).unwrap();
        s.execute("object.hide", &json!({})).unwrap();
        assert!(!warns_of_missing_font(&mut s, json!({"format": format})), "{format}: hidden type isn't written");
    }
    let mut s = session(60.0, 40.0, 1);
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    missing_font_text(&mut s);
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "pdf"})), "type on a hidden layer isn't written");
    assert!(!warns_of_missing_font(&mut s, json!({"format": "png"})), "type on a hidden layer isn't drawn");
}

/// A PDF written with layers writes hidden layers (turned off), so their type still warns; a hidden
/// object on such a layer is not written and doesn't.
#[test]
fn a_pdf_with_layers_warns_about_the_type_of_its_hidden_layers() {
    let mut s = session(60.0, 40.0, 1);
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    let id = missing_font_text(&mut s);
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    assert!(warns_of_missing_font(&mut s, json!({"format": "pdf", "createLayers": true})));
    set_visible(&mut s, id, false);
    assert!(!warns_of_missing_font(&mut s, json!({"format": "pdf", "createLayers": true})));
}

/// PDF 1.4 leaves out hidden layers even with createLayers on.
#[test]
fn a_pdf_14_leaves_out_the_type_of_hidden_layers() {
    let mut s = session(60.0, 40.0, 1);
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    missing_font_text(&mut s);
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "pdf", "createLayers": true, "compatibility": "1.4"})));
}

/// Type off the artboards an export writes gives no warning, on a file of one artboard or of the
/// other; the same type warns when its artboard is written.
#[test]
fn the_fallback_font_warning_leaves_out_type_off_the_written_artboards() {
    for rasterized in [false, true] {
        let mut s = session(60.0, 40.0, 2);
        let second = s.doc().unwrap().doc.artboards[1].rect;
        let id = s
            .execute("text.create", &json!({"x": second.x0 + 5.0, "y": second.y0 + 20.0, "text": "Ab", "font": "Nonexistent Sans Probe"}))
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
        if rasterized {
            s.execute("effect.apply", &json!({"ids": [id], "effect": "rasterize", "item": null, "params": {}})).unwrap();
        }
        for format in ["svg", "pdf", "png", "psd", "eps", "emf", "hpgl", "cmx"] {
            for board in [0, 1] {
                let p = json!({"format": format, "artboard": board, "outlineText": true});
                assert_eq!(warns_of_missing_font(&mut s, p), board == 1, "{format}, artboard {board}, rasterized: {rasterized}");
            }
        }
    }
}

/// A PSD with Write Layers and hiddenLayers warns about type on hidden layers. Max Editability
/// also writes hidden objects. Preserve Text writes only type whose fonts are available as type
/// layers, so a hidden object of other type stays out of the file.
#[test]
fn a_psd_warns_about_hidden_type_only_when_it_writes_hidden_layers() {
    let mut s = session(60.0, 40.0, 1);
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    let id = missing_font_text(&mut s);
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd"})));
    assert!(warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true})));
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "layers": false})));
    set_visible(&mut s, id, false);
    assert!(warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "maxEditability": true})), "a hidden object");
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "maxEditability": true})));
    s.execute("layer.setProps", &json!({"id": layer, "visible": true})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true})));
    assert!(warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "maxEditability": true})));
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "preserveText": true})));
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "layers": false, "hiddenLayers": true, "maxEditability": true})));
    // Beside type that becomes a type layer, it is among the pixels between type layers.
    s.execute("text.create", &json!({"x": 5, "y": 35, "text": "Cd"})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "preserveText": true})));
    set_visible(&mut s, id, true);
    assert!(warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "preserveText": true})));
}

/// A PSD with hidden layers leaves out a hidden object in a group, which is drawn as one pixel
/// layer, and a hidden sublayer of a layer drawn as one.
#[test]
fn a_psd_leaves_out_hidden_type_inside_a_pixel_layer() {
    let mut s = session(60.0, 40.0, 1);
    let id = missing_font_text(&mut s);
    let rect = s.execute("shape.rectangle", &json!({"x": 30, "y": 20, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [id, rect]})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    set_visible(&mut s, id, false);
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "maxEditability": true})), "in a group");

    let mut s = session(60.0, 40.0, 1);
    let layer = s.doc().unwrap().doc.layers[0].id;
    missing_font_text(&mut s);
    s.edit("Sublayer", |d, _| {
        let id = d.alloc_id();
        let layer = d.node_mut(layer).unwrap();
        let mut sublayer = vectorcraft_doc::Node::layer(id, "Hidden", vectorcraft_doc::LayerColor::Preset(1));
        *sublayer.children_mut().unwrap() = std::mem::take(layer.children_mut().unwrap());
        sublayer.visible = false;
        layer.children_mut().unwrap().push(std::sync::Arc::new(sublayer));
        Ok(())
    })
    .unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true})), "in a layer of one pixel layer");
    assert!(warns_of_missing_font(&mut s, json!({"format": "psd", "hiddenLayers": true, "maxEditability": true})), "as a group of its own");
}

/// With Preserve Text, a hidden sublayer that holds a type layer is written with the pixels of its
/// other type. When a fill in the layer above it blends, the layer is one pixel layer without its
/// hidden sublayer, and the font of that type gives no warning.
#[test]
fn a_psd_kept_whole_for_its_blending_leaves_out_hidden_type() {
    let mut s = session(60.0, 40.0, 1);
    let layer = s.doc().unwrap().doc.layers[0].id;
    let shade = s.execute("shape.rectangle", &json!({"x": 2, "y": 2, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
    missing_font_text(&mut s);
    s.execute("text.create", &json!({"x": 5, "y": 35, "text": "Cd"})).unwrap();
    s.edit("Sublayer", |d, _| {
        let id = d.alloc_id();
        let children = d.node_mut(layer).unwrap().children_mut().unwrap();
        let hidden = children.split_off(1);
        assert_eq!(children[0].id.0, shade);
        let mut sublayer = vectorcraft_doc::Node::layer(id, "Hidden", vectorcraft_doc::LayerColor::Preset(1));
        *sublayer.children_mut().unwrap() = hidden;
        sublayer.visible = false;
        children.push(std::sync::Arc::new(sublayer));
        Ok(())
    })
    .unwrap();
    let p = json!({"format": "psd", "hiddenLayers": true, "preserveText": true});
    assert!(warns_of_missing_font(&mut s, p.clone()), "as a group with a type layer");
    s.edit("Blend", |d, _| {
        for item in &mut d.node_mut(vectorcraft_doc::NodeId(shade)).unwrap().appearance.items {
            if let vectorcraft_doc::AppearanceItem::Fill(f) = item {
                f.blend = vectorcraft_color::BlendMode::Multiply;
            }
        }
        Ok(())
    })
    .unwrap();
    assert!(!warns_of_missing_font(&mut s, p), "in a layer of one pixel layer");
}

/// A generated blend step can draw type from a hidden key and warn about its missing font.
#[test]
fn a_live_blend_warns_about_the_font_of_a_hidden_key_drawn_by_its_steps() {
    let mut s = session(200.0, 80.0, 1);
    let hidden = missing_font_text(&mut s);
    let shown = s.execute("text.create", &json!({"x": 130, "y": 20, "text": "Ab"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [hidden, shown]})).unwrap();
    let blend = s.execute("object.blend.make", &json!({"steps": 2})).unwrap()["id"].as_u64().unwrap();
    set_visible(&mut s, hidden, false);
    assert!(warns_of_missing_font(&mut s, json!({"format": "png"})));
    set_visible(&mut s, blend, false);
    assert!(!warns_of_missing_font(&mut s, json!({"format": "png"})));
}

/// A blend step can copy the type inside a hidden group key.
#[test]
fn a_live_blend_warns_about_the_font_of_type_in_a_hidden_group_key() {
    let mut s = session(200.0, 80.0, 1);
    let text = missing_font_text(&mut s);
    s.execute("select.set", &json!({"ids": [text]})).unwrap();
    let hidden = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    let shown = s.execute("text.create", &json!({"x": 130, "y": 20, "text": "Ab"})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [hidden, shown]})).unwrap();
    s.execute("object.blend.make", &json!({"steps": 2})).unwrap();
    set_visible(&mut s, hidden, false);
    assert!(warns_of_missing_font(&mut s, json!({"format": "png"})));
}

/// Between two groups, a blend step draws the type it makes from hidden type in a visible key.
/// Between a group and type, a step copies the group, and the type stays hidden in the copy.
#[test]
fn a_live_blend_warns_about_hidden_type_in_a_visible_group_key_only_when_its_steps_show_it() {
    for grouped in [true, false] {
        let mut s = session(200.0, 80.0, 1);
        let text =
            s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap();
        let rect = s.execute("shape.rectangle", &json!({"x": 30, "y": 5, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [text, rect]})).unwrap();
        let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        let mut shown = s.execute("text.create", &json!({"x": 130, "y": 20, "text": "Ab"})).unwrap()["id"].as_u64().unwrap();
        if grouped {
            let rect = s.execute("shape.rectangle", &json!({"x": 160, "y": 5, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
            s.execute("select.set", &json!({"ids": [shown, rect]})).unwrap();
            shown = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
        }
        s.execute("select.set", &json!({"ids": [group, shown]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": 2})).unwrap();
        set_visible(&mut s, text, false);
        assert_eq!(warns_of_missing_font(&mut s, json!({"format": "png"})), grouped, "grouped: {grouped}");
    }
}

/// A blend of a hidden type key and a rectangle warns about the type's font only when a step nearer
/// the type copies it: not with one step, which copies the rectangle, and not with none.
#[test]
fn a_live_blend_warns_about_a_hidden_key_only_when_a_step_copies_it() {
    for (steps, copied) in [(1, false), (2, true)] {
        let mut s = session(200.0, 80.0, 1);
        let hidden =
            s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap();
        let shown = s.execute("shape.rectangle", &json!({"x": 130, "y": 5, "width": 20, "height": 10})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.set", &json!({"ids": [hidden, shown]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": steps})).unwrap();
        set_visible(&mut s, hidden, false);
        assert_eq!(warns_of_missing_font(&mut s, json!({"format": "png"})), copied, "{steps} steps");
    }
}

/// Blend steps from a small frame of area type to a large hidden one draw the hidden key's type only
/// where the frame is large enough, and its font warns although it doesn't fit the first such step.
#[test]
fn a_live_blend_warns_about_hidden_area_type_that_only_its_later_steps_fit() {
    for (height, fits) in [(40, true), (3, false)] {
        let mut s = session(300.0, 80.0, 1);
        let small =
            s.execute("text.create", &json!({"x": 5, "y": 5, "text": "Ab", "size": 20, "area": {"width": 60, "height": 2}})).unwrap()["id"].clone();
        let large = s
            .execute(
                "text.create",
                &json!({"x": 200, "y": 5, "text": "Ab", "size": 20, "font": "Nonexistent Sans Probe", "area": {"width": 60, "height": height}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        s.execute("select.set", &json!({"ids": [small, large]})).unwrap();
        s.execute("object.blend.make", &json!({"steps": 20})).unwrap();
        set_visible(&mut s, large, false);
        assert_eq!(warns_of_missing_font(&mut s, json!({"format": "png"})), fits, "frame {height} pt high");
    }
}

/// A PDF leaves out the layers that don't print, and their type, unless includeNonPrinting keeps
/// them.
#[test]
fn a_pdf_warns_about_the_type_of_non_printing_layers_only_when_it_writes_them() {
    let mut s = session(60.0, 40.0, 1);
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    missing_font_text(&mut s);
    s.execute("layer.setProps", &json!({"id": layer, "printable": false})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "pdf"})));
    assert!(warns_of_missing_font(&mut s, json!({"format": "pdf", "includeNonPrinting": true})));
}

/// An SVG that outlines its type warns about hidden type only when it writes hidden art
/// (hiddenLayers).
#[test]
fn an_svg_warns_about_hidden_type_only_when_it_writes_hidden_art() {
    let mut s = session(60.0, 40.0, 1);
    let id = missing_font_text(&mut s);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "svg", "outlineText": true})));
    assert!(warns_of_missing_font(&mut s, json!({"format": "svg", "outlineText": true, "hiddenLayers": true})));
}

/// An SVG that outlines its type warns about missing fonts even when the Rasterize effect turns
/// the type into an image.
#[test]
fn an_svg_warns_about_the_font_of_type_in_a_rasterized_group() {
    let mut s = session(60.0, 40.0, 1);
    let id = missing_font_text(&mut s);
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].as_u64().unwrap();
    s.execute("effect.apply", &json!({"ids": [group], "effect": "rasterize", "item": null, "params": {}})).unwrap();
    assert!(warns_of_missing_font(&mut s, json!({"format": "svg", "outlineText": true})));
}

/// Sets the visibility of object `id` of `s`'s document, wherever it is (a hidden layer's objects
/// can't be selected).
fn set_visible(s: &mut Session, id: u64, visible: bool) {
    s.edit("Visibility", |d, _| {
        d.node_mut(vectorcraft_doc::NodeId(id)).unwrap().visible = visible;
        Ok(())
    })
    .unwrap();
}

/// A hidden clipping path still clips with its glyph outlines, so its type in a missing font warns.
#[test]
fn a_hidden_clipping_path_of_type_warns_about_its_font() {
    let mut s = session(60.0, 40.0, 1);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    let rect = s.doc().unwrap().selection.objects[0].0;
    let id = s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "size": 20, "font": "Nonexistent Sans Probe"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    s.execute("select.set", &json!({"ids": [rect, id]})).unwrap();
    s.execute("object.clippingMask.make", &json!({})).unwrap();
    let group = s.doc().unwrap().selection.objects[0];
    set_visible(&mut s, id, false);
    for format in ["pdf", "png"] {
        assert!(warns_of_missing_font(&mut s, json!({"format": format})), "{format}");
    }
    // A clip group with an effect of its own still clips with it.
    s.execute("select.set", &json!({"ids": [group.0]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "item": null, "params": {}})).unwrap();
    assert!(warns_of_missing_font(&mut s, json!({"format": "pdf"})), "with a drop shadow");
}

/// A hidden repeat used as a clipping path clips with the glyph outlines of its repeated type.
#[test]
fn a_hidden_live_clipping_path_warns_about_its_font() {
    use vectorcraft_doc::{Node, NodeId, NodeKind};

    let mut s = session(60.0, 40.0, 1);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    let rect = s.doc().unwrap().selection.objects[0];
    let text = s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap();
    let repeat = s.execute("object.repeat.grid", &json!({"ids": [text], "rows": 1, "cols": 2})).unwrap()["id"].as_u64().unwrap();
    // Make Clipping Mask only accepts paths, type, and eligible groups.
    s.edit("Make Live Clipping Path", |d, _| {
        let id = d.alloc_id();
        d.wrap(&[NodeId(repeat), rect], |children| Node::new(id, NodeKind::Group { children, clip: true }))?;
        Ok(())
    })
    .unwrap();
    set_visible(&mut s, repeat, false);
    assert!(warns_of_missing_font(&mut s, json!({"format": "pdf"})));
}

/// A type path's own pattern fill draws the pattern's type, so that type's missing font warns
/// although nothing else uses the pattern.
#[test]
fn a_pattern_a_type_path_paints_warns_about_its_font() {
    let mut s = session(200.0, 200.0, 1);
    let t = s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.pattern.make", &json!({"ids": [t], "name": "Lettered", "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [t]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let frame =
        s.execute("text.create", &json!({"x": 10, "y": 10, "text": "Body", "area": {"width": 150, "height": 60}})).unwrap()["id"].as_u64().unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "png"})), "nothing draws the pattern yet");
    s.edit("Frame fill", |d, _| {
        let fill = vectorcraft_color::Paint::Pattern { pattern: "Lettered".into(), xf: kurbo::Affine::IDENTITY };
        let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(vectorcraft_doc::NodeId(frame)).unwrap().kind else { panic!("type") };
        t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::basic(fill, vectorcraft_color::Paint::None, 0.0)));
        Ok(())
    })
    .unwrap();
    assert!(warns_of_missing_font(&mut s, json!({"format": "png"})));
}

/// A PDF with page knockout writes no PDF layers, so the type of a hidden layer isn't written
/// although createLayers is on.
#[test]
fn a_knockout_pdf_leaves_out_hidden_layers_with_create_layers() {
    let mut s = session(60.0, 40.0, 1);
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    missing_font_text(&mut s);
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    s.edit("Knockout", |d, _| {
        d.page_knockout = true;
        Ok(())
    })
    .unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "pdf", "createLayers": true})));
}

/// An instance whose override fills its art with a pattern draws that pattern's type, so the type's
/// missing font warns although nothing else uses the pattern.
#[test]
fn a_pattern_a_symbol_override_paints_warns_about_its_font() {
    let mut s = session(60.0, 40.0, 1);
    let t = s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.pattern.make", &json!({"ids": [t], "name": "Lettered", "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [t]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 60, "height": 40})).unwrap();
    let rect = s.doc().unwrap().selection.objects[0].0;
    s.execute("symbol.new", &json!({"name": "Box", "ids": [rect]})).unwrap();
    let instance = s.doc().unwrap().selection.objects[0];
    assert!(!warns_of_missing_font(&mut s, json!({"format": "pdf"})), "nothing draws the pattern yet");
    s.edit("Override", |d, _| {
        let fill = vectorcraft_color::Paint::Pattern { pattern: "Lettered".into(), xf: kurbo::Affine::IDENTITY };
        d.node_mut(instance).unwrap().extras_mut().symbol_overrides =
            vec![vectorcraft_doc::SymbolOverride { path: vec![], fill: Some(fill), ..Default::default() }];
        Ok(())
    })
    .unwrap();
    assert!(warns_of_missing_font(&mut s, json!({"format": "pdf"})));
}

/// A symbol drawn on a 3D face warns about the missing font of its type while the effect shows,
/// and not once the effect is turned off.
#[test]
fn a_symbol_a_3d_effect_draws_warns_about_its_font_while_the_effect_shows() {
    let mut s = session(200.0, 200.0, 1);
    let t = s.execute("text.create", &json!({"x": 5, "y": 20, "text": "Ab", "font": "Nonexistent Sans Probe"})).unwrap()["id"].as_u64().unwrap();
    s.execute("symbol.new", &json!({"name": "Label", "ids": [t]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let id = s.execute("path.create", &json!({"d": "M50 50L150 50L150 150L50 150Z"})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"color": "#338ad6"})).unwrap();
    s.execute("effect.apply", &json!({"effect": "threeD.extrude", "item": null, "params": {"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0}}))
        .unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "png"})), "nothing draws the symbol yet");
    s.execute("threeD.mapGraphic", &json!({"symbol": "Label"})).unwrap();
    assert!(warns_of_missing_font(&mut s, json!({"format": "png"})));
    s.edit("Turn off", |d, _| {
        d.node_mut(vectorcraft_doc::NodeId(id)).unwrap().appearance.effects[0].visible = false;
        Ok(())
    })
    .unwrap();
    assert!(!warns_of_missing_font(&mut s, json!({"format": "png"})));
}

/// A symbol mapped to a face of a 3D object warns about the missing font of its type only when that
/// face is drawn: it has to be turned toward the viewer, on art with paint and not on a wireframe.
#[test]
fn a_symbol_on_a_3d_face_that_is_not_drawn_does_not_warn_about_its_font() {
    let mut s = session(200.0, 200.0, 1);
    let t = missing_font_text(&mut s);
    s.execute("symbol.new", &json!({"name": "Label", "ids": [t]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let id = s.execute("path.create", &json!({"d": "M50 50L150 50L150 150L50 150Z"})).unwrap()["id"].as_u64().unwrap();
    let mut warns = |effect: &str, extra: Value, painted: bool| {
        let mut params = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0});
        params.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        s.edit("3D effect", |d, _| {
            let mut a = if painted { vectorcraft_doc::Appearance::default_art() } else { vectorcraft_doc::Appearance::default() };
            a.effects.push(vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true });
            d.node_mut(vectorcraft_doc::NodeId(id)).unwrap().appearance = a.into();
            Ok(())
        })
        .unwrap();
        warns_of_missing_font(&mut s, json!({"format": "png"}))
    };
    let on = |face: &str| json!([{"symbol": "Label", "face": face}]);
    let map = |surface: usize| json!([{"surface": surface, "symbol": "Label"}]);
    let (extrude, inflate, classic) = ("threeD.extrude", "threeD.inflate", "threeD.classicExtrude");
    // Each effect and its parameters, whether the art has paint, and whether the symbol is drawn.
    let cases = [
        (extrude, json!({"graphics": on("front")}), true, true),
        (extrude, json!({"graphics": on("back")}), true, false),
        (extrude, json!({"graphics": on("back"), "rotationY": 180.0}), true, true),
        (extrude, json!({"graphics": on("front"), "rotationY": 180.0}), true, false),
        (extrude, json!({"graphics": on("front"), "cap": false}), true, false),
        (extrude, json!({"graphics": on("front"), "render": {"mode": "wireframe"}}), true, false),
        (extrude, json!({"graphics": on("front")}), false, false),
        (extrude, json!({"graphics": on("side")}), true, false),
        (extrude, json!({"graphics": on("side"), "rotationY": 40.0}), true, true),
        (inflate, json!({"graphics": on("front")}), true, true),
        (inflate, json!({"graphics": on("back")}), true, false),
        ("threeD.rotate", json!({"graphics": on("back")}), true, false),
        ("threeD.revolve", json!({"graphics": on("front")}), true, true),
        ("threeD.revolve", json!({"graphics": on("back")}), true, false),
        (classic, json!({"mapArt": map(1)}), true, true),
        (classic, json!({"mapArt": map(2)}), true, false),
        (classic, json!({"mapArt": map(99)}), true, false),
        (classic, json!({"mapArt": map(1), "surface": "wireframe"}), true, false),
        ("threeD.classicRevolve", json!({"mapArt": map(1)}), true, true),
    ];
    for (effect, params, painted, drawn) in cases {
        assert_eq!(warns(effect, params.clone(), painted), drawn, "{effect} {params} painted {painted}");
    }
}

/// Map Art on the back of a 3D effect on the characters' own fill does not warn about its symbol's
/// font when the type also has a painted frame; on the front it does.
#[test]
fn map_art_on_a_type_fill_warns_only_on_a_face_that_is_drawn() {
    let mut s = session(200.0, 200.0, 1);
    let t = missing_font_text(&mut s);
    s.execute("symbol.new", &json!({"name": "Label", "ids": [t]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let id =
        s.execute("text.create", &json!({"x": 50, "y": 50, "text": "Body", "area": {"width": 100, "height": 100}})).unwrap()["id"].as_u64().unwrap();
    for (surface, drawn) in [(1, true), (2, false)] {
        s.edit("3D effect", |d, _| {
            let n = d.node_mut(vectorcraft_doc::NodeId(id)).unwrap();
            let mut a = vectorcraft_doc::Appearance::default_art();
            a.fill_mut().unwrap().effects.push(vectorcraft_doc::Effect {
                id: "threeD.classicExtrude".into(),
                params: json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "mapArt": [{"surface": surface, "symbol": "Label"}]}),
                visible: true,
            });
            n.appearance = a.into();
            let vectorcraft_doc::NodeKind::Text(t) = &mut n.kind else { panic!("type") };
            t.type_path_paint = Some(Box::new(vectorcraft_doc::Appearance::default_art()));
            Ok(())
        })
        .unwrap();
        assert_eq!(warns_of_missing_font(&mut s, json!({"format": "png"})), drawn, "surface {surface}");
    }
}

/// A symbol mapped to a 3D effect on an area text frame warns about its font while the effect shows.
#[test]
fn a_symbol_a_type_path_3d_effect_draws_warns_about_its_font() {
    let mut s = session(200.0, 200.0, 1);
    let t = missing_font_text(&mut s);
    s.execute("symbol.new", &json!({"name": "Label", "ids": [t]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let frame =
        s.execute("text.create", &json!({"x": 50, "y": 50, "text": "Body", "area": {"width": 100, "height": 100}})).unwrap()["id"].as_u64().unwrap();
    for (fill_visible, effect_visible) in [(None, false), (None, true), (Some(false), true), (Some(true), true)] {
        s.edit("Frame effect", |d, _| {
            let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(vectorcraft_doc::NodeId(frame)).unwrap().kind else { panic!("type") };
            let mut a = vectorcraft_doc::Appearance::default_art();
            let effect = vectorcraft_doc::Effect {
                id: "threeD.extrude".into(),
                params: json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "graphics": [{"symbol": "Label"}]}),
                visible: effect_visible,
            };
            if let Some(visible) = fill_visible {
                let fill = a.fill_mut().unwrap();
                fill.visible = visible;
                fill.effects.push(effect);
            } else {
                a.effects.push(effect);
            }
            t.type_path_paint = Some(Box::new(a));
            Ok(())
        })
        .unwrap();
        assert_eq!(warns_of_missing_font(&mut s, json!({"format": "png"})), effect_visible && fill_visible.unwrap_or(true));
    }
}

/// A session with one artboard and a selected rectangle on it.
fn with_art() -> Session {
    let mut s = session(60.0, 40.0, 1);
    s.execute("shape.rectangle", &json!({"x": 5, "y": 5, "width": 20, "height": 10})).unwrap();
    s
}

/// The warnings of reply `r` that name an option the file doesn't read.
fn unused(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("was not used")).map(str::to_string).collect()
}

/// An option that only another format reads is accepted, and the reply's warnings name it in the
/// words of a save's note; `document.export`, `document.serialize` and `document.exportSelection`
/// give the same note.
#[test]
fn an_option_only_another_format_reads_gets_a_note() {
    let (mut s, notes) = (with_art(), unused);
    for cmd in ["document.export", "document.serialize", "document.exportSelection"] {
        let r = s.execute(cmd, &json!({"format": "pdf", "quality": 80, "outlineText": true})).unwrap();
        assert_eq!(
            notes(&r),
            ["`outlineText` was not used: PDF files don't read it", "`quality` was not used: PDF files don't read it"],
            "{cmd}: {r}"
        );
    }
    // The format's own options, the keys every export takes and null values get none.
    for p in [
        json!({"format": "jpg", "quality": 80, "scale": 2}),
        json!({"format": "ai", "compress": true, "compatibility": "1.7"}),
        json!({"format": "pdf", "quality": null, "selectedOnly": false, "includeArtboardFill": false, "useArtboards": true}),
        json!({"format": "svg", "outlineText": true, "svg": {"decimals": 2}}),
    ] {
        let r = s.execute("document.export", &p).unwrap();
        assert!(notes(&r).is_empty(), "{p}: {r}");
    }
    let r = s.execute("document.serialize", &json!({"format": "png", "compress": true, "marks": {"trim": true}, "svg": {"minify": true}})).unwrap();
    assert_eq!(
        notes(&r),
        [
            "`compress` was not used: PNG files don't read it",
            "`marks` was not used: PNG files don't read it",
            "`svg` was not used: PNG files don't read it"
        ],
        "{r}"
    );
    // The note names the kind of file written, as a save's does.
    let r = s.execute("document.export", &json!({"format": "ai", "pdfCompatible": false, "quality": 80})).unwrap();
    assert_eq!(notes(&r), ["`quality` was not used: non-PDF-compatible .ai files don't read it"], "{r}");
    let r = s.execute("document.export", &json!({"format": "pdf", "preserveEditing": false, "range": "1"})).unwrap();
    assert!(notes(&r).is_empty(), "{r}");
    let r = s.execute("document.export", &json!({"format": "vectorcraft", "artboard": 0})).unwrap();
    assert_eq!(notes(&r), ["`artboard` was not used: VectorCraft files don't read it"], "{r}");
}

/// A legacy `.ai` file reads its own options and the artboards to write, not the other `.ai`
/// options or the PDF options.
#[test]
fn a_legacy_ai_export_notes_the_options_of_the_other_ai_files() {
    let (mut s, notes) = (with_art(), unused);
    let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "compress": true, "marks": {"trim": true}})).unwrap();
    assert_eq!(
        notes(&r),
        ["`compress` was not used: legacy .ai (version 7) files don't read it", "`marks` was not used: legacy .ai (version 7) files don't read it"],
        "{r}"
    );
    let r =
        s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "outlineText": true, "hiddenObjects": "omit", "range": "1"})).unwrap();
    assert!(notes(&r).is_empty(), "{r}");
    let r = s.execute("document.export", &json!({"format": "ai", "aiVersion": "7", "useArtboards": false})).unwrap();
    assert!(notes(&r).is_empty(), "{r}");
}

/// The `.ai` files other than the legacy one don't read the legacy file's own options.
#[test]
fn a_pdf_compatible_ai_export_notes_the_legacy_options() {
    let (mut s, notes) = (with_art(), unused);
    let unread = json!({"format": "ai", "aiVersion": "pdf", "outlineText": true, "hiddenObjects": "omit", "transparentImages": "omit"});
    let r = s.execute("document.export", &unread).unwrap();
    assert_eq!(
        notes(&r),
        [
            "`hiddenObjects` was not used: PDF-compatible .ai files don't read it",
            "`outlineText` was not used: PDF-compatible .ai files don't read it",
            "`transparentImages` was not used: PDF-compatible .ai files don't read it"
        ],
        "{r}"
    );
}

/// `preserveEditing` is always on for a `.ai` file, so an export that gives it gets a note.
#[test]
fn an_ai_export_notes_preserve_editing() {
    let (mut s, notes) = (with_art(), unused);
    let r = s.execute("document.export", &json!({"format": "ai", "preserveEditing": false, "range": "1"})).unwrap();
    assert_eq!(notes(&r), ["`preserveEditing` was not used: PDF-compatible .ai files don't read it"], "{r}");
}

/// An export writes one file: only a save writes each artboard to a file of its own, so an export
/// notes `separateArtboards`, and the `range` that names those files for a native file.
#[test]
fn an_export_notes_the_options_that_only_a_save_reads() {
    let (mut s, notes) = (with_art(), unused);
    let r = s.execute("document.export", &json!({"format": "ai", "separateArtboards": true, "range": "1"})).unwrap();
    assert_eq!(notes(&r), ["`separateArtboards` was not used: PDF-compatible .ai files don't read it"], "{r}");
    for (format, label) in [("vectorcraft", "VectorCraft"), ("template", "VectorCraft Template")] {
        let r = s.execute("document.export", &json!({"format": format, "separateArtboards": true, "range": "1", "compress": true})).unwrap();
        assert_eq!(
            notes(&r),
            [format!("`range` was not used: {label} files don't read it"), format!("`separateArtboards` was not used: {label} files don't read it")],
            "{r}"
        );
    }
}

/// The legacy `.ai` options that the notes go by are the ones the `.ai` option table describes as
/// the legacy file's ("with aiVersion 7"), so an option added to the table is not noted as unread
/// on a legacy export by mistake.
#[test]
fn the_legacy_ai_options_are_the_ones_the_option_table_names() {
    let described: Vec<&str> = native::AI_OPTIONS.iter().filter(|o| o.description.starts_with("with aiVersion 7")).map(|o| o.name).collect();
    assert_eq!(described, legacy_ai::LEGACY_ONLY);
    for key in described.iter().chain(&ARTBOARD_PARAMS).chain(&["aiVersion", "useArtboards"]) {
        assert!(legacy_ai::reads(key), "{key}");
        assert!(native::AI_OPTIONS.iter().any(|o| o.name == *key), "{key} is not a .ai option");
    }
    for key in ["compress", "pdfCompatible", "separateArtboards", "editingData", "marks"] {
        assert!(!legacy_ai::reads(key), "{key}");
    }
}

#[test]
fn note_texts_give_the_losses_first_each_kind_in_order() {
    use super::encode::{Note, note_texts};
    let notes = [Note::setting("s1"), Note::loss("l1"), Note::setting("s2"), Note::loss("l2")];
    assert_eq!(note_texts(&notes), ["l1", "l2", "s1", "s2"]);
    assert_eq!(note_texts(&[Note::setting("s1"), Note::setting("s2")]), ["s1", "s2"]);
    assert!(note_texts(&[]).is_empty());
}

/// A save notes the `.ai` options its file doesn't read as an export does: a PDF-compatible file
/// doesn't read the legacy file's options or `preserveEditing`, and a legacy file reads its own
/// options only. The notes cover the options beside the path and in `options`.
#[test]
fn a_save_notes_the_ai_options_its_file_does_not_read() {
    let (mut s, notes) = (with_art(), unused);
    let r = s
        .execute("file.saveCopy", &json!({"format": "ai", "outlineText": true, "preserveEditing": false, "options": {"hiddenObjects": "omit"}}))
        .unwrap();
    assert_eq!(
        notes(&r),
        [
            "`outlineText` was not used: PDF-compatible .ai files don't read it",
            "`preserveEditing` was not used: PDF-compatible .ai files don't read it",
            "`options.hiddenObjects` was not used: PDF-compatible .ai files don't read it"
        ],
        "{r}"
    );
    let p = json!({"format": "ai", "aiVersion": "7", "compress": true, "marks": {"trim": true}, "options": {"pdfCompatible": false}});
    let r = s.execute("file.saveCopy", &p).unwrap();
    assert_eq!(
        notes(&r),
        [
            "`compress` was not used: legacy .ai (version 7) files don't read it",
            "`marks` was not used: legacy .ai (version 7) files don't read it",
            "`options.pdfCompatible` was not used: legacy .ai (version 7) files don't read it"
        ],
        "{r}"
    );
    // The file's own options get none.
    for p in [
        json!({"format": "ai", "aiVersion": "7", "outlineText": true, "options": {"hiddenObjects": "omit", "range": "1"}}),
        json!({"format": "ai", "compress": true, "marks": {"trim": true}, "options": {"editingData": false}}),
        json!({"format": "pdf", "marks": {"trim": true}, "preserveEditing": false}),
    ] {
        let r = s.execute("file.saveCopy", &p).unwrap();
        assert!(notes(&r).is_empty(), "{p}: {r}");
    }
}

/// A save notes an option beside the path that only another save format takes, as it notes one in
/// `options`.
#[test]
fn a_save_notes_an_option_beside_the_path_that_only_another_save_format_takes() {
    let (mut s, notes) = (with_art(), unused);
    let r = s.execute("file.saveCopy", &json!({"format": "vectorcraft", "marks": {"trim": true}, "svg": {"minify": true}})).unwrap();
    assert_eq!(notes(&r), ["`marks` was not used: VectorCraft files don't read it", "`svg` was not used: VectorCraft files don't read it"], "{r}");
}

/// The `.ai` options a save's file doesn't read keep the values the document's last save in that
/// format gave them, so a save from Save Options, which sends only the options the file reads,
/// leaves the other version's choices as they were.
#[test]
fn a_save_keeps_the_ai_options_its_file_does_not_read_from_the_last_save() {
    let mut s = with_art();
    let dir = tmp_dir("ai-kept");
    let path = dir.join("kept.ai").to_string_lossy().to_string();
    let value = |s: &mut Session, key: &str| s.execute("file.formatOptions", &json!({"format": "ai"})).unwrap()["options"][key]["value"].clone();
    s.execute("file.saveAs", &json!({"path": path, "format": "ai", "options": {"aiVersion": "7", "outlineText": true}})).unwrap();
    s.execute("file.saveAs", &json!({"path": path, "format": "ai", "options": {"aiVersion": "pdf", "editingData": false}})).unwrap();
    assert_eq!(value(&mut s, "outlineText"), json!(true));
    assert_eq!(value(&mut s, "editingData"), json!(false));
    s.execute("file.saveAs", &json!({"path": path, "format": "ai", "options": {"aiVersion": "7", "hiddenObjects": "omit"}})).unwrap();
    assert_eq!(value(&mut s, "editingData"), json!(false));
    // An option the request gives is the one saved.
    s.execute("file.saveAs", &json!({"path": path, "format": "ai", "options": {"aiVersion": "7", "outlineText": false}})).unwrap();
    assert_eq!(value(&mut s, "outlineText"), json!(false));
    // The kept options are neither written nor sent again: a plain save's options (which a retry
    // in another folder sends to Save As) hold only what the legacy file reads.
    for p in [json!({}), json!({"options": {"aiVersion": "7"}})] {
        let plan = save_plan(&s, SaveMode::Save, &p).unwrap();
        assert!(!plan.options.contains_key("editingData") && !plan.options.contains_key("compress"), "{:?}", plan.options);
        assert_eq!(plan.kept.get("editingData"), Some(&json!(false)));
        assert!(plan.notes.is_empty(), "{:?}", plan.notes);
        let retry = json!({"path": path, "format": "ai", "options": plan.options});
        let r = s.execute("file.saveAs", &retry).unwrap();
        assert!(!r["warnings"].to_string().contains("was not used"), "{r}");
        assert_eq!(value(&mut s, "editingData"), json!(false));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The first `.ai` save of a document whose own file is another format remembers only the options
/// it was given: nothing from that format's options is kept.
#[test]
fn a_first_ai_save_keeps_only_the_options_it_is_given() {
    let mut s = with_art();
    let dir = tmp_dir("ai-first");
    let native = dir.join("first.vectorcraft").to_string_lossy().to_string();
    let path = dir.join("first.ai").to_string_lossy().to_string();
    s.execute("file.saveAs", &json!({"path": native, "options": {"compress": false}})).unwrap();
    let plan = save_plan(&s, SaveMode::SaveAs, &json!({"path": path, "format": "ai", "options": {"aiVersion": "7"}})).unwrap();
    assert!(plan.kept.is_empty(), "{:?}", plan.kept);
    s.execute("file.saveAs", &json!({"path": path, "format": "ai", "options": {"aiVersion": "7"}})).unwrap();
    let o = s.execute("file.formatOptions", &json!({"format": "ai"})).unwrap();
    assert_eq!(o["options"]["compress"]["value"], json!(true), "{o}");
    std::fs::remove_dir_all(&dir).unwrap();
}
