//! Native files: `document.save {compress, version, preview}`, the Use Compression preference,
//! atomic writes, unused images left out, keys from newer versions and colour profiles kept.

use std::path::PathBuf;

use serde_json::{Value, json};
use vectorcraft_format::{is_compressed, sniff};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s
}

fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vc-native-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn bytes_of(r: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// The file `document.save` (no path) gives back with `p`.
fn saved(s: &mut Session, p: Value) -> Vec<u8> {
    bytes_of(&s.execute("document.save", &p).unwrap())
}

fn open(s: &mut Session, name: &str, bytes: &[u8]) -> Value {
    s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)})).unwrap()
}

/// The file's JSON (unpacked when compressed).
fn json_of(bytes: &[u8]) -> Value {
    let mut text = Vec::new();
    if is_compressed(bytes) {
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(bytes), &mut text).unwrap();
    } else {
        text = bytes.to_vec();
    }
    serde_json::from_slice(&text).unwrap()
}

#[test]
fn compressed_saves_open_by_their_content() {
    let mut s = session();
    let packed = saved(&mut s, json!({"compress": true}));
    assert!(is_compressed(&packed) && sniff(&packed));
    let plain = saved(&mut s, json!({}));
    assert!(!is_compressed(&plain) && packed.len() < plain.len());
    // Recognised by its content, whatever the name says.
    for name in ["a.vectorcraft", "a.drawcraft", "a.svgz", "a.bin"] {
        let r = open(&mut s, name, &packed);
        assert_eq!(r["format"], "vectorcraft", "{name}");
        assert_eq!(s.doc().unwrap().doc.node_count(), 2);
    }
}

#[test]
fn use_compression_preference_sets_the_default() {
    let mut s = session();
    s.execute("prefs.set", &json!({"key": "useCompression", "value": true})).unwrap();
    assert!(is_compressed(&saved(&mut s, json!({}))));
    assert!(!is_compressed(&saved(&mut s, json!({"compress": false}))), "the param wins");
    // Older versions can't read compressed files: those saves stay plain.
    assert!(!is_compressed(&saved(&mut s, json!({"version": 2}))));
    assert!(s.execute("document.save", &json!({"version": 2, "compress": true})).is_err());
    assert!(is_compressed(&bytes_of(&s.execute("file.saveAsTemplate", &json!({})).unwrap())));
    // Exports write what they're told.
    let r = s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap();
    assert!(!is_compressed(&bytes_of(&r)));
}

#[test]
fn saves_for_older_versions() {
    let mut s = session();
    for v in [1, 2] {
        let bytes = saved(&mut s, json!({"version": v}));
        let j = json_of(&bytes);
        assert_eq!((j["format"].as_str(), j["version"].as_u64()), (Some("drawcraft"), Some(v)));
        open(&mut s, "old.drawcraft", &bytes);
        assert_eq!(s.doc().unwrap().doc.node_count(), 2);
    }
    for bad in [json!({"version": 0}), json!({"version": 9}), json!({"version": "two"})] {
        assert!(s.execute("document.save", &bad).is_err(), "{bad}");
    }
    let formats = s.execute("document.formats", &json!({})).unwrap();
    let native = formats["formats"].as_array().unwrap().iter().find(|f| f["id"] == "vectorcraft").unwrap();
    for o in ["compress", "version", "preview"] {
        assert!(native["options"].get(o).is_some(), "{o} documented");
    }
}

#[test]
fn an_older_version_is_pretty_only_when_its_own_json_fits() {
    // One path whose anchors fit the pretty size limit in the current version but not as
    // version 1 writes them (both handles of every anchor as `{x, y}` maps).
    use craft_geom::Point;
    use craft_geom::path::{PathData, SubPath};
    let path_doc = |anchors: usize| {
        let mut b = vectorcraft_testkit::fixtures::DocBuilder::new(1000.0, 1000.0);
        let points: Vec<Point> = (0..anchors).map(|j| Point::new(j as f64, (j % 2) as f64)).collect();
        let node = b.path_node(PathData::single(SubPath::polyline(&points, false)), Default::default());
        b.add(node);
        b.doc
    };
    let per_anchor = serde_json::to_vec_pretty(&path_doc(1000)).unwrap().len() / 1000;
    let d = path_doc(vectorcraft_format::PRETTY_MAX_BYTES / 2 / per_anchor);
    let mut s = Session::new();
    open(&mut s, "traced.vectorcraft", &vectorcraft_format::save_file(&d));
    let is_pretty = |bytes: &[u8]| bytes.windows(3).any(|w| w == b"\n  ");
    assert!(is_pretty(&saved(&mut s, json!({"compress": false}))));
    let old = saved(&mut s, json!({"version": 1}));
    assert!(!is_pretty(&old), "{} bytes", old.len());
    open(&mut s, "old.drawcraft", &old);
    assert_eq!(s.doc().unwrap().doc.node_count(), 2);
}

