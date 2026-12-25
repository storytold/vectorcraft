//! EPS export through the commands: the art's bounds or one file per artboard, flattened
//! transparency, previews, colours, options and the document the file carries.

use serde_json::{Value, json};

use super::*;

fn session(width: f64, height: f64, artboards: usize) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": width, "height": height, "artboards": artboards})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s
}

fn b64(v: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(v["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// The PostScript of an EPS file (behind its preview header, if any).
fn postscript(bytes: &[u8]) -> String {
    String::from_utf8(vectorcraft_eps::sections(bytes).unwrap().0.to_vec()).unwrap()
}

fn dsc(ps: &str, key: &str) -> Option<String> {
    let prefix = format!("%%{key}:");
    ps.lines().find_map(|l| l.strip_prefix(&prefix)).map(|v| v.trim().to_string())
}

/// The first value of TIFF tag `tag` (a short or a long, in the first directory).
fn tiff_tag(tiff: &[u8], tag: u16) -> Option<u32> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(tiff.get(at..at + 2)?.try_into().ok()?));
    let dir = u32::from_le_bytes(tiff.get(4..8)?.try_into().ok()?) as usize;
    let entry = (0..u16_at(dir)? as usize).map(|i| dir + 2 + i * 12).find(|e| u16_at(*e) == Some(tag))?;
    match u16_at(entry + 2)? {
        3 => u16_at(entry + 8).map(u32::from),
        _ => Some(u32::from_le_bytes(tiff.get(entry + 8..entry + 12)?.try_into().ok()?)),
    }
}

fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().unwrap().iter().map(|w| w.as_str().unwrap().to_string()).collect()
}

#[test]
fn eps_covers_the_art_y_up_from_the_first_artboard_with_a_preview_and_the_document() {
    let mut s = session(200.0, 200.0, 1);
    s.execute("shape.rectangle", &json!({"x": 50, "y": 60, "width": 100, "height": 40})).unwrap();
    let r = s.execute("document.export", &json!({"format": "eps"})).unwrap();
    assert_eq!(r["format"], "eps");
    let bytes = b64(&r);
    // The default TIFF preview sits behind the binary header.
    let (_, tiff) = vectorcraft_eps::sections(&bytes).unwrap();
    let preview = craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, tiff.unwrap())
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
        .unwrap();
    assert_eq!((preview.width(), preview.height()), (100, 40));
    let ps = postscript(&bytes);
    assert_eq!(dsc(&ps, "BoundingBox").as_deref(), Some("50 100 150 140"), "60..100 down is 100..140 up");
    assert_eq!(dsc(&ps, "LanguageLevel").as_deref(), Some("3"));
    assert!(ps.contains("[1 0 0 -1 0 200] cm"));
    // RGB documents are written in CMYK by default.
    assert!(!ps.contains(" rg\n") && ps.contains(" k\n"), "{ps}");
    // The document comes back whole, and so does a thumbnail.
    let native = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
    assert_eq!(native.layers[0].children().unwrap().len(), 1);
    assert!(vectorcraft_eps::thumbnail(&bytes).unwrap().starts_with(b"\x89PNG"));
    // Without the preview, thumbnail and CMYK: plain PostScript in RGB.
    let r = s.execute("document.exportEps", &json!({"previewFormat": "none", "thumbnails": false, "cmykPostScript": false, "level": 2})).unwrap();
    let bytes = b64(&r);
    assert!(bytes.starts_with(b"%!PS-Adobe-3.0 EPSF-3.0"));
    let ps = postscript(&bytes);
    assert!(ps.contains(" rg\n") && vectorcraft_eps::thumbnail(&bytes).is_none());
    assert_eq!(dsc(&ps, "LanguageLevel").as_deref(), Some("2"));
}

/// The bounding box of type with a 10 pt stroke ends half the weight past its letters: room for the
/// longest miter the stroke allows is not in it. Export Selection crops to the same art.
#[test]
fn the_bounding_box_of_stroked_type_ends_at_its_strokes() {
    let mut s = session(400.0, 300.0, 1);
    let id = s.execute("text.create", &json!({"x": 60, "y": 150, "text": "HOME", "size": 60})).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "style": "Bold"})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let rect = |v: &[f64]| craft_geom::Rect::new(v[0], v[1], v[2], v[3]);
    let boxes = |s: &mut Session| {
        let r = s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap();
        let eps: Vec<f64> = dsc(&postscript(&b64(&r)), "BoundingBox").unwrap().split(' ').map(|v| v.parse().unwrap()).collect();
        let r = s.execute("document.exportSelection", &json!({"format": "png"})).unwrap();
        let b: Vec<f64> = r["bounds"].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
        [rect(&eps), craft_geom::Rect::new(b[0], b[1], b[0] + b[2], b[1] + b[3])]
    };
    let letters = boxes(&mut s);
    s.execute("text.setStyle", &json!({"ids": [id], "stroke": "#000000", "strokeWidth": 10})).unwrap();
    // The sides of a bounding box are whole points.
    let (half, rounding) = (5.0, 1.5);
    for (what, (letters, stroked)) in ["EPS", "Export Selection"].into_iter().zip(letters.into_iter().zip(boxes(&mut s))) {
        let (least, most) = (letters.inflate(half - rounding, half - rounding), letters.inflate(half + rounding, half + rounding));
        assert!(stroked.contains_rect(least) && most.contains_rect(stroked), "{what}: {letters:?} became {stroked:?}");
    }
}

#[test]
fn use_artboards_writes_a_file_per_artboard_named_with_an_underscore() {
    let mut s = session(100.0, 100.0, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("shape.rectangle", &json!({"x": second + 10.0, "y": 10, "width": 30, "height": 30})).unwrap();
    let r = s.execute("document.export", &json!({"format": "eps", "useArtboards": true, "previewFormat": "none"})).unwrap();
    let files = r["files"].as_array().unwrap();
    let names: Vec<&str> = files.iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Untitled-1.eps", "Untitled-1_Artboard-1.eps", "Untitled-1_Artboard-2.eps"]);
    // The central file comes first: the whole document, bounded by the visible art of both artboards.
    let central = b64(&files[0]);
    assert_eq!(dsc(&postscript(&central), "BoundingBox").as_deref(), Some(format!("10 60 {} 90", second + 40.0).as_str()));
    let native = vectorcraft_format::load(&vectorcraft_eps::native(&central).unwrap()).unwrap();
    assert_eq!((native.artboards.len(), native.layers[0].children().unwrap().len()), (2, 2));
    for f in &files[1..] {
        let bytes = b64(f);
        let ps = postscript(&bytes);
        assert_eq!(dsc(&ps, "BoundingBox").as_deref(), Some("0 0 100 100"));
        // Each carries the document with its own artboard.
        let native = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
        assert_eq!(native.artboards.len(), 1);
    }
    // Named artboards, two or more, get the central file too.
    let r = s.execute("document.exportEps", &json!({"artboards": [1, 0], "previewFormat": "none"})).unwrap();
    let names: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Untitled-1.eps", "Untitled-1_Artboard-2.eps", "Untitled-1_Artboard-1.eps"]);
    // A range names the artboards (useArtboards implied); one file keeps the path's name.
    let r = s.execute("document.exportEps", &json!({"range": "2", "previewFormat": "none"})).unwrap();
    assert!(r.get("files").is_none());
    assert!(postscript(&b64(&r)).contains(&format!("[1 0 0 -1 {} 100] cm", -second)));
    // useArtboards: false writes one file of the visible art, even with artboards named.
    let r = s.execute("document.exportEps", &json!({"useArtboards": false, "artboards": [0, 1], "previewFormat": "none"})).unwrap();
    assert!(r.get("files").is_none());
    assert_eq!(dsc(&postscript(&b64(&r)), "BoundingBox").as_deref(), Some(format!("10 60 {} 90", second + 40.0).as_str()));
    assert!(s.execute("document.exportEps", &json!({"artboard": 5})).is_err());
    // Without art there is nothing to bound.
    let mut empty = session(100.0, 100.0, 1);
    assert!(empty.execute("document.exportEps", &json!({})).unwrap_err().to_string().contains("nothing to export"));
    // Artboards without art still get their files, but no central file.
    let mut empty = session(100.0, 100.0, 2);
    let r = empty.execute("document.exportEps", &json!({"useArtboards": true, "previewFormat": "none"})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
    // Named artboards without useArtboards get the same files.
    let r = empty.execute("document.exportEps", &json!({"range": "1-2", "previewFormat": "none"})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
}

#[test]
fn use_artboards_writes_the_central_file_beside_the_artboard_files() {
    let mut s = session(100.0, 100.0, 2);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let dir = std::env::temp_dir().join(format!("vc-epsboards-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("logo.eps").to_string_lossy().to_string();
    s.execute("document.exportEps", &json!({"path": path, "useArtboards": true, "previewFormat": "none"})).unwrap();
    let mut written: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    written.sort();
    assert_eq!(written, ["logo.eps", "logo_Artboard-1.eps", "logo_Artboard-2.eps"]);
    let central = std::fs::read(&path).unwrap();
    assert_eq!(dsc(&postscript(&central), "BoundingBox").as_deref(), Some("10 60 40 90"));
    let _ = std::fs::remove_dir_all(dir);
    // Export for Screens still writes one EPS per artboard, with no central file.
    let rows = json!({"formats": [{"format": "eps", "useArtboards": true}], "settings": {"eps": {"useArtboards": true}}});
    let r = s.execute("document.exportForScreens", &rows).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
}

#[test]
fn an_opacity_mask_in_a_symbol_instance_is_flattened() {
    let mut s = session(200.0, 200.0, 1);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let id = |v: Value| v["id"].as_u64().unwrap();
    let art = id(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 90, "height": 70})).unwrap());
    s.execute("paint.setFill", &json!({"color": "#808080"})).unwrap();
    let mask = id(s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 40, "height": 30})).unwrap());
    s.execute("select.set", &json!({"ids": [art, mask]})).unwrap();
    s.execute("transparency.makeOpacityMask", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [art]})).unwrap();
    s.execute("symbol.new", &json!({"name": "Masked", "keepArt": false})).unwrap();
    let opts = json!({"previewFormat": "none", "thumbnails": false, "cmykPostScript": false});
    let w = warnings(&s.execute("document.exportEps", &opts).unwrap());
    assert!(w.iter().any(|w| w.contains("flattened")), "the instance's mask is flattened: {w:?}");
    assert!(!w.iter().any(|w| w.contains("written opaque")), "the instance's mask is not written opaque: {w:?}");
}

#[test]
fn transparency_is_flattened_with_the_flattener_preset() {
    let mut s = session(200.0, 200.0, 1);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 100, "height": 100})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 100, "height": 100})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let opts = json!({"previewFormat": "none", "thumbnails": false, "cmykPostScript": false});
    let r = s.execute("document.exportEps", &opts).unwrap();
    let w = warnings(&r);
    assert!(w.iter().any(|w| w.contains("flattened")), "{w:?}");
    assert!(!w.iter().any(|w| w.contains("written opaque")), "nothing transparent reaches the writer: {w:?}");
    let ps = postscript(&b64(&r));
    // Flat regions: red alone, the half-transparent blue over red, and over white.
    let colours: Vec<&str> = ps.lines().filter(|l| l.ends_with(" rg")).collect();
    assert_eq!(colours, ["0.5 0.5 1 rg", "1 0 0 rg", "0.5 0 0.5 rg"], "{ps}");
    // The document is left as it was, and reopens with its transparency.
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.layers[0].children().unwrap().len(), 2);
    let native = vectorcraft_format::load(&vectorcraft_eps::native(&b64(&r)).unwrap()).unwrap();
    assert!(native.layers[0].children().unwrap().iter().any(|c| c.opacity < 1.0));
    // A saved preset by name; an unknown one is refused.
    s.execute("flattener.presets.save", &json!({"name": "All Raster", "balance": 0})).unwrap();
    let r = s.execute("document.exportEps", &json!({"flattenerPreset": "All Raster", "previewFormat": "none"})).unwrap();
    assert!(postscript(&b64(&r)).contains("image"), "rasterized");
    let e = s.execute("document.exportEps", &json!({"flattenerPreset": "Nope"})).unwrap_err().to_string();
    assert!(e.contains("preset"), "{e}");
}

/// A red rectangle under a blue one that is alone in a layer at the top of the document, in a
/// sublayer or in a group (`owner`). → the session and the id of what holds the blue rectangle.
fn blue_over_red(owner: &str) -> (Session, vectorcraft_doc::NodeId) {
    use std::sync::Arc;
    use vectorcraft_doc::{LayerColor, Node};
    let mut s = session(400.0, 200.0, 1);
    filled_rect(&mut s, [20.0, 20.0, 120.0, 120.0], "#ff0000");
    filled_rect(&mut s, [80.0, 60.0, 120.0, 100.0], "#0000ff");
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let id = doc.alloc_id();
    let members = Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap();
    let blue = members.pop().unwrap();
    let mut over = if owner == "group" { Node::group(id, vec![]) } else { Node::layer(id, "Over", LayerColor::Preset(1)) };
    over.children_mut().unwrap().push(blue);
    if owner == "layer" {
        doc.layers.push(Arc::new(over));
    } else {
        members.push(Arc::new(over));
    }
    (s, id)
}

/// The opacity of a layer at the top of the document is flattened as that of a sublayer or a group
/// with the same art is, and nothing is written opaque.
#[test]
fn the_opacity_of_a_top_layer_is_flattened_as_that_of_a_sublayer_or_group() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for owner in ["layer", "sublayer", "group"] {
        let (mut s, over) = blue_over_red(owner);
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(over).unwrap().opacity = 0.5;
        let (bytes, code, w) = flat_eps(&mut s, "medium");
        assert!(image_notes(&w).0 && !w.iter().any(|w| w.contains("written opaque")), "{owner}: {w:?}");
        let mut colors: Vec<&str> = code.lines().filter(|l| l.ends_with(" rg")).collect();
        colors.sort_unstable();
        assert_eq!(colors, ["0.5 0 0.5 rg", "0.5 0.5 1 rg", "1 0 0 rg"], "{owner}: {code}");
        // The document in the file keeps the opacity.
        let native = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
        assert!(native.any_node(|n| n.opacity == 0.5), "{owner}");
    }
}

/// The blend mode and the opacity mask of a layer at the top of the document print over the art of
/// the layer below as the document shows them.
#[test]
fn a_top_layer_prints_its_blend_mode_and_opacity_mask() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for kind in ["blend", "mask"] {
        let (mut s, over) = blue_over_red("layer");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let window = vectorcraft_doc::Node::path(
            doc.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(100.0, 80.0, 180.0, 150.0)),
            vectorcraft_doc::Appearance::basic(
                vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 255, 255)),
                vectorcraft_color::Paint::None,
                0.0,
            ),
        );
        let layer = doc.node_mut(over).unwrap();
        if kind == "mask" {
            layer.extras_mut().mask = Some(Box::new(vectorcraft_doc::OpacityMask::new(window, true)));
        } else {
            layer.blend = vectorcraft_color::BlendMode::Multiply;
        }
        let (bytes, _, w) = flat_eps(&mut s, "high");
        assert!(image_notes(&w).0 && !w.iter().any(|w| w.contains("written opaque")), "{kind}: {w:?}");
        // The edges of the two rectangles and of the mask are resampled.
        let near = |v: f64, edges: &[f64]| edges.iter().any(|e| (v - e).abs() < 2.0);
        let edge = |x: f64, y: f64| near(x, &[20.0, 80.0, 100.0, 140.0, 180.0, 200.0]) || near(y, &[20.0, 60.0, 80.0, 140.0, 150.0, 160.0]);
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(10.0, 10.0, 210.0, 170.0), edge);
        assert!(off <= 6, "{kind}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// A 300 × 160 pt rectangle at (20, 20) filled with a red-to-blue linear gradient (`end`: the
/// blue stop's opacity in percent).
fn gradient_rect(s: &mut Session, end: u32) -> u64 {
    let id = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 300, "height": 160})).unwrap()["id"].as_u64().unwrap();
    let stops = json!([{"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff", "opacity": end}]);
    s.execute("paint.setFill", &json!({"ids": [id], "gradient": {"kind": "linear", "stops": stops}})).unwrap();
    id
}

/// The EPS of the first artboard in RGB without preview or thumbnail, flattened with `preset`,
/// its page code without the comment lines, and the export's warnings.
fn flat_eps(s: &mut Session, preset: &str) -> (Vec<u8>, String, Vec<String>) {
    flat_eps_with(s, preset, json!({}))
}

/// The EPS, page code and warnings with extra export options.
fn flat_eps_with(s: &mut Session, preset: &str, extra: Value) -> (Vec<u8>, String, Vec<String>) {
    let mut opts = json!({"artboards": [0], "flattenerPreset": preset, "previewFormat": "none", "thumbnails": false, "cmykPostScript": false});
    opts.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
    let r = s.execute("document.exportEps", &opts).unwrap();
    let bytes = b64(&r);
    let code = postscript(&bytes).lines().filter(|l| !l.starts_with('%')).collect::<Vec<_>>().join("\n");
    (bytes, code, warnings(&r))
}

#[test]
fn selected_level2_eps_keeps_the_flattener_raster_fringe() {
    use vectorcraft_render::effects::stroke::with_trim_inner_lobes;

    for (x, trim, writes_image) in [(100.5, false, true), (100.5, true, true), (130.0, true, false)] {
        let mut s = session(100.0, 100.0, 1);
        s.execute("shape.rectangle", &json!({"x": x, "y": 30, "width": 12, "height": 12})).unwrap();
        s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
        let (_, _, warnings) = with_trim_inner_lobes(trim, || {
            flat_eps_with(&mut s, "medium", json!({"level": 2, "flattener": {"balance": 0, "lineArtPpi": 72, "gradientPpi": 72}}))
        });
        assert_eq!(warnings.iter().any(|w| w.contains("transparent image pixels are written white")), writes_image, "source x={x}, trim={trim}");
    }
}

/// The most any channel of a pixel inside `area` (but for those `edge` names) differs between the
/// document of `s` and what the EPS `bytes` prints, both drawn over white at 1 px per point, and
/// that pixel.
fn printed_difference(s: &Session, bytes: &[u8], area: craft_geom::Rect, edge: impl Fn(f64, f64) -> bool) -> (u8, (u32, u32)) {
    drawn_difference(s, &vectorcraft_eps::import_with(bytes, false).unwrap().document, area, edge)
}