#[test]
fn preview_is_at_most_1024_pixels() {
    let mut s = session();
    let bytes = saved(&mut s, json!({"preview": true, "compress": true}));
    let png = vectorcraft_format::preview(&bytes).expect("a preview");
    let img = craft_image_codecs::decode(&png).unwrap();
    assert_eq!(img.dimensions(), (1024, 512), "the 400×200 artboard fitted into 1024 px");
    assert!(vectorcraft_format::preview(&saved(&mut s, json!({"preview": false}))).is_none(), "false leaves it out");
}

#[test]
fn a_save_embeds_the_preview_unless_told_not_to() {
    let mut s = session();
    let options = s.execute("file.formatOptions", &json!({"format": "vectorcraft"})).unwrap();
    assert_eq!((&options["options"]["preview"]["default"], &options["options"]["preview"]["value"]), (&json!(true), &json!(true)));
    let by_default = saved(&mut s, json!({}));
    assert!(vectorcraft_format::preview(&by_default).is_some(), "a save without options embeds it");
    let template = bytes_of(&s.execute("file.saveAsTemplate", &json!({})).unwrap());
    assert!(vectorcraft_format::preview(&template).is_some(), "so does a template");
    let without = saved(&mut s, json!({"preview": false}));
    assert!(vectorcraft_format::preview(&without).is_none());
    assert!(without.len() < by_default.len(), "{} bytes against {}", without.len(), by_default.len());
    let other = saved(&mut s, json!({"useRememberedOptions": false}));
    assert!(vectorcraft_format::preview(&other).is_some(), "the format default");
    let serialized = bytes_of(&s.execute("document.serialize", &json!({"format": "vectorcraft"})).unwrap());
    assert!(vectorcraft_format::preview(&serialized).is_some(), "the encoder's default too");
    let bare = bytes_of(&s.execute("document.serialize", &json!({"format": "vectorcraft", "preview": false})).unwrap());
    assert!(vectorcraft_format::preview(&bare).is_none());
    for bad in [json!({"preview": "yes"}), json!({"preview": 1})] {
        assert!(s.execute("document.save", &bad).is_err(), "{bad}");
    }
}