/// [`printed_difference`] for a file read back as `back`.
fn drawn_difference(s: &Session, back: &vectorcraft_doc::Document, area: craft_geom::Rect, edge: impl Fn(f64, f64) -> bool) -> (u8, (u32, u32)) {
    let page = craft_geom::Rect::new(0.0, 0.0, 400.0, 200.0);
    let want = vectorcraft_render::Renderer::new().render_region(&s.doc().unwrap().doc, page, 1.0, true);
    let got = vectorcraft_render::Renderer::new().render_region(back, page, 1.0, true);
    let mut most = (0, (0, 0));
    for y in area.y0 as u32..area.y1 as u32 {
        for x in area.x0 as u32..area.x1 as u32 {
            if edge(f64::from(x) + 0.5, f64::from(y) + 0.5) {
                continue;
            }
            let (a, b) = (want.pixel(x, y), got.pixel(x, y));
            let off = a.iter().zip(&b).map(|(a, b)| a.abs_diff(*b)).fold(0, u8::max);
            if off > most.0 {
                most = (off, (x, y));
            }
        }
    }
    most
}

/// The translucent steps of a live blend are flattened as the canvas shows them, in EPS and in
/// PDF 1.3: they knock each other out when the blend knocks out or is neutral in a knockout group,
/// where the art below shows through the steps, and show through each other when it does not.
#[test]
fn the_steps_of_a_live_blend_are_flattened_as_on_the_canvas() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for (knockout, grouped) in [("on", false), ("off", false), ("neutral", true)] {
        let mut s = session(400.0, 200.0, 1);
        let mut square = |x: u32, width: u32, color: &str| {
            let id = s.execute("shape.rectangle", &json!({"x": x, "y": 40, "width": width, "height": 100})).unwrap()["id"].as_u64().unwrap();
            s.execute("paint.setFill", &json!({"ids": [id], "color": color})).unwrap();
            id
        };
        let below = square(10, 300, "#20c040");
        // The five steps between the keys move 30 pt each.
        let keys = [square(20, 80, "#ff0000"), square(200, 80, "#0000ff")];
        s.execute("object.setProps", &json!({"ids": [keys[1]], "opacity": 20})).unwrap();
        let blend = s.execute("object.blend.make", &json!({"ids": keys, "steps": 5})).unwrap()["id"].as_u64().unwrap();
        s.execute("transparency.set", &json!({"ids": [blend], "knockout": knockout})).unwrap();
        if grouped {
            let group = s.execute("object.group", &json!({"ids": [below, blend]})).unwrap()["id"].as_u64().unwrap();
            s.execute("transparency.set", &json!({"ids": [group], "knockout": "on"})).unwrap();
        }
        let (eps, _, _) = flat_eps(&mut s, "medium");
        let pdf = s.execute("document.exportPdf", &json!({"artboards": [0], "compatibility": "1.3", "preserveEditing": false})).unwrap();
        let files = [("EPS", vectorcraft_eps::import_with(&eps, false).unwrap().document), ("PDF 1.3", vectorcraft_pdf::import(&b64(&pdf)).unwrap())];
        // The sides of the steps are at multiples of 10 pt.
        let side = |x: f64, _: f64| (x % 10.0 - 5.0).abs() > 4.0;
        for (format, back) in files {
            let (off, at) = drawn_difference(&s, &back, craft_geom::Rect::new(24.0, 44.0, 276.0, 136.0), side);
            assert!(off <= 3, "{format}, knockout {knockout}, grouped {grouped}: colors {off}/255 off at {at:?}");
        }
    }
}

/// A gradient whose end stop is half transparent is written as a smooth shading of the colors it
/// shows over white, with no image, under the default preset and under High Resolution.
#[test]
fn a_gradient_with_a_transparent_stop_is_written_as_a_gradient() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for preset in ["medium", "high"] {
        let mut s = session(400.0, 200.0, 1);
        gradient_rect(&mut s, 50);
        let (bytes, code, w) = flat_eps(&mut s, preset);
        assert!(code.contains("shfill") && !code.contains("/ImageType"), "{preset}: {code}");
        assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{preset}: {w:?}");
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(24.0, 24.0, 316.0, 176.0), |_, _| false);
        assert!(off <= 3, "{preset}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// A half-transparent gradient prints over white even when Preserve Alpha is requested.
#[test]
fn eps_flattens_a_gradient_over_white_with_preserve_alpha() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let g = gradient_rect(&mut s, 100);
    s.execute("transparency.set", &json!({"ids": [g], "opacity": 50})).unwrap();
    for extra in [json!({}), json!({"flattener": {"preserveAlpha": true}})] {
        let (bytes, code, _) = flat_eps_with(&mut s, "high", extra.clone());
        assert!(code.contains("shfill") && !code.contains("/ImageType"), "{extra}: {code}");
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(24.0, 24.0, 316.0, 176.0), |_, _| false);
        assert!(off <= 3, "{extra}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// An opaque gradient under a half-transparent white circle is written as two smooth shadings, one
/// outside the circle and one of the lighter colors inside it, with no image.
#[test]
fn a_gradient_under_a_transparent_object_is_written_as_gradients() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    gradient_rect(&mut s, 100);
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 120, "y": 50, "width": 100, "height": 100})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    let (bytes, code, w) = flat_eps(&mut s, "medium");
    assert!(!code.contains("/ImageType") && code.matches("shfill").count() >= 2, "{code}");
    assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
    // Pixels the circle's edge crosses are drawn by both regions, each anti-aliased.
    let edge = |x: f64, y: f64| ((x - 170.0).hypot(y - 100.0) - 50.0).abs() < 2.0;
    let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(24.0, 24.0, 316.0, 176.0), edge);
    assert!(off <= 3, "the file prints colors {off}/255 off at {at:?}");
}

/// Where two gradients meet transparency the color depends on both, so that part is still an
/// image, and the export says gradients went into images.
#[test]
fn overlapping_gradients_with_transparency_are_still_an_image_with_a_warning() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    gradient_rect(&mut s, 100);
    let top = gradient_rect(&mut s, 100);
    s.execute("object.move", &json!({"ids": [top], "dx": 60, "dy": 0})).unwrap();
    s.execute("transparency.set", &json!({"ids": [top], "opacity": 50})).unwrap();
    let (_, code, w) = flat_eps(&mut s, "high");
    assert!(code.contains("/ImageType"), "{code}");
    assert!(w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
    // A gradient with a drop shadow is drawn as pixels with its shadow: the warning says so too.
    let mut s = session(400.0, 200.0, 1);
    let g = gradient_rect(&mut s, 100);
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [g]})).unwrap();
    let (_, code, w) = flat_eps(&mut s, "high");
    assert!(code.contains("/ImageType"), "{code}");
    assert!(w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
}

/// A hidden gradient inside a shadowed group adds no gradient rasterization warning.
#[test]
fn hidden_gradients_in_a_shadowed_group_give_no_gradient_warning() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let hidden = gradient_rect(&mut s, 100);
    let solid = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 300, "height": 160})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [solid], "color": "#ff0000"})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [hidden, solid]})).unwrap()["id"].as_u64().unwrap();
    s.execute("object.hide", &json!({"ids": [hidden]})).unwrap();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [group]})).unwrap();
    let (_, code, w) = flat_eps(&mut s, "high");
    assert!(code.contains("/ImageType"), "{code}");
    assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
}

#[test]
fn wholly_clipped_gradients_give_no_warning_when_everything_is_rasterized() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let gradient = gradient_rect(&mut s, 100);
    s.execute("object.move", &json!({"ids": [gradient], "dx": 100, "dy": 0})).unwrap();
    let solid = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [solid], "color": "#ff0000"})).unwrap();
    let clip = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].as_u64().unwrap();
    let group = s.execute("object.clippingMask.make", &json!({"ids": [gradient, solid, clip]})).unwrap()["id"].as_u64().unwrap();
    s.execute("transparency.set", &json!({"ids": [group], "opacity": 50})).unwrap();
    let out = s.execute("document.exportEps", &json!({"previewFormat": "none", "flattener": {"balance": 0, "clipComplexRegions": false}})).unwrap();
    let w = warnings(&out);
    assert!(postscript(&b64(&out)).contains("/ImageType"));
    assert!(!w.iter().any(|w| w == crate::cmd::flatten::GRADIENTS_RASTERIZED), "{w:?}");
}

/// A picture cropped by a clipping path, in a clip group at 80%, over a square that only the
/// hidden part of the picture covers: the file prints the square, and its image is as large as
/// the crop, with the default preset (a rectangle of image) and with High Resolution (an image
/// clipped to its regions).
#[test]
fn flattening_cropped_art_keeps_the_art_under_its_hidden_part() {
    use super::tests_pdfx::{Art, CROP, cropped, drawn, lost, shown_image_sizes};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for preset in ["medium", "high"] {
        let (mut s, _) = cropped("rgb", 400.0, Art::Image { see_through: false });
        s.execute("transparency.set", &json!({"opacity": 80})).unwrap();
        let canvas = drawn(&s.doc().unwrap().doc);
        let opts = json!({"artboards": [0], "flattenerPreset": preset, "previewFormat": "none", "thumbnails": false});
        let r = s.execute("document.exportEps", &opts).unwrap();
        // What the file prints, not the document it carries.
        let back = vectorcraft_eps::import_with(&b64(&r), false).unwrap().document;
        assert_eq!(lost(&canvas, &drawn(&back)), 0, "{preset}: art went missing");
        let sizes = shown_image_sizes(&back);
        assert!(!sizes.is_empty() && sizes.iter().all(|(w, h)| *w <= CROP[2] + 1.0 && *h <= CROP[3] + 1.0), "{preset}: the images show {sizes:?}");
    }
}

/// A red PNG `w` by `h` pixels whose alpha at column x is `alpha(x)`.
fn red_png(w: u32, h: u32, alpha: impl Fn(u32) -> u8) -> Vec<u8> {
    let pixels = (0..h).flat_map(|_| (0..w).flat_map(|x| [220, 20, 40, alpha(x)])).collect();
    let layout = craft_image_codecs::ChannelLayout::Rgba;
    let img = craft_image_codecs::Image::from_raw(w, h, layout, craft_image_codecs::SampleType::U8, pixels).unwrap();
    craft_image_codecs::encode(&img, craft_image_codecs::Format::Png, &Default::default()).unwrap()
}

/// The alpha of a 120 pixel wide image that fades from opaque on the left to nearly clear.
fn fade(x: u32) -> u8 {
    250 - 2 * x as u8
}

/// Places `png` over (40, 40)–(160, 100), above a yellow rectangle `under` (x, y, width, height).
/// → the image's id.
fn image_over_yellow(s: &mut Session, png: &[u8], under: [f64; 4]) -> u64 {
    filled_rect(s, under, "#ffdd00");
    place_red(s, png, [40.0, 40.0, 120.0, 60.0])
}

/// A rectangle (x, y, width, height) filled with `color`, not selected.
fn filled_rect(s: &mut Session, [x, y, width, height]: [f64; 4], color: &str) {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": color})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
}

/// A rectangle (x, y, width, height) without fill and stroke, not selected.
fn unpainted_rect(s: &mut Session, [x, y, width, height]: [f64; 4]) {
    let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.node_mut(vectorcraft_doc::NodeId(id)).unwrap().appearance = Default::default();
    s.execute("select.none", &json!({})).unwrap();
}

/// Places `png` over `rect` (x, y, width, height). → its id.
fn place_red(s: &mut Session, png: &[u8], rect: [f64; 4]) -> u64 {
    let placed = json!({"name": "red.png", "dataBase64": vectorcraft_format::base64_encode(png), "rect": rect});
    s.execute("file.place", &placed).unwrap();
    let doc = &s.doc().unwrap().doc;
    let mut image = None;
    doc.layers.iter().for_each(|l| {
        l.walk(&mut |n| {
            if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
                image = Some(n.id.0);
            }
        });
    });
    image.unwrap()
}

/// Whether a warning says transparency was flattened, and whether one says that image pixels were
/// written white or over white.
fn image_notes(w: &[String]) -> (bool, bool) {
    (w.iter().any(|w| w.contains("transparency is flattened")), w.iter().any(|w| w.contains("image pixels are written")))
}

/// #14641: the art under an image that fades out shows through it at both language levels, and the
/// document in the file keeps the image as placed.
#[test]
fn a_fading_image_shows_the_art_under_it() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let png = red_png(120, 60, fade);
    for (level, preset) in [(2, "medium"), (2, "high"), (3, "medium"), (3, "high")] {
        let mut s = session(400.0, 200.0, 1);
        image_over_yellow(&mut s, &png, [20.0, 20.0, 200.0, 120.0]);
        let (bytes, _, w) = flat_eps_with(&mut s, preset, json!({"level": level}));
        assert_eq!(image_notes(&w), (true, false), "level {level}, {preset}: {w:?}");
        let edge = |x: f64, y: f64| (x - 40.0).abs() < 2.0 || (x - 160.0).abs() < 2.0 || (y - 40.0).abs() < 2.0 || (y - 100.0).abs() < 2.0;
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(24.0, 24.0, 216.0, 136.0), edge);
        assert!(off <= 6, "level {level}, {preset}: the file prints colors {off}/255 off at {at:?}");
        let native = vectorcraft_format::load(&vectorcraft_eps::native(&bytes).unwrap()).unwrap();
        assert!(native.images.values().any(|b| *b.bytes == png), "level {level}, {preset}: the document lost its image");
    }
}

/// Art under a fading image that only the fill of its layer paints is still in the file.
#[test]
fn a_fading_image_over_art_painted_by_its_layer_keeps_that_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    unpainted_rect(&mut s, [20.0, 20.0, 60.0, 120.0]);
    place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let yellow = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 221, 0));
    std::sync::Arc::make_mut(&mut doc.layers[0]).appearance = vectorcraft_doc::Appearance::basic(yellow, vectorcraft_color::Paint::None, 0.0).into();
    let (bytes, _, _) = flat_eps(&mut s, "medium");
    let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(22.0, 22.0, 38.0, 138.0), |_, _| false);
    assert!(off <= 6, "the file prints colors {off}/255 off at {at:?}");
}

/// Art that only the fill of its layer paints stays under a half-opaque object of the same layer or
/// of the layer above, and shows through it.
#[test]
fn a_half_opaque_object_over_art_painted_by_its_layer_keeps_that_art() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for layer_above in [false, true] {
        let mut s = session(400.0, 200.0, 1);
        unpainted_rect(&mut s, [20.0, 20.0, 60.0, 120.0]);
        filled_rect(&mut s, [40.0, 40.0, 120.0, 60.0], "#dc1428");
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut above = vectorcraft_doc::Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
        let layer = std::sync::Arc::make_mut(&mut doc.layers[0]);
        let yellow = vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 221, 0));
        let mut fill = vectorcraft_doc::Appearance::basic(yellow, vectorcraft_color::Paint::None, 0.0);
        fill.set_contents_at(1);
        layer.appearance = fill.into();
        let members = layer.children_mut().unwrap();
        std::sync::Arc::make_mut(members.last_mut().unwrap()).opacity = 0.5;
        if layer_above {
            *above.children_mut().unwrap() = vec![members.pop().unwrap()];
            doc.layers.push(std::sync::Arc::new(above));
        }
        let (bytes, _, w) = flat_eps(&mut s, "medium");
        assert!(image_notes(&w).0, "layer above {layer_above}: {w:?}");
        for area in [[22.0, 22.0, 38.0, 138.0], [44.0, 44.0, 76.0, 96.0]] {
            let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(area[0], area[1], area[2], area[3]), |_, _| false);
            assert!(off <= 6, "layer above {layer_above}: the file prints colors {off}/255 off at {at:?}");
        }
    }
}

/// The flattener preset of a PostScript job flattens an image with see-through pixels with the art
/// under it, one with only clear pixels at Level 2 alone. A PDF job keeps both images.
#[test]
fn postscript_printing_flattens_a_see_through_image_over_art() {
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use vectorcraft_eps::Level;
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let fading = red_png(120, 60, fade);
    let clear = red_png(120, 60, |x| if x < 60 { 255 } else { 0 });
    for (name, png, level, flattened) in [
        ("fading", &fading, Some(Level::Three), true),
        ("fading", &fading, Some(Level::Two), true),
        ("fading", &fading, None, false),
        ("clear", &clear, Some(Level::Three), false),
        ("clear", &clear, Some(Level::Two), true),
        ("clear", &clear, None, false),
    ] {
        let mut s = session(400.0, 200.0, 1);
        let image = image_over_yellow(&mut s, png, [20.0, 20.0, 200.0, 120.0]);
        let doc = &s.doc().unwrap().doc;
        let vectorcraft_doc::NodeKind::Image(placed) = &doc.node(vectorcraft_doc::NodeId(image)).unwrap().kind else { panic!("the placed image") };
        let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
        let mut notes = PreparedNotes::default();
        let format = level.map_or(JobFormat::Pdf(Default::default()), JobFormat::PostScript);
        let prepared = prepare_noting("file.print", doc, &set, &[], false, format, &mut notes).unwrap().unwrap();
        let kept = prepared.any_node(|n| matches!(&n.kind, vectorcraft_doc::NodeKind::Image(im) if im.key == placed.key));
        assert_eq!((kept, notes.images_flattened), (!flattened, flattened), "{name}, {level:?}");
    }
}

/// `file.print` to PostScript takes the language level into account and says when an image was
/// flattened. An image over bare paper is written over white with its own pixels.
#[test]
fn a_postscript_job_says_when_a_see_through_image_is_flattened() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let fading = red_png(120, 60, fade);
    let clear = red_png(120, 60, |x| if x < 60 { 255 } else { 0 });
    let over = [20.0, 20.0, 200.0, 120.0];
    let beside = [220.0, 20.0, 40.0, 40.0];
    for (png, under, level, expected) in [
        (&fading, over, 3, (true, false)),
        (&fading, over, 2, (true, false)),
        (&fading, beside, 3, (false, true)),
        (&clear, over, 3, (false, false)),
        (&clear, over, 2, (true, false)),
    ] {
        let mut s = session(400.0, 200.0, 1);
        image_over_yellow(&mut s, png, under);
        let r = s.execute("file.print", &json!({"format": "postscript", "level": level})).unwrap();
        assert_eq!(image_notes(&warnings(&r)), expected, "level {level}, {under:?}: {r}");
    }
}