#[test]
fn a_remembered_preview_choice_is_kept() {
    let dir = tmp_dir("preview-remembered");
    let mut s = session();
    let path = dir.join("a.vectorcraft");
    s.execute("file.saveAs", &json!({"path": path, "preview": false})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert!(vectorcraft_format::preview(&std::fs::read(&path).unwrap()).is_none(), "the next Save keeps false");
    s.execute("document.save", &json!({"compress": true})).unwrap();
    assert!(vectorcraft_format::preview(&std::fs::read(&path).unwrap()).is_none(), "so does a Save given other options");
    // A new document starts from the last native save's choice.
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let options = s.execute("file.formatOptions", &json!({"format": "vectorcraft"})).unwrap();
    assert_eq!(options["options"]["preview"]["value"], false);
    assert!(vectorcraft_format::preview(&saved(&mut s, json!({}))).is_none(), "and saves as it shows");
    assert!(vectorcraft_format::preview(&saved(&mut s, json!({"useRememberedOptions": false}))).is_some(), "unless told to use the defaults");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reopening_a_native_file_keeps_its_preview() {
    let dir = tmp_dir("preview-reopen");
    let mut s = session();
    let a = dir.join("a.vectorcraft");
    let b = dir.join("b.vectorcraft");
    s.execute("file.saveAs", &json!({"path": a, "preview": true})).unwrap();
    s.execute("file.close", &json!({})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("file.saveAs", &json!({"path": b, "preview": false})).unwrap();
    s.execute("document.open", &json!({"path": a})).unwrap();
    let options = s.execute("file.formatOptions", &json!({})).unwrap();
    assert_eq!(options["options"]["preview"]["value"], true, "the file's own choice, not the last save's");
    s.execute("document.save", &json!({})).unwrap();
    assert!(vectorcraft_format::preview(&std::fs::read(&a).unwrap()).is_some());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn opening_a_native_file_without_a_preview_leaves_the_choice_unset() {
    let bytes = saved(&mut session(), json!({"preview": false}));
    let mut s = Session::new();
    open(&mut s, "a.vectorcraft", &bytes);
    assert!(!s.doc().unwrap().save_options.contains_key("preview"));
    assert!(vectorcraft_format::preview(&saved(&mut s, json!({}))).is_some());
}

#[test]
fn reverting_to_a_native_file_without_a_preview_clears_the_choice() {
    let dir = tmp_dir("preview-revert");
    let mut s = session();
    let path = dir.join("a.vectorcraft");
    let copy = dir.join("b.vectorcraft");
    s.execute("file.saveAs", &json!({"path": path, "preview": true})).unwrap();
    s.execute("file.saveCopy", &json!({"path": copy, "preview": false})).unwrap();
    std::fs::write(&path, std::fs::read(&copy).unwrap()).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
    s.execute("file.revert", &json!({})).unwrap();
    assert!(!s.doc().unwrap().save_options.contains_key("preview"));

    s.prefs.native_save_options.insert("preview".into(), json!(false));
    let result = s.execute("document.save", &json!({})).unwrap();
    assert_eq!(result["path"], json!(path));
    assert!(vectorcraft_format::preview(&std::fs::read(&path).unwrap()).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn reverting_to_a_native_file_without_a_preview_preserves_an_explicit_false() {
    let dir = tmp_dir("preview-revert-false");
    let mut s = session();
    let path = dir.join("a.vectorcraft");
    s.execute("file.saveAs", &json!({"path": path, "preview": false})).unwrap();
    s.prefs.native_save_options.insert("preview".into(), json!(true));
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 10, "height": 10})).unwrap();
    s.execute("file.revert", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().save_options["preview"], json!(false));

    let result = s.execute("document.save", &json!({})).unwrap();
    assert_eq!(result["path"], json!(path));
    assert!(vectorcraft_format::preview(&std::fs::read(&path).unwrap()).is_none());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn preview_is_compressed_at_the_fast_effort() {
    let mut s = session();
    let png = vectorcraft_format::preview(&saved(&mut s, json!({"preview": true}))).expect("a preview");
    let drawn = vectorcraft_render::encode::first_artboard(&s.doc().unwrap().doc, vectorcraft_format::PREVIEW_SIDE).unwrap();
    let fast = drawn.to_png_with(craft_image_codecs::PngCompression::Fast).unwrap();
    assert_ne!(fast, drawn.to_png().unwrap(), "the fast effort writes other bytes than the default one");
    assert_eq!(png, fast);
    assert_eq!(craft_image_codecs::decode(&png).unwrap().to_rgba8(), drawn.to_straight(), "the same pixels");
}

#[test]
fn saving_writes_through_a_temporary_file() {
    let d = tmp_dir("atomic");
    let path = d.join("doc.vectorcraft");
    std::fs::write(&path, b"an older version of the file").unwrap();
    let mut s = session();
    s.execute("document.save", &json!({"path": path.to_string_lossy()})).unwrap();
    assert!(sniff(&std::fs::read(&path).unwrap()));
    let names: Vec<String> = std::fs::read_dir(&d).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().to_string()).collect();
    assert_eq!(names, ["doc.vectorcraft"], "no temporary file left behind");
    assert!(!s.doc().unwrap().is_dirty());
    // A save that can't be written fails, and the document stays modified.
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap();
    let missing = d.join("missing").join("doc.vectorcraft");
    assert!(s.execute("document.save", &json!({"path": missing.to_string_lossy()})).is_err());
    assert!(s.doc().unwrap().is_dirty());
    let _ = std::fs::remove_dir_all(&d);
}

#[test]
fn unused_images_are_left_out_of_saves() {
    let mut s = session();
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(4, 4, image::Rgba([1, 2, 3, 255]))).into();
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
    let r = s.execute("file.place", &json!({"name": "a.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    assert_eq!(json_of(&saved(&mut s, json!({})))["images"].as_object().unwrap().len(), 1);
    s.execute("edit.clear", &json!({"ids": [id]})).unwrap();
    assert_eq!(s.doc().unwrap().doc.images.len(), 1, "kept in memory (undo can bring the image back)");
    assert!(json_of(&saved(&mut s, json!({})))["images"].as_object().unwrap().is_empty());
    s.execute("edit.undo", &json!({})).unwrap();
    let bytes = saved(&mut s, json!({}));
    open(&mut s, "back.vectorcraft", &bytes);
    assert_eq!(s.doc().unwrap().doc.images.len(), 1);
}

#[test]
fn newer_keys_and_legacy_profiles_survive_open_and_save() {
    let mut s = session();
    let mut j = json_of(&saved(&mut s, json!({"version": 2})));
    j["document"]["fromTheFuture"] = json!({"x": 1});
    j["document"]["unknown"] = json!({"colorProfiles": {"rgb": "sRGB IEC61966-2.1", "cmyk": null}});
    open(&mut s, "old.vectorcraft", &serde_json::to_vec(&j).unwrap());
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.color_profiles.rgb.as_deref(), Some("sRGB IEC61966-2.1"), "profiles migrate");
    assert!(d.unknown.is_empty());
    assert_eq!(cmd::colormgmt::doc_profiles(d).0.as_deref(), Some("sRGB IEC61966-2.1"));
    let again = json_of(&saved(&mut s, json!({})));
    assert_eq!(again["document"]["fromTheFuture"], json!({"x": 1}));
    assert_eq!(again["document"]["color_profiles"]["rgb"], "sRGB IEC61966-2.1");
    // Saved for v2 again: back where v2 apps read them.
    let v2 = json_of(&saved(&mut s, json!({"version": 2})));
    assert_eq!(v2["document"]["unknown"]["colorProfiles"]["rgb"], "sRGB IEC61966-2.1");
}

/// A version 1 document saved before VectorCraft 0.21.0 turned its Twist effects counterclockwise
/// for a positive angle. It opens with the angles negated, so its art turns as it did; saved
/// again it keeps them, and saved for a file version before 4 it is a version 1 document again.
#[test]
fn a_version_1_documents_twist_turns_as_it_was_saved() {
    use craft_geom::{PathData, Point, Rect, SubPath};
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let mut d = Document::new(100.0, 100.0);
    let l = d.layers[0].id;
    let id = d.alloc_id();
    let right = PathData::single(SubPath::polyline(&[Point::new(55.0, 50.0), Point::new(56.0, 50.0)], false));
    let mut a = Appearance::default_art();
    a.effects.push(Effect { id: "distort.twist".into(), params: json!({"angle": 45}), visible: true });
    d.insert(Some(l), 0, Node::path(id, right.clone(), a)).unwrap();
    let mut j = json_of(&vectorcraft_format::save(&d, false));
    j["document"]["version"] = json!(1);
    j["generator"] = json!("VectorCraft 0.20.0");
    let mut s = Session::new();
    open(&mut s, "old.vectorcraft", &serde_json::to_vec(&j).unwrap());
    let doc = &s.doc().unwrap().doc;
    let n = doc.layers[0].children().and_then(|c| c.first()).cloned().unwrap();
    let turned = vectorcraft_render::effects::apply_geometry(&n.appearance.effects, &right, Rect::new(0.0, 0.0, 100.0, 100.0));
    // Counterclockwise on the page takes a point right of the center up (y runs down).
    let p = turned.subpaths[0].anchors[0].p;
    assert!(p.y < 49.5, "{p:?}");
    let again = json_of(&saved(&mut s, json!({})));
    assert_eq!(again["document"]["version"], 3, "a version 5 file holds a document as earlier apps read it");
    assert!(again.to_string().contains(r#""angle":-45.0"#), "{again}");
    // Saved for an older file version, it is version 1 with its angle as 0.20.0 saved it.
    let older = json_of(&saved(&mut s, json!({"version": 3})));
    assert_eq!(older["document"]["version"], 1);
    assert!(older.to_string().contains(r#""angle":45.0"#), "{older}");
}

/// A session with a document at 300 ppi whose square has `effect` and which has a graphic style with
/// it too.
fn with_effect(effect: vectorcraft_doc::Effect) -> Session {
    use vectorcraft_doc::{Appearance, Document, GraphicStyle, Node};
    let mut d = Document::new(100.0, 100.0);
    d.raster_effects_ppi = 300.0;
    let mut look = Appearance::default_art();
    look.effects.push(effect);
    let (l, id) = (d.layers[0].id, d.alloc_id());
    let square = craft_geom::shapes::rectangle(craft_geom::Rect::new(10.0, 10.0, 60.0, 60.0));
    d.insert(Some(l), 0, Node::path(id, square, look.clone())).unwrap();
    d.graphic_styles.push(GraphicStyle::new("G", look));
    let mut s = Session::new();
    open(&mut s, "effect.vectorcraft", &vectorcraft_format::save_file(&d));
    s
}

/// The warnings in reply `r` that name `effect`.
fn warnings_of(r: &Value, effect: &str) -> usize {
    r["warnings"].as_array().expect("warnings").iter().filter(|w| w.as_str().is_some_and(|w| w.contains(effect))).count()
}

/// A version 5 file as VectorCraft 0.27 writes it, a document of version 3 that holds Scribble angles
/// clockwise and Pucker & Bloat amounts doubled, opens with the look it had there, and a save without
/// options writes a version 5 file with the same stored values, for that release to draw the same.
#[test]
fn a_version_5_file_of_an_earlier_release_keeps_its_look_and_its_stored_values() {
    use craft_geom::Rect;
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let bounds = Rect::new(10.0, 10.0, 50.0, 50.0);
    let square = craft_geom::shapes::rectangle(bounds);
    let mut d = Document::new(100.0, 100.0);
    d.version = 3;
    let stored: Vec<Effect> = [
        ("distort.puckerBloat", json!({"amount": 80.0})),
        ("stylize.scribble", json!({"angle": 30.0})),
        ("distort.twist", json!({"angle": 30.0})),
        ("pixelate.colorHalftone", json!({"maxRadius": 20.0})),
        ("stylize.feather", json!({"radius": 5.0})),
    ]
    .into_iter()
    .map(|(id, params)| Effect { id: id.into(), params, visible: true })
    .collect();
    let (l, id) = (d.layers[0].id, d.alloc_id());
    d.insert(Some(l), 0, Node::path(id, square.clone(), Appearance { effects: stored.clone(), ..Appearance::default_art() })).unwrap();
    // The values as the file holds them, before any conversion.
    let in_file = |file: &Value| {
        let d: Document = serde_json::from_value(file["document"].clone()).unwrap();
        (d.version, d.node(id).unwrap().appearance.effects.clone())
    };
    let old = vectorcraft_format::save(&d, false);
    assert_eq!(in_file(&json_of(&old)), (3, stored.clone()));

    let mut s = Session::new();
    open(&mut s, "earlier.vectorcraft", &old);
    let here = s.doc().unwrap().doc.node(id).unwrap().appearance.effects.clone();
    assert_eq!(here[1].params["angle"], json!(-30.0), "the lines slope as they did");
    // That release moved an anchor half its amount: 40% of the 20 pt to the center on each axis.
    let bloated = vectorcraft_render::effects::apply_geometry(&here[..1], &square, bounds);
    let anchors = &bloated.subpaths[0].anchors;
    assert_eq!(anchors.len(), 4);
    for a in anchors {
        assert!(((a.p.x - 30.0).abs() - 12.0).abs() < 1e-9 && ((a.p.y - 30.0).abs() - 12.0).abs() < 1e-9, "{:?}", a.p);
    }

    let again = json_of(&saved(&mut s, json!({})));
    assert_eq!(again["version"], 5);
    assert_eq!(in_file(&again), (3, stored));
}

/// For each effect, the saved values in each document version move a corner of the square to the same
/// place. A row that fails here says that the effect reads its saved values another way. That needs a
/// new document version whose reader converts the values of earlier ones, as
/// `Document::migrate_pucker_bloat` does, and the same for style libraries and saved action steps.
/// The rows stay as they are, and the new version gets rows of its own.
#[test]
fn saved_effect_values_of_each_document_version_move_a_corner_alike() {
    use craft_geom::{Point, Rect};
    use vectorcraft_doc::{Appearance, Document, Effect, Node};
    let bounds = Rect::new(10.0, 10.0, 50.0, 50.0);
    let square = craft_geom::shapes::rectangle(bounds);
    let corners = json!([[0.25, 0.1], [1.0, 0.0], [1.0, 1.0], [0.0, 1.0]]);
    // The corner (10, 10) after a counterclockwise turn of 30° about (30, 30) and a move by (5, 3).
    let turned = Point::new(30.0 - 10.0 * (3.0_f64.sqrt() + 1.0) + 5.0, 30.0 - 10.0 * (3.0_f64.sqrt() - 1.0) + 3.0);
    let rows = [
        // 0.27 writes version 3, whose anchors move half their amount.
        ("distort.puckerBloat", vec![3], json!({"amount": 80.0}), Point::new(18.0, 18.0)),
        ("distort.puckerBloat", vec![4, 5], json!({"amount": 40.0}), Point::new(18.0, 18.0)),
        ("distort.freeDistort", vec![3, 4, 5], json!({"corners": corners}), Point::new(20.0, 14.0)),
        ("distort.transform", vec![3, 4, 5], json!({"rotate": 30.0, "moveH": 5.0, "moveV": 3.0}), turned),
        ("path.offsetPath", vec![3, 4, 5], json!({"offset": 5.0, "joins": "miter"}), Point::new(5.0, 5.0)),
    ];
    for (effect, versions, params, corner) in rows {
        for version in versions {
            let mut d = Document::new(100.0, 100.0);
            let (l, id) = (d.layers[0].id, d.alloc_id());
            let look = Appearance { effects: vec![Effect { id: effect.into(), params: params.clone(), visible: true }], ..Appearance::default_art() };
            d.insert(Some(l), 0, Node::path(id, square.clone(), look)).unwrap();
            // The document goes into the file as it is: a save would write it in an earlier version.
            let mut file = json_of(&vectorcraft_format::save(&d, false));
            d.version = version;
            file["document"] = serde_json::to_value(&d).unwrap();
            let mut s = Session::new();
            open(&mut s, "saved.vectorcraft", file.to_string().as_bytes());
            let here = s.doc().unwrap().doc.node(id).unwrap().appearance.effects.clone();
            let outline = vectorcraft_render::effects::apply_geometry(&here, &square, bounds);
            let anchors: Vec<Point> = outline.subpaths.iter().flat_map(|sp| &sp.anchors).map(|a| a.p).collect();
            assert!(anchors.iter().any(|p| (*p - corner).hypot() < 1e-6), "{effect}, version {version}: no anchor at {corner:?} in {anchors:?}");
        }
    }
}

/// An app that reads only versions below 6 takes Pucker & Bloat amounts up to 100% as they are
/// here: a file for it with a larger one says so once, and the open document keeps its amount.
#[test]
fn a_save_for_an_older_version_warns_of_pucker_bloat_amounts_it_cannot_hold() {
    const NAME: &str = "Pucker & Bloat";
    let session = |amount: f64, visible: bool| {
        let params = json!({"amount": amount});
        with_effect(vectorcraft_doc::Effect { id: "distort.puckerBloat".into(), params, visible })
    };
    let amount = |s: &Session| {
        let square = s.doc().unwrap().doc.layers[0].children().and_then(|c| c.first()).cloned().unwrap();
        square.appearance.effects[0].params["amount"].as_f64()
    };
    for (percent, visible, capped) in [(150.0, true, true), (-150.0, true, true), (150.0, false, true), (100.0, true, false), (-100.0, true, false)] {
        for version in 1..=vectorcraft_format::VERSION {
            let mut s = session(percent, visible);
            let r = s.execute("file.saveCopy", &json!({"version": version})).unwrap();
            let warned = usize::from(capped && version < 6);
            assert_eq!(warnings_of(&r, NAME), warned, "{percent}%, visible: {visible}, version {version}: {}", r["warnings"]);
            assert_eq!(amount(&s), Some(percent), "version {version}: the open document keeps its amount");
        }
    }
    // The other ways to a native file: one written to a path as it is encoded, a template and an export.
    let dir = tmp_dir("pucker-bloat");
    for (command, params) in [
        ("file.saveCopy", json!({"path": dir.join("copy.vectorcraft")})),
        ("document.save", json!({"path": dir.join("saved.vectorcraft")})),
        ("file.saveAsTemplate", json!({"path": dir.join("template.vctemplate")})),
        ("file.saveAsTemplate", json!({})),
        ("document.serialize", json!({"format": "vectorcraft"})),
    ] {
        for (version, warned) in [(4, 1), (5, 1), (6, 0)] {
            let mut p = params.clone();
            p["version"] = json!(version);
            let r = session(150.0, true).execute(command, &p).unwrap();
            assert_eq!(warnings_of(&r, NAME), warned, "{command} {p}: {}", r["warnings"]);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// Apps that read only versions below 6 refuse a file that names the Mojikumi set BetaGumi: a file
/// for them has another set and the save reports it, and the open document keeps its own.
#[test]
fn a_save_for_an_older_version_warns_of_a_mojikumi_set_it_cannot_hold() {
    for (set, late) in [("betaGumi", true), ("lineEndHalf", false)] {
        for version in 1..=vectorcraft_format::VERSION {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
            let id = s.execute("text.create", &json!({"text": "「あ」", "x": 20, "y": 20})).unwrap()["id"].clone();
            s.execute("text.setFormat", &json!({"id": id, "mojikumi": set})).unwrap();
            let r = s.execute("file.saveCopy", &json!({"version": version, "preview": false, "pdfCompatible": false})).unwrap();
            let warned = usize::from(late && version < 6);
            assert_eq!(warnings_of(&r, "Mojikumi"), warned, "{set}, version {version}: {}", r["warnings"]);
            assert_eq!(s.doc().unwrap().doc.has_late_mojikumi(), late, "{set}, version {version}");
        }
    }
}

/// An app that reads only versions below 6 draws see-through type opaque and drops its opacity: a file
/// for it, and the editing data in another format, keeps the opacity and says so once.
#[test]
fn a_save_warns_of_type_opacity_that_earlier_apps_drop() {
    use vectorcraft_engine::cmd::fileio::SEE_THROUGH_TYPE;
    let opened = |opacity: &str| {
        let text = format!(r#"<text x="20" y="50" font-size="24" fill-opacity="{opacity}">Glass</text>"#);
        let svg = format!(r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100">{text}</svg>"#);
        let mut s = Session::new();
        open(&mut s, "type.svg", svg.as_bytes());
        s
    };
    let dir = vectorcraft_testkit::TempDir::new("type-opacity");
    for (opacity, late) in [("0.3", true), ("1", false)] {
        for version in 1..=vectorcraft_format::VERSION {
            let params = json!({"format": "vectorcraft", "version": version, "preview": false, "pdfCompatible": false});
            let r = opened(opacity).execute("document.serialize", &params).unwrap();
            assert_eq!(warnings_of(&r, SEE_THROUGH_TYPE), usize::from(late && version < 6), "{opacity}, version {version}: {}", r["warnings"]);
        }
        // Without a version asked for, and as the editing data of the other formats.
        let native = dir.join("type.vectorcraft");
        for (command, params) in [
            ("document.save", json!({"path": native})),
            ("document.save", json!({"path": dir.join("type.ai"), "pdfCompatible": false, "editingData": false})),
            ("document.exportPdf", json!({"preserveEditing": true})),
            ("document.export", json!({"format": "svg", "preserveEditing": true})),
            ("document.export", json!({"format": "eps", "previewFormat": "none", "thumbnails": false})),
        ] {
            let r = opened(opacity).execute(command, &params).unwrap();
            assert_eq!(warnings_of(&r, SEE_THROUGH_TYPE), usize::from(late), "{opacity}, {command} {params}: {}", r["warnings"]);
        }
        // A file without the editing data opens the same in every version.
        for (command, params) in
            [("document.exportPdf", json!({"preserveEditing": false})), ("document.export", json!({"format": "svg", "preserveEditing": false}))]
        {
            let r = opened(opacity).execute(command, &params).unwrap();
            assert_eq!(warnings_of(&r, SEE_THROUGH_TYPE), 0, "{opacity}, {command} {params}: {}", r["warnings"]);
        }
        let bytes = std::fs::read(&native).unwrap();
        assert_eq!(json_of(&bytes)["version"], 5, "{opacity}");
        let mut s = Session::new();
        open(&mut s, "type.vectorcraft", &bytes);
        assert_eq!(s.doc().unwrap().doc.late_type().see_through, late, "{opacity}: the file keeps the opacity");
        let mut s = opened(opacity);
        s.execute("document.save", &json!({"path": native})).unwrap();
        let r = s.execute("file.package", &json!({"copyFonts": false, "report": false})).unwrap();
        assert_eq!(warnings_of(&r, SEE_THROUGH_TYPE), usize::from(late), "{opacity}, package: {}", r["warnings"]);
    }
}

/// An app that reads only versions below 6 ignores the Line Breaking Options of Warichu and drops them:
/// a file for it says so once when the type has one that is not the default.
#[test]
fn a_save_warns_of_warichu_options_that_earlier_apps_drop() {
    use vectorcraft_engine::cmd::fileio::WARICHU_BREAKS;
    for (before, late) in [(2, true), (1, false)] {
        for (version, old) in [(5, true), (6, false)] {
            let mut s = session();
            let id = s.execute("text.create", &json!({"text": "割注の文字", "x": 20, "y": 20})).unwrap()["id"].clone();
            s.execute("text.setFormat", &json!({"id": id, "warichu": true, "warichuCharsBefore": before})).unwrap();
            let r = s.execute("file.saveCopy", &json!({"version": version, "preview": false, "pdfCompatible": false})).unwrap();
            assert_eq!(warnings_of(&r, WARICHU_BREAKS), usize::from(late && old), "{before}, version {version}: {}", r["warnings"]);
        }
    }
    // Editing data with both kinds of type reports each of them once.
    let mut s = Session::new();
    open(&mut s, "type.svg", SEE_THROUGH_SVG.as_bytes());
    let id = s.execute("text.create", &json!({"text": "割注の文字", "x": 20, "y": 20})).unwrap()["id"].clone();
    s.execute("text.setFormat", &json!({"id": id, "warichu": true, "warichuCharsBefore": 2})).unwrap();
    let r = s.execute("document.export", &json!({"format": "svg", "preserveEditing": true})).unwrap();
    for warning in [vectorcraft_engine::cmd::fileio::SEE_THROUGH_TYPE, WARICHU_BREAKS] {
        assert_eq!(warnings_of(&r, warning), 1, "{warning}: {}", r["warnings"]);
    }
}

/// An app that reads only versions below 6 drops these settings of objects, gradients and paragraph
/// styles: a file for it reports each kind once, with its own warning, and a version 6 file none.
#[test]
fn a_save_warns_of_each_kind_of_setting_that_earlier_apps_drop() {
    use vectorcraft_color::{Color, Gradient, GradientPaint, MidpointCurve, Paint};
    use vectorcraft_doc::geom::{Affine, Rect, shapes};
    use vectorcraft_doc::live::{EnvelopeKind, EnvelopeOptions};
    use vectorcraft_doc::repeater::{HexGrid, RepeaterGrid};
    use vectorcraft_doc::text::TextStyleDef;
    use vectorcraft_doc::{Appearance, AppearanceItem, BlendSpec, Document, Node, NodeKind, RepeatKind, RepeatSpec, StrokeLayer, WidthProfile};
    use vectorcraft_engine::cmd::fileio::{
        BLEND_STROKES, BRUSH_PROFILE, CHARACTER_STYLES, ENVELOPE_STROKES, HEX_GRID, MOCKUP, PARAGRAPH_CHARACTERS, SMOOTH_MIDPOINTS,
    };
    let area = Rect::new(20.0, 20.0, 60.0, 60.0);
    let square = |id: u64| Node::path(NodeId(id), shapes::rectangle(area), Appearance::default_art());
    let stroked = |stroke: StrokeLayer| {
        let mut n = square(50);
        n.appearance.items = vec![AppearanceItem::Stroke(stroke)];
        n
    };
    let two = || vec![Arc::new(square(51)), Arc::new(square(52))];
    let mut gradient = Gradient { midpoints: MidpointCurve::Smooth, ..Gradient::default() };
    gradient.stops[0].midpoint = 0.25;
    let smooth = stroked(StrokeLayer::new(Paint::Gradient(Box::new(GradientPaint::new(gradient))), 1.0));
    let mut brush = StrokeLayer::new(Paint::solid(Color::BLACK), 1.0);
    brush.brush = Some("Round".into());
    brush.set_width_profile(Some(WidthProfile { points: vec![(0.0, 1.0, 1.0), (1.0, 0.2, 0.2)] }));
    let envelope = NodeKind::Envelope {
        content: vec![Arc::new(square(51))],
        kind: Box::new(EnvelopeKind::Warp { style: "arc".into(), bend: 50.0, h: 0.0, v: 0.0, horizontal: true, version: 0 }),
        fidelity: 50.0,
        editing: false,
        options: EnvelopeOptions { keep_stroke_weight: true, ..EnvelopeOptions::NEW },
        frame: Box::new(Affine::IDENTITY),
    };
    let blend = NodeKind::Blend { children: two(), spec: Box::new(BlendSpec { rings: true, ..BlendSpec::default() }) };
    let grid = RepeaterGrid { hex: Some(HexGrid::default()), ..RepeaterGrid::for_source(area) };
    let repeater = NodeKind::Repeat(RepeatSpec { kind: RepeatKind::Repeater(Box::new(grid)), source: two() });
    let all = [SMOOTH_MIDPOINTS, BRUSH_PROFILE, ENVELOPE_STROKES, BLEND_STROKES, HEX_GRID, MOCKUP, PARAGRAPH_CHARACTERS, CHARACTER_STYLES];
    for (object, own) in [
        (square(50), None),
        (smooth, Some(SMOOTH_MIDPOINTS)),
        (stroked(brush), Some(BRUSH_PROFILE)),
        (Node::new(NodeId(50), envelope), Some(ENVELOPE_STROKES)),
        (Node::new(NodeId(50), blend), Some(BLEND_STROKES)),
        (Node::new(NodeId(50), repeater), Some(HEX_GRID)),
        (square(50), Some(PARAGRAPH_CHARACTERS)),
        (square(50), Some(CHARACTER_STYLES)),
    ] {
        let mut doc = Document::new(200.0, 200.0);
        let layer = doc.layers[0].id;
        doc.insert(Some(layer), 0, object).unwrap();
        let mut style = TextStyleDef::new("Body", Default::default());
        if own == Some(PARAGRAPH_CHARACTERS) {
            style.char_attrs.insert("size".into(), json!(20.0));
            doc.para_styles.push(style);
        } else if own == Some(CHARACTER_STYLES) {
            style.attrs.insert("fill_opacity".into(), json!(1.0));
            doc.char_styles.push(style);
        }
        let mut s = Session::new();
        open(&mut s, "late.vectorcraft", &vectorcraft_format::save(&doc, false));
        for (version, old) in [(5, true), (6, false)] {
            let r = s.execute("file.saveCopy", &json!({"version": version, "preview": false, "pdfCompatible": false})).unwrap();
            for warning in all {
                let want = usize::from(old && own == Some(warning));
                assert_eq!(warnings_of(&r, warning), want, "{own:?}, version {version}, {warning}: {}", r["warnings"]);
            }
        }
    }
}

/// An SVG file with one line of type at 30% fill opacity.
const SEE_THROUGH_SVG: &str =
    r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><text x="20" y="50" font-size="24" fill-opacity="0.3">Glass</text></svg>"#;

/// See-through type that is left only in the art of a stored brush is reported too.
#[test]
fn a_save_warns_of_see_through_type_in_a_stored_brush() {
    use vectorcraft_engine::cmd::fileio::SEE_THROUGH_TYPE;
    let mut s = Session::new();
    open(&mut s, "type.svg", SEE_THROUGH_SVG.as_bytes());
    let mut ids = vec![];
    s.doc().unwrap().doc.layers[0].walk(&mut |n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)) {
            ids.push(n.id.0);
        }
    });
    assert_eq!(ids.len(), 1, "the type of the file");
    for (kept, warned) in [(true, 1), (false, 0)] {
        if kept {
            s.execute("brush.new", &json!({"type": "scatter", "name": "Glass", "ids": ids})).unwrap();
            s.execute("edit.clear", &json!({"ids": ids})).unwrap();
            assert!(vectorcraft_brush::find(&s.doc().unwrap().doc, "Glass").is_some(), "the brush is stored");
        } else {
            s.execute("brush.delete", &json!({"name": "Glass"})).unwrap();
        }
        let r = s.execute("file.saveCopy", &json!({"version": 5, "preview": false, "pdfCompatible": false})).unwrap();
        assert_eq!(warnings_of(&r, SEE_THROUGH_TYPE), warned, "with the brush: {kept}: {}", r["warnings"]);
    }
}

/// An app that reads only versions below 4 takes Color Halftone radii of 4 to 127 pt: 8 px at 300 ppi
/// is under that and is reported, 20 px is within it.
#[test]
fn a_save_for_an_older_version_warns_of_halftone_radii_it_cannot_hold() {
    for (radius, limited) in [(8.0, true), (20.0, false)] {
        for version in 1..=vectorcraft_format::VERSION {
            let params = json!({"maxRadius": radius});
            let mut s = with_effect(vectorcraft_doc::Effect { id: "pixelate.colorHalftone".into(), params, visible: true });
            let r = s.execute("file.saveCopy", &json!({"version": version, "preview": false, "pdfCompatible": false})).unwrap();
            let warned = usize::from(limited && version < 4);
            assert_eq!(warnings_of(&r, "Color Halftone"), warned, "{radius} px, version {version}: {}", r["warnings"]);
        }
    }
}

/// A save records the date the document was made in, so the same commands twice gave different
/// bytes (#2880). A pinned date makes them identical — `file.new {created}` here, and
/// `SOURCE_DATE_EPOCH` for an export that takes no date param. The PDF a native file carries by
/// default is dated by the document's dates, not by the time of writing.
#[test]
fn a_pinned_date_makes_saves_byte_identical() {
    let once = |t: i64| {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 400, "height": 200, "created": t})).unwrap();
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
        saved(&mut s, json!({}))
    };
    let at = 1_791_208_980;
    let pdf = vectorcraft_format::pdf_content(&once(at)).expect("a native save carries a PDF by default");
    let info = vectorcraft_pdf::file_info(&pdf, None).unwrap();
    assert_eq!((info.created, info.modified), (Some(at), Some(at)), "the PDF has the document's dates");
    assert_eq!(once(at), once(at), "the same document and date give the same bytes");
    // The date really is in the bytes, so the comparison above is not vacuous.
    assert_ne!(once(at), once(at + 1), "another date shows in the bytes");
}