/// A PostScript job reports a flattened image for a pattern fill whose tile image is see-through
/// only when the fill is expanded. A scaled fill whose tile also holds a symbol instance is not.
#[test]
fn a_postscript_job_reports_pattern_tile_images_only_when_the_fill_is_expanded() {
    use crate::cmd::printadvanced::{JobFormat, PreparedNotes, prepare_noting};
    use vectorcraft_doc::{Node, NodeId, NodeKind};
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let tile = vectorcraft_format::base64_encode(&red_png(32, 32, |_| 100));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200" viewBox="0 0 400 200"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="32" height="32"><image width="32" height="32" xlink:href="data:image/png;base64,{tile}"/></pattern></defs><rect x="32" y="32" width="128" height="96" fill="url(#p)"/></svg>"##
    );
    for (symbol, reported) in [(false, true), (true, false)] {
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "p.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut shape = None;
        doc.walk(|n| {
            if matches!(n.appearance.fill_paint(), vectorcraft_color::Paint::Pattern { .. }) {
                shape = Some(n.id);
            }
        });
        let shape = doc.node_mut(shape.expect("the filled shape")).unwrap();
        let vectorcraft_color::Paint::Pattern { pattern, .. } = shape.appearance.fill_paint() else { panic!("the pattern fill") };
        shape.appearance.set_fill(vectorcraft_color::Paint::Pattern { pattern, xf: kurbo::Affine::scale(2.0) });
        if symbol {
            let instance = Node::new(NodeId(0), NodeKind::SymbolInstance { symbol: "Mark".into(), xf: Default::default() });
            doc.patterns[0].art.push(std::sync::Arc::new(instance));
        }
        let set = serde_json::from_value(json!({"advanced": {"flattenerPreset": "medium"}})).unwrap();
        let mut notes = PreparedNotes::default();
        prepare_noting("file.print", doc, &set, &[], false, JobFormat::PostScript(vectorcraft_eps::Level::Three), &mut notes).unwrap();
        assert_eq!(notes.images_flattened, reported, "symbol {symbol}");
    }
}

/// Where a fading image reaches past the art under it, it fades into the white paper, also with a
/// preset that has Anti-alias off.
#[test]
fn a_fading_image_keeps_its_fade_past_the_art_under_it() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for preset in ["medium", "high"] {
        let mut s = session(400.0, 200.0, 1);
        image_over_yellow(&mut s, &red_png(120, 60, fade), [20.0, 20.0, 60.0, 120.0]);
        let (bytes, _, w) = flat_eps(&mut s, preset);
        assert!(image_notes(&w).0, "{preset}: {w:?}");
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(84.0, 44.0, 156.0, 96.0), |_, _| false);
        assert!(off <= 6, "{preset}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// An image whose pixels are opaque or clear keeps its pixels and its mask at Level 3. Level 2 has
/// no such mask, so the image is flattened with the art its clear pixels show.
#[test]
fn an_image_with_clear_pixels_is_masked_at_level_3_and_flattened_at_level_2() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let png = red_png(120, 60, |x| if x < 60 { 255 } else { 0 });
    for level in [2, 3] {
        let mut s = session(400.0, 200.0, 1);
        image_over_yellow(&mut s, &png, [20.0, 20.0, 200.0, 120.0]);
        let (bytes, code, w) = flat_eps_with(&mut s, "medium", json!({"level": level}));
        assert_eq!(image_notes(&w), (level == 2, false), "level {level}: {w:?}");
        assert_eq!(code.contains("/MaskColor") && code.contains("/Width 120"), level == 3, "level {level}: {code}");
        let edge = |x: f64, _: f64| (x - 100.0).abs() < 2.0;
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(44.0, 44.0, 156.0, 96.0), edge);
        assert!(off <= 6, "level {level}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// A fading image with no art under it is written with its own pixels over white, on its own, in a
/// clip group, in a symbol, below other art and over a path without fill and stroke.
#[test]
fn a_fading_image_with_nothing_under_it_is_not_flattened() {
    for case in ["alone", "clipped", "symbol", "below other art", "over an unpainted path"] {
        let mut s = session(400.0, 200.0, 1);
        // The art beside the image doesn't touch it.
        filled_rect(&mut s, [220.0, 20.0, 40.0, 40.0], "#ffdd00");
        if case == "over an unpainted path" {
            unpainted_rect(&mut s, [30.0, 30.0, 140.0, 80.0]);
        }
        let image = place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
        match case {
            "clipped" => {
                let clip = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap();
                s.execute("object.clippingMask.make", &json!({"ids": [image, clip]})).unwrap();
            }
            "symbol" => {
                s.execute("symbol.new", &json!({"name": "Mark", "ids": [image]})).unwrap();
            }
            "below other art" => filled_rect(&mut s, [60.0, 60.0, 50.0, 10.0], "#0000ff"),
            _ => {}
        }
        // Outlining a stroke elsewhere doesn't count as flattening the image either.
        s.execute("select.none", &json!({})).unwrap();
        let stroked = s.execute("shape.rectangle", &json!({"x": 300, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setStroke", &json!({"ids": [stroked], "color": "#000000"})).unwrap();
        let (_, code, w) = flat_eps_with(&mut s, "medium", json!({"flattener": {"strokesToOutlines": true}}));
        assert_eq!(image_notes(&w), (false, true), "{case}: {w:?}");
        assert!(code.contains("/Width 120"), "{case}: {code}");
    }
}

/// Clipped art under a fading image counts only where its clipping path shows it, in a clip group
/// and in a clipping layer. A bar that meets the clipped art and the image keeps them in one group.
/// Where a flattened image reaches past the shown part it keeps its fade, whose pixels are written
/// over white with the warning. With art under all of it, none are.
#[test]
fn a_fading_image_beside_the_shown_part_of_clipped_art_is_not_flattened() {
    use std::sync::Arc;
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let rect = |s: &mut Session, x: f64, y: f64, width: f64, height: f64| {
        let id = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": width, "height": height})).unwrap()["id"].as_u64().unwrap();
        s.execute("paint.setFill", &json!({"ids": [id], "color": "#ffdd00"})).unwrap();
        id
    };
    // The image goes from 20 to 140 pt past the left edge of the shown part.
    let shown_parts = [(10.0, false, true), (60.0, true, true), (160.0, true, false)];
    for (layer, (shown, flattened, over_white)) in [false, true].into_iter().flat_map(|layer| shown_parts.map(|part| (layer, part))) {
        let mut s = session(400.0, 200.0, 1);
        let art = rect(&mut s, 20.0, 20.0, 200.0, 120.0);
        let clip = rect(&mut s, 20.0, 20.0, shown, 120.0);
        let clipped = s.execute("object.clippingMask.make", &json!({"ids": [art, clip]})).unwrap()["id"].as_u64().unwrap();
        s.execute("select.none", &json!({})).unwrap();
        let bar = rect(&mut s, 25.0, 20.0, 30.0, 19.0);
        s.execute("select.none", &json!({})).unwrap();
        let image = place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
        if layer {
            let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let mut above = vectorcraft_doc::Node::layer(doc.alloc_id(), "Above", vectorcraft_doc::LayerColor::Preset(1));
            let below = Arc::make_mut(&mut doc.layers[0]);
            let members = below.children_mut().unwrap();
            *above.children_mut().unwrap() = members.split_off(1);
            let mut group = members.pop().unwrap();
            *members = std::mem::take(Arc::make_mut(&mut group).children_mut().unwrap());
            below.set_clips(true);
            doc.layers.push(Arc::new(above));
        } else {
            s.execute("object.group", &json!({"ids": [clipped, bar, image]})).unwrap();
        }
        let (_, code, w) = flat_eps(&mut s, "medium");
        assert_eq!(image_notes(&w), (flattened, over_white), "clipping layer {layer}, {shown} pt shown: {w:?}");
        assert_eq!(code.contains("/Width 120 "), !flattened, "clipping layer {layer}, {shown} pt shown: {code}");
    }
}

/// A canceled export stops looking for see-through images.
#[test]
fn a_canceled_export_stops_at_the_images() {
    let mut s = session(400.0, 200.0, 1);
    place_red(&mut s, &red_png(120, 60, fade), [40.0, 40.0, 120.0, 60.0]);
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let doc = &s.doc().unwrap().doc;
    let found = vectorcraft_doc::cancel::scope(&token, None, || crate::cmd::flatten::OverWhite::of(doc, true));
    assert!(matches!(found, Err(crate::EngineError::Cancelled)));
}

/// At Level 2, which writes clear pixels white, flattening two images that a bar joins leaves the
/// art in the space between them uncovered.
#[test]
fn flattening_images_at_level_2_leaves_the_art_between_them() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    filled_rect(&mut s, [100.0, 100.0, 40.0, 30.0], "#00aa00");
    filled_rect(&mut s, [60.0, 60.0, 160.0, 6.0], "#ffdd00");
    let png = red_png(40, 40, |x| if x < 20 { 255 } else { 0 });
    place_red(&mut s, &png, [40.0, 40.0, 40.0, 40.0]);
    place_red(&mut s, &png, [200.0, 60.0, 80.0, 80.0]);
    let (bytes, _, w) = flat_eps_with(&mut s, "medium", json!({"level": 2}));
    assert!(image_notes(&w).0, "{w:?}");
    let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(102.0, 102.0, 138.0, 128.0), |_, _| false);
    assert!(off <= 6, "the file prints colors {off}/255 off at {at:?}");
}

/// The art under a see-through image shows when the image is in a clip group or a symbol.
#[test]
fn a_see_through_image_in_a_clip_group_or_a_symbol_shows_the_art_under_it() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for symbol in [false, true] {
        let mut s = session(400.0, 200.0, 1);
        let image = image_over_yellow(&mut s, &red_png(120, 60, |_| 128), [20.0, 20.0, 200.0, 120.0]);
        if symbol {
            s.execute("symbol.new", &json!({"name": "Mark", "ids": [image]})).unwrap();
        } else {
            let clip = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 140, "height": 80})).unwrap()["id"].as_u64().unwrap();
            s.execute("object.clippingMask.make", &json!({"ids": [image, clip]})).unwrap();
        }
        let (bytes, _, w) = flat_eps(&mut s, "medium");
        assert_eq!(image_notes(&w), (true, false), "symbol {symbol}: {w:?}");
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(44.0, 44.0, 156.0, 96.0), |_, _| false);
        assert!(off <= 6, "symbol {symbol}: the file prints colors {off}/255 off at {at:?}");
    }
}

/// The art under a pattern fill shows through the see-through image in its tile, and in a symbol
/// the image's pale color stays with a preset that has Anti-alias off.
#[test]
fn a_see_through_image_in_a_pattern_tile_shows_the_art_under_it() {
    let _g = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let tile = vectorcraft_format::base64_encode(&red_png(32, 32, |_| 100));
    let yellow = r##"<rect x="32" y="32" width="128" height="96" fill="#ffdd00"/>"##;
    for (under, preset, symbol) in [(yellow, "medium", false), ("", "high", true)] {
        let svg = format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200" viewBox="0 0 400 200"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="32" height="32"><image width="32" height="32" xlink:href="data:image/png;base64,{tile}"/></pattern></defs>{under}<rect x="32" y="32" width="128" height="96" fill="url(#p)"/></svg>"##
        );
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "p.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
        if symbol {
            s.execute("select.all", &json!({})).unwrap();
            s.execute("symbol.new", &json!({"name": "Mark"})).unwrap();
        }
        let (bytes, _, w) = flat_eps(&mut s, preset);
        assert!(image_notes(&w).0, "symbol {symbol}: {w:?}");
        // Tiles meet every 32 points.
        let seam = |x: f64, y: f64| [x, y].iter().any(|v| (v + 2.0) % 32.0 < 4.0);
        let (off, at) = printed_difference(&s, &bytes, craft_geom::Rect::new(36.0, 36.0, 156.0, 124.0), seam);
        assert!(off <= 6, "symbol {symbol}: the file prints colors {off}/255 off at {at:?}");
    }
}

#[test]
fn overprints_are_kept_or_discarded() {
    let mut s = session(100.0, 100.0, 1);
    let id = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap()["id"].as_u64().unwrap();
    s.execute("paint.setFill", &json!({"ids": [id], "color": {"c": 100, "m": 0, "y": 0, "k": 0}})).unwrap();
    s.execute("attributes.set", &json!({"ids": [id], "overprintFill": true})).unwrap();
    let kept = postscript(&b64(&s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap()));
    assert!(kept.contains("true op\n"), "{kept}");
    let dropped = postscript(&b64(&s.execute("document.exportEps", &json!({"previewFormat": "none", "overprints": "discard"})).unwrap()));
    assert!(!dropped.contains("true op"));

    // A white fill or stroke that overprints knocks out with Discard White Overprint (on by
    // default), and overprints without it, as in PDF export.
    let white = json!({"c": 0, "m": 0, "y": 0, "k": 0});
    let filled = [json!({"ids": [id], "color": white}), json!({"ids": [id], "none": true})];
    let stroked = [json!({"ids": [id], "none": true}), json!({"ids": [id], "color": white})];
    for (i, [fill, stroke]) in [filled, stroked].iter().enumerate() {
        s.execute("paint.setFill", fill).unwrap();
        s.execute("paint.setStroke", stroke).unwrap();
        s.execute("attributes.set", &json!({"ids": [id], "overprintFill": i == 0, "overprintStroke": i == 1})).unwrap();
        s.execute("document.setup", &json!({"discardWhiteOverprint": true})).unwrap();
        let knocked_out = postscript(&b64(&s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap()));
        assert!(!knocked_out.contains("true op"), "{i}: {knocked_out}");
        s.execute("document.setup", &json!({"discardWhiteOverprint": false})).unwrap();
        let overprinted = postscript(&b64(&s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap()));
        assert!(overprinted.contains("true op\n"), "{i}: {overprinted}");
    }
}

#[test]
fn placed_images_are_written_and_previews_are_black_and_white_on_request() {
    let mut s = super::tests_svg::image_session();
    let r = s.execute("document.exportEps", &json!({"previewFormat": "tiffBw", "level": 2})).unwrap();
    let bytes = b64(&r);
    let ps = postscript(&bytes);
    assert!(ps.contains("/RunLengthDecode filter >> image"), "{ps}");
    let tiff = vectorcraft_eps::sections(&bytes).unwrap().1.unwrap();
    // A bilevel TIFF: one sample of one bit, white is zero.
    assert!(tiff.starts_with(b"II*\0"));
    assert_eq!((tiff_tag(tiff, 258), tiff_tag(tiff, 277), tiff_tag(tiff, 262)), (Some(1), Some(1), Some(0)));
    let l3 = postscript(&b64(&s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap()));
    assert!(l3.contains("/FlateDecode filter >> image"));
}

/// The PNG thumbnail of an EPS file, decoded.
fn thumbnail_png(bytes: &[u8]) -> image::RgbaImage {
    let png = vectorcraft_eps::thumbnail(bytes).expect("a thumbnail");
    craft_image_codecs::decode_as(craft_image_codecs::Format::Png, &png)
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

/// The TIFF preview of an EPS file, decoded.
pub(super) fn preview_tiff(bytes: &[u8]) -> image::RgbaImage {
    let tiff = vectorcraft_eps::sections(bytes).unwrap().1.expect("a preview");
    craft_image_codecs::decode_as(craft_image_codecs::Format::Tiff, tiff)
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

/// The size of a thumbnail render of the rect an EPS file's preview shows (its bounding box).
fn thumbnail_size(bytes: &[u8]) -> (u32, u32) {
    let b: Vec<f64> = dsc(&postscript(bytes), "BoundingBox").unwrap().split(' ').map(|v| v.parse().unwrap()).collect();
    let rect = craft_geom::Rect::new(b[0], b[1], b[2], b[3]);
    let long = rect.width().max(rect.height());
    vectorcraft_render::raster_size(rect, if long > 128.0 { 128.0 / long } else { 1.0 }).unwrap()
}

/// The thumbnail is the color preview made smaller, the area average of its pixels at the size a
/// 128 px render has, not a second render of the document; it shows the same picture as one.
#[test]
fn the_thumbnail_is_made_from_the_preview() {
    let mut s = session(1000.0, 700.0, 1);
    s.execute("paint.setFill", &json!({"color": "#2060c0"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 37.3, "y": 41.9, "width": 811.7, "height": 563.1})).unwrap();
    let r = s.execute("document.exportEps", &json!({"useArtboards": true, "previewFormat": "tiffColor", "transparentPreview": false})).unwrap();
    let bytes = b64(&r);
    let preview = preview_tiff(&bytes);
    assert_eq!(preview.dimensions(), (1000, 700));
    let thumb = thumbnail_png(&bytes);
    assert_eq!(thumb.dimensions(), (128, 90));
    // An opaque preview's straight pixels are its premultiplied ones.
    let shown = vectorcraft_render::Rendered { width: 1000, height: 700, pixels: preview.into_raw() };
    assert!(thumb.as_raw() == &shown.area_resized(128, 90).unwrap().pixels, "the thumbnail isn't the preview made smaller");
    let doc = &s.doc().unwrap().doc;
    let fresh = vectorcraft_render::Renderer::new().render_region(doc, craft_geom::Rect::new(0.0, 0.0, 1000.0, 700.0), 0.128, true);
    let mut diffs: Vec<u8> = thumb.as_raw().iter().zip(&fresh.pixels).map(|(a, b)| a.abs_diff(*b)).collect();
    diffs.sort_unstable();
    let mean = diffs.iter().map(|d| f64::from(*d)).sum::<f64>() / diffs.len() as f64;
    let p95 = diffs[diffs.len() * 95 / 100];
    assert!(mean <= 8.0 && p95 <= 32, "mean {mean}, 95th percentile {p95}");
}

/// A thumbnail is opaque color on white whatever the preview: a transparent color preview's, and a
/// black-and-white preview's, which keeps the art's colors.
#[test]
fn thumbnails_of_transparent_and_black_and_white_previews_are_opaque_color() {
    let mut s = session(400.0, 200.0, 1);
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 200, "height": 200})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let fresh = vectorcraft_render::Renderer::new().render_region(doc, craft_geom::Rect::new(0.0, 0.0, 400.0, 200.0), 0.32, true);
    let red: [u8; 4] = fresh.pixels[(32 * 128 + 10) * 4..][..4].try_into().unwrap();
    for preview in ["tiffColor", "tiffBw"] {
        let r = s.execute("document.exportEps", &json!({"useArtboards": true, "previewFormat": preview})).unwrap();
        let thumb = thumbnail_png(&b64(&r));
        assert_eq!(thumb.dimensions(), (128, 64), "{preview}");
        assert_eq!(thumb.get_pixel(10, 32).0, red, "{preview}");
        assert_eq!(thumb.get_pixel(120, 32).0, [255, 255, 255, 255], "{preview}");
        assert_eq!(thumb.pixels().len(), 128 * 64, "{preview}");
        assert!(thumb.pixels().all(|p| p[3] == 255), "{preview}");
    }
}

/// A page that fits in a thumbnail gets its preview's own pixels, unresampled.
#[test]
fn a_small_page_s_thumbnail_is_its_preview() {
    let mut s = session(100.0, 60.0, 1);
    s.execute("shape.ellipse", &json!({"x": 10.5, "y": 7.25, "width": 70, "height": 41})).unwrap();
    let bytes = b64(&s.execute("document.exportEps", &json!({"useArtboards": true, "transparentPreview": false})).unwrap());
    let thumb = thumbnail_png(&bytes);
    assert_eq!(thumb.dimensions(), (100, 60));
    assert!(thumb == preview_tiff(&bytes), "the thumbnail isn't the preview");
}

/// Every file has a thumbnail at the size a thumbnail render has, with any page shape, on Save
/// too and without a preview; with thumbnails off there is none.
#[test]
fn every_file_s_thumbnail_has_the_thumbnail_size() {
    let mut s = session(333.3, 77.7, 2);
    let second = s.doc().unwrap().doc.artboards[1].rect.x0;
    s.execute("shape.rectangle", &json!({"x": 3.7, "y": 5.1, "width": 300, "height": 61.3})).unwrap();
    s.execute("shape.ellipse", &json!({"x": second + 1.0, "y": 2.0, "width": 20, "height": 70})).unwrap();
    for preview in ["tiffColor", "tiffBw", "none"] {
        let r = s.execute("document.exportEps", &json!({"useArtboards": true, "previewFormat": preview})).unwrap();
        let files = r["files"].as_array().unwrap();
        assert_eq!(files.len(), 3);
        for f in files {
            let bytes = b64(f);
            assert_eq!(thumbnail_png(&bytes).dimensions(), thumbnail_size(&bytes), "{preview} {}", f["name"]);
        }
    }
    assert_eq!(thumbnail_size(&b64(&s.execute("document.exportEps", &json!({"range": "1"})).unwrap())), (128, 30));
    let saved = b64(&s.execute("document.save", &json!({"format": "eps", "previewFormat": "tiffColor"})).unwrap());
    assert_eq!(thumbnail_png(&saved).dimensions(), thumbnail_size(&saved));
    let r = s.execute("document.exportEps", &json!({"useArtboards": true, "thumbnails": false})).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 3);
    assert!(r["files"].as_array().unwrap().iter().all(|f| vectorcraft_eps::thumbnail(&b64(f)).is_none()));
}

/// Two placed images whose pixel data can't be decoded are left out of the EPS, and `warnings`
/// holds the note raster exports give, once, without naming either image's key.
#[test]
fn images_that_cant_be_decoded_give_the_raster_note_once() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(200.0, 100.0, 1);
    crate::tests_menucmds::place_undecodable_png(&mut s);
    crate::tests_menucmds::place_undecodable_png_sized(&mut s, 32, 16);
    let keys: Vec<String> = s.doc().unwrap().doc.images.keys().cloned().collect();
    assert_eq!(keys.len(), 2);
    let r = s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap();
    let w = warnings(&r);
    assert_eq!(w.iter().filter(|w| *w == NOTE).count(), 1, "{w:?}");
    assert!(!w.iter().any(|w| keys.iter().any(|k| w.contains(k.as_str()))), "{w:?}");
    assert!(!postscript(&b64(&r)).contains("filter >> image"), "no image is written");
}

/// The flattener draws an image under a see-through object into its raster; when the image
/// can't be decoded, the EPS's warnings say so once, also when another such image stays an image
/// on the page.
#[test]
fn a_flattened_image_that_cant_be_decoded_gives_the_raster_note_once() {
    const NOTE: &str = "an image couldn't be decoded and is missing from the picture";
    let mut s = session(100.0, 80.0, 1);
    crate::tests_menucmds::place_undecodable_png(&mut s);
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 30})).unwrap();
    let rect = r["id"].as_u64().unwrap();
    s.execute("object.setProps", &json!({"ids": [rect], "opacity": 50})).unwrap();
    let flattened = |w: &[String]| w.iter().any(|w| w.starts_with("transparency is flattened"));
    for p in [json!({"previewFormat": "none"}), json!({"previewFormat": "none", "editableEps": true})] {
        let r = s.execute("document.exportEps", &p).unwrap();
        let w = warnings(&r);
        assert!(flattened(&w), "{p}: {w:?}");
        assert_eq!(w.iter().filter(|w| *w == NOTE).count(), 1, "{p}: {w:?}");
    }
    let apart = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    s.execute("object.move", &json!({"ids": [apart.0], "dx": 30, "dy": 30})).unwrap();
    let r = s.execute("document.exportEps", &json!({"previewFormat": "none"})).unwrap();
    let w = warnings(&r);
    assert!(flattened(&w), "{w:?}");
    assert_eq!(w.iter().filter(|w| *w == NOTE).count(), 1, "{w:?}");
}

#[test]
fn bad_eps_options_are_refused_and_formats_list_eps() {
    let mut s = session(100.0, 100.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    for p in [
        json!({"level": 1}),
        json!({"level": "4"}),
        json!({"previewFormat": "pict"}),
        json!({"overprints": "simulate"}),
        json!({"flattener": {"balance": 400}}),
        json!({"thumbnails": "yes"}),
    ] {
        let e = s.execute("document.exportEps", &p).unwrap_err().to_string();
        assert!(e.contains("EPS"), "{p}: {e}");
    }
    // Export for Screens writes an EPS per artboard (a document of that artboard alone).
    let r = s.execute("document.exportForScreens", &json!({"formats": [{"format": "eps"}]})).unwrap();
    assert!(r["files"][0]["name"].as_str().unwrap().ends_with(".eps"), "{r}");
    let r = s.execute("document.formats", &json!({})).unwrap();
    let eps = r["formats"].as_array().unwrap().iter().find(|f| f["id"] == "eps").unwrap().clone();
    // Readable too since EPS import (tests_epsimport.rs).
    assert_eq!((eps["read"].as_bool(), eps["write"].as_bool(), eps["mime"].as_str()), (Some(true), Some(true), Some("application/postscript")));
    for o in [
        "level",
        "previewFormat",
        "transparentPreview",
        "overprints",
        "flattenerPreset",
        "flattener",
        "embedFonts",
        "includeLinkedFiles",
        "thumbnails",
        "cmykPostScript",
        "compatibleGradients",
        "selectedOnly",
        "useArtboards",
    ] {
        assert!(eps["options"].get(o).is_some(), "{o}");
    }
}

#[test]
fn selected_only_writes_the_selection() {
    let mut s = session(200.0, 200.0, 1);
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let b = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 50, "height": 20})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.set", &json!({"ids": [b]})).unwrap();
    let ps = postscript(&b64(&s.execute("document.exportEps", &json!({"selectedOnly": true, "previewFormat": "none"})).unwrap()));
    assert_eq!(dsc(&ps, "BoundingBox").as_deref(), Some("100 80 150 100"));
}

#[test]
fn gradient_raster_warnings_follow_the_exported_pages() {
    for format in ["eps", "pdf"] {
        let mut s = session(400.0, 200.0, 2);
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let second = s.doc().unwrap().doc.artboards[1].rect.x0;
        let g = s.execute("shape.rectangle", &json!({"x": second + 20.0, "y": 20, "width": 100, "height": 100})).unwrap()["id"].clone();
        s.execute(
            "paint.setFill",
            &json!({"ids": [g], "gradient": {"kind": "conic", "stops": [
            {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
        )
        .unwrap();
        s.execute("transparency.set", &json!({"ids": [g], "opacity": 50})).unwrap();
        for boards in [json!([0]), json!([1]), json!([0, 1])] {
            let r = if format == "eps" {
                s.execute("document.exportEps", &json!({"artboards": boards, "previewFormat": "none", "thumbnails": false})).unwrap()
            } else {
                s.execute("document.exportPdf", &json!({"artboards": boards, "compatibility": "1.3", "preserveEditing": false, "thumbnails": false}))
                    .unwrap()
            };
            let warns = warnings(&r).iter().any(|w| w.contains("gradients or meshes"));
            assert_eq!(warns, boards.as_array().unwrap().contains(&json!(1)), "{format} {boards}");
        }
        let mut options = json!({"format": format, "useArtboards": false, "thumbnails": false});
        if format == "pdf" {
            options["compatibility"] = json!("1.3");
            options["preserveEditing"] = json!(false);
        }
        let whole = s.execute("document.export", &options).unwrap();
        assert!(warnings(&whole).iter().any(|w| w.contains("gradients or meshes")));
        if format == "pdf" {
            let bleed = s
                .execute(
                    "document.exportPdf",
                    &json!({"artboards": [0], "compatibility": "1.3",
                "preserveEditing": false, "bleed": {"right": 72}}),
                )
                .unwrap();
            assert!(warnings(&bleed).iter().any(|w| w.contains("gradients or meshes")), "art in the bleed counts");
        }
        assert!(s.execute("document.export", &json!({"format": format, "artboards": [99]})).is_err());
    }
}

#[test]
fn hard_endpoint_gradients_keep_their_printed_padding() {
    let _settings = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut s = session(400.0, 200.0, 1);
    let g = gradient_rect(&mut s, 50);
    s.execute(
        "paint.setFill",
        &json!({"ids": [g], "gradient": {"kind": "linear", "stops": [
        {"offset": 0, "color": "#ffff00"}, {"offset": 0, "color": "#ff0000"},
        {"offset": 1, "color": "#0000ff", "opacity": 50}, {"offset": 1, "color": "#00ff00"}]}}),
    )
    .unwrap();
    s.execute("paint.setGradientGeom", &json!({"ids": [g], "start": [100, 100], "end": [240, 100]})).unwrap();
    let (bytes, code, warnings) = flat_eps(&mut s, "high");
    assert!(code.contains("image"));
    assert!(warnings.iter().any(|w| w.contains("gradients or meshes")));
    let (off, at) =
        printed_difference(&s, &bytes, craft_geom::Rect::new(30.0, 30.0, 310.0, 170.0), |x, _| (x - 100.0).abs() < 2.0 || (x - 240.0).abs() < 2.0);
    assert!(off <= 3, "error {off} at {at:?}");
}

#[test]
fn gradient_warnings_in_effect_groups_follow_gradient_extents() {
    let _settings = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for format in ["eps", "pdf"] {
        for whole in [false, true] {
            let shadow = || json!({"effect": "stylize.dropShadow"});
            // Glass takes colors from up to 60 pt away.
            let glass = || json!({"effect": "distort.glass", "params": {"distortion": 20}});
            for (mut effect, solid, distance, clipped, warned) in [
                (shadow(), 10.0, 80.0, false, false),
                (shadow(), 10.0, 2.0, false, true),
                (shadow(), 10.0, 80.0, true, false),
                (glass(), 180.0, 80.0, false, false),
                (glass(), 180.0, 30.0, false, true),
            ] {
                let mut s = session(200.0, 100.0, 2);
                let solid = s.execute("shape.rectangle", &json!({"x": solid, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
                let g = s.execute("shape.rectangle", &json!({"x": 200.0 + distance, "y": 20, "width": 30, "height": 30})).unwrap()["id"].clone();
                s.execute(
                    "paint.setFill",
                    &json!({"ids": [g], "gradient": {"kind": "linear", "stops": [
                    {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
                )
                .unwrap();
                let group = if clipped {
                    let clip = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 50, "height": 50})).unwrap()["id"].clone();
                    s.execute("object.clippingMask.make", &json!({"ids": [solid, g, clip]})).unwrap()["id"].clone()
                } else {
                    s.execute("object.group", &json!({"ids": [solid, g]})).unwrap()["id"].clone()
                };
                effect["ids"] = json!([group]);
                s.execute("effect.apply", &effect).unwrap();
                let mut options = json!({"artboards": [0], "thumbnails": false,
                    "flattener": {"balance": if whole {0} else {100}, "clipComplexRegions": !whole}});
                if format == "eps" {
                    options["previewFormat"] = json!("none");
                } else {
                    options["compatibility"] = json!("1.3");
                    options["preserveEditing"] = json!(false);
                }
                let cmd = if format == "eps" { "document.exportEps" } else { "document.exportPdf" };
                let first = s.execute(cmd, &options).unwrap();
                assert_eq!(
                    warnings(&first).iter().any(|w| w.contains("gradients or meshes")),
                    warned,
                    "{format}, {effect}, whole {whole}, distance {distance}, clipped {clipped}: {:?}",
                    warnings(&first)
                );
                options["artboards"] = json!([0, 1]);
                let both = s.execute(cmd, &options).unwrap();
                assert_eq!(warnings(&both).iter().any(|w| w.contains("gradients or meshes")), !clipped);
            }
        }
    }
}

/// A clipping path paints its fill inside the clip and its stroke outside it too. Both
/// contribute to raster warnings, but an enclosing clipping path can hide either one.
#[test]
fn painted_clipping_gradients_give_raster_warnings() {
    let _settings = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for format in ["eps", "pdf"] {
        for whole in [false, true] {
            for masked in [false, true] {
                for (stroke, both, hidden) in [
                    (false, false, false),
                    (true, false, false),
                    (false, true, false),
                    (true, true, false),
                    (false, false, true),
                    (true, false, true),
                    (false, true, true),
                    (true, true, true),
                ] {
                    let mut s = session(200.0, 100.0, 1);
                    let solid = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap()["id"].clone();
                    // Only the stroke reaches the page when the clip starts beyond its edge.
                    let clip =
                        s.execute("shape.rectangle", &json!({"x": if stroke {202} else {40}, "y": 20, "width": 30, "height": 30})).unwrap()["id"]
                            .clone();
                    let group = s.execute("object.clippingMask.make", &json!({"ids": [solid, clip]})).unwrap()["id"].clone();
                    if both {
                        s.execute(if stroke { "paint.setFill" } else { "paint.setStroke" }, &json!({"ids": [clip], "color": "#ffffff"})).unwrap();
                    }
                    let paint = json!({"ids": [clip], "gradient": {"kind": "linear", "stops": [
                        {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}});
                    s.execute(if stroke { "paint.setStroke" } else { "paint.setFill" }, &paint).unwrap();
                    if stroke || both {
                        s.execute("stroke.set", &json!({"ids": [clip], "weight": 20})).unwrap();
                    }
                    let group = if hidden {
                        let outer = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 35, "height": 80})).unwrap()["id"].clone();
                        s.execute("object.clippingMask.make", &json!({"ids": [group, outer]})).unwrap()["id"].clone()
                    } else {
                        group
                    };
                    if masked {
                        s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
                        s.execute("paint.setStroke", &json!({"none": true, "defaultsOnly": true})).unwrap();
                        let mask = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 260, "height": 100})).unwrap()["id"].clone();
                        s.execute("transparency.makeOpacityMask", &json!({"ids": [group, mask]})).unwrap();
                    } else {
                        s.execute("effect.apply", &json!({"ids": [group], "effect": "stylize.dropShadow"})).unwrap();
                    }
                    let mut options = json!({"artboards": [0], "thumbnails": false,
                        "flattener": {"balance": if whole {0} else {100}, "clipComplexRegions": !whole}});
                    if format == "eps" {
                        options["previewFormat"] = json!("none");
                    } else {
                        options["compatibility"] = json!("1.3");
                        options["preserveEditing"] = json!(false);
                    }
                    let result = s.execute(if format == "eps" { "document.exportEps" } else { "document.exportPdf" }, &options).unwrap();
                    assert_eq!(
                        warnings(&result).iter().any(|w| w.contains("gradients or meshes")),
                        !hidden,
                        "{format}, whole {whole}, masked {masked}, stroke {stroke}, both {both}, hidden {hidden}: {:?}",
                        warnings(&result)
                    );
                }
            }
        }
    }
}

/// A gradient stroke's empty interior does not contribute to an exported page.
#[test]
fn painted_clip_gradient_warnings_follow_the_stroke_footprint() {
    let _settings = crate::tests_colormgmt::GLOBAL.lock().unwrap_or_else(|e| e.into_inner());
    for format in ["eps", "pdf"] {
        for whole in [false, true] {
            for (x, expected) in [(110, false), (995, true), (1020, false)] {
                let mut s = session(80.0, 80.0, 1);
                s.execute("artboard.move", &json!({"index": 0, "dx": x, "dy": 110, "moveArt": false})).unwrap();
                let child = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1000, "height": 1000})).unwrap()["id"].clone();
                s.execute("transparency.set", &json!({"ids": [child], "opacity": 50})).unwrap();
                let clip = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 1000, "height": 1000})).unwrap()["id"].clone();
                s.execute("object.clippingMask.make", &json!({"ids": [child, clip]})).unwrap();
                s.execute(
                    "paint.setStroke",
                    &json!({"ids": [clip], "gradient": {"kind": "linear", "stops": [
                    {"offset": 0, "color": "#ff0000"}, {"offset": 1, "color": "#0000ff"}]}}),
                )
                .unwrap();
                s.execute("stroke.set", &json!({"ids": [clip], "weight": 10})).unwrap();
                let mut options = json!({"artboards": [0], "thumbnails": false,
                    "flattener": {"balance": if whole {0} else {100}, "clipComplexRegions": !whole, "lineArtPpi": 18, "gradientPpi": 18}});
                if format == "eps" {
                    options["previewFormat"] = json!("none");
                } else {
                    options["compatibility"] = json!("1.3");
                    options["preserveEditing"] = json!(false);
                }
                let result = s.execute(if format == "eps" { "document.exportEps" } else { "document.exportPdf" }, &options).unwrap();
                assert_eq!(
                    warnings(&result).iter().any(|w| w.contains("gradients or meshes")),
                    expected,
                    "{format}, whole {whole}, x {x}: {:?}",
                    warnings(&result)
                );
            }
        }
    }
}
