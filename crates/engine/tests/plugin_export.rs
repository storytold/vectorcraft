//! Exporter plug-ins (`"kind": "exporter"`, docs/plugins.md › Exporters) through the engine: the
//! formats they add to `document.formats` and `document.export`, the document and parameters they
//! are given, and what is written when they succeed, decline, misbehave or are cancelled.
//!
//! A test binary of its own: installed plug-ins are process-wide, and the unit tests that check the
//! exact list of formats would see these ones.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::{EngineError, Session};
use vectorcraft_plugins::wat::{self as tpl, Echo};

/// A document with one rectangle.
fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s
}

/// Installs the plug-in written in WAT `src` → its `plugin.list` entry.
fn install(s: &mut Session, src: &str) -> Value {
    let wasm = wat::parse_str(src).unwrap_or_else(|e| panic!("bad test WAT: {e}"));
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap()
}

/// The file a `document.export` without a path gives back.
fn exported(r: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().expect("dataBase64")).unwrap()
}

/// A fresh folder for files this test writes.
fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vc-plugin-export-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn path_of(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn an_exporter_adds_a_write_only_format_while_it_is_installed() {
    let mut s = session();
    let entry = install(&mut s, &tpl::returning(&tpl::exporter("test.list", r#"["tsl","tsl2"]"#, "{}"), r#"{"dataBase64":""}"#));
    assert_eq!((&entry["kind"], &entry["format"], &entry["extensions"]), (&json!("exporter"), &json!("plugin.test.list"), &json!(["tsl", "tsl2"])));
    let formats = s.execute("document.formats", &json!({})).unwrap();
    let listed = formats["formats"].as_array().unwrap().iter().find(|f| f["id"] == "plugin.test.list").expect("listed");
    assert_eq!((&listed["label"], &listed["extensions"]), (&json!("Test test.list"), &json!(["tsl", "tsl2"])));
    assert_eq!((&listed["read"], &listed["write"], &listed["plugin"]), (&json!(false), &json!(true), &json!("test.list")));
    assert!(formats["writable"].as_array().unwrap().contains(&json!("plugin.test.list")));
    assert!(!formats["readable"].as_array().unwrap().contains(&json!("plugin.test.list")));
    assert!(fileio::export_extensions().contains(&"tsl"));
    assert_eq!(fileio::format(".TSL2").map(|f| f.id), Some("plugin.test.list"), "by any of its extensions, in any case");
    assert_eq!(fileio::format("plugin.test.list").map(|f| f.label), Some("Test test.list"));

    s.execute("plugin.remove", &json!({"id": "test.list"})).unwrap();
    let formats = s.execute("document.formats", &json!({})).unwrap();
    assert!(!formats["writable"].as_array().unwrap().contains(&json!("plugin.test.list")));
    assert!(fileio::format("tsl").is_none());
    let e = s.execute("document.export", &json!({"format": "plugin.test.list"})).unwrap_err();
    assert!(e.to_string().contains("unknown format"), "{e}");
}

/// The exporter receives the native document JSON without optional save renditions or preference
/// metadata. Large image bytes stay in the saved file's tail; plug-in input stays compact.
#[test]
fn the_exporter_is_given_the_native_file_s_json() {
    let mut s = session();
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.input", r#"["tsi"]"#, "{}"), Echo::Input));
    // Noise, so the PNG is large enough to go after the JSON in a native file.
    let mut seed = 1_u32;
    let noise = image::RgbaImage::from_fn(64, 64, |_, _| {
        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let [r, g, b, _] = seed.to_be_bytes();
        image::Rgba([r, g, b, 255])
    });
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = noise.into();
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
    assert!(png.len() >= vectorcraft_format::INLINE_MAX, "{} bytes", png.len());
    s.execute("file.place", &json!({"name": "noise.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();

    let r = s.execute("document.export", &json!({"format": "plugin.test.input"})).unwrap();
    assert_eq!(r["format"], "plugin.test.input");
    let given = exported(&r);
    let saved = exported(&s.execute("document.save", &json!({})).unwrap());
    assert!(saved.len() > given.len() + png.len(), "the image data follows the JSON in the saved file");
    let doc: Value = serde_json::from_slice(&given).unwrap();
    let mut saved_json: Value = serde_json::from_slice(vectorcraft_format::json_part(&saved)).unwrap();
    assert!(saved_json.get("pdf").is_some(), "a default application save carries a PDF");
    assert_eq!(saved_json["pdfCompatible"], true);
    assert!(saved_json.get("preview").is_some(), "a default application save carries a preview");
    assert!(
        doc.get("pdf").is_none() && doc.get("pdfCompatible").is_none() && doc.get("preview").is_none(),
        "the plug-in input omits optional save members"
    );
    let saved_members = saved_json.as_object_mut().unwrap();
    saved_members.remove("pdf");
    saved_members.remove("pdfCompatible");
    saved_members.remove("preview");
    assert_eq!(doc, saved_json, "the native document JSON without optional save members");
    assert!(!given.contains(&b'\n'), "without indentation");
    assert_eq!((&doc["format"], &doc["version"]), (&json!("vectorcraft"), &json!(vectorcraft_format::LIVE_STAR_SINCE)));
    let images = doc["images"].as_object().unwrap();
    let image = images.values().next().unwrap();
    assert_eq!(images.len(), 1);
    assert!(image.get("blob").is_some() && image.get("data").is_none(), "{image}");
}

/// An exporter is given a document whose artboard is larger than the canvas, which can't be saved to a
/// native file.
#[test]
fn an_exporter_is_given_a_document_whose_artboard_is_larger_than_the_canvas() {
    let mut s = Session::new();
    let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="5000000" height="100"><rect width="10" height="10"/></svg>"#;
    s.execute("document.open", &json!({"name": "wide.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let width = doc.artboards[0].rect.width();
    assert!(vectorcraft_format::save_with(doc, &vectorcraft_format::SaveOptions::default()).is_err());
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.wide", r#"["tsw"]"#, "{}"), Echo::Input));
    let r = s.execute("document.export", &json!({"format": "plugin.test.wide"})).unwrap();
    let given: Value = serde_json::from_slice(&exported(&r)).unwrap();
    assert_eq!(given["document"]["artboards"][0]["rect"]["x1"], width);
}

/// What filter plug-ins keep with the document reaches an exporter with the rest of the document:
/// a plotter's exporter finds the pens a setup filter kept (`document.unknown.pluginData`, by
/// plug-in id).
#[test]
fn an_exporter_finds_what_filters_keep_with_the_document() {
    let mut s = session();
    s.execute("select.none", &json!({})).unwrap();
    let pens = json!({"pens": [{"slot": 1, "width": 0.3}, {"slot": 2, "width": 0.5}]});
    let setup = json!({"objects": [], "documentData": pens});
    install(&mut s, &tpl::returning(&tpl::manifest("test.setup", "filter", "{}"), &setup.to_string()));
    s.execute("plugin.run", &json!({"id": "test.setup"})).unwrap();
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.pens", r#"["tsd"]"#, "{}"), Echo::Input));
    let r = s.execute("document.export", &json!({"format": "plugin.test.pens"})).unwrap();
    let doc: Value = serde_json::from_slice(&exported(&r)).unwrap();
    assert_eq!(doc["document"]["unknown"][vectorcraft_doc::plugin_data::PLUGIN_DATA], json!({"test.setup": pens}));
}

#[test]
fn the_exporter_is_given_its_parameters_and_the_file_it_writes() {
    let dir = tmp_dir("params");
    let mut s = session();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4},"mode":{"type":"choice","options":["fast","fine"],"default":"fast"}}"#;
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.params", r#"["tsp","tsq"]"#, params), Echo::Params));
    let sent = |r: &Value| -> Value { serde_json::from_slice(&exported(r)).unwrap() };

    // The defaults, and without a path its first extension and the document's name.
    let r = s.execute("document.export", &json!({"format": "plugin.test.params"})).unwrap();
    let got = sent(&r);
    assert_eq!((&got["density"], &got["mode"]), (&json!(4.0), &json!("fast")));
    assert_eq!((&got["_context"]["mode"], &got["_context"]["extension"]), (&json!("export"), &json!("tsp")));
    let title = s.doc().unwrap().doc.title.clone();
    assert_eq!(got["_context"]["name"], json!(title));
    // Data Recovery's name for a document has no extension: the exporter gets the name of the file.
    let st = s.doc_mut().unwrap();
    std::sync::Arc::make_mut(&mut st.doc).title = "logo.svg".into();
    st.mark_recovered();
    for cmd in ["document.export", "document.exportSelection", "document.serialize"] {
        let r = s.execute(cmd, &json!({"format": "plugin.test.params"})).unwrap();
        assert_eq!(sent(&r)["_context"]["name"], "logo.svg", "{cmd}");
    }

    // Given ones, clamped as a filter's are, and the path's extension when the exporter lists it.
    let path = dir.join("Poster.tsq");
    let r = s.execute("document.export", &json!({"path": path_of(&path), "params": {"density": 12, "mode": "fine"}})).unwrap();
    assert_eq!(r["format"], "plugin.test.params");
    let mut written: Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    for key in ["fuel", "timeMs"] {
        assert!(written["_context"][key].as_u64().is_some_and(|f| f > 0), "{key}: {written}");
        written["_context"].as_object_mut().unwrap().remove(key);
    }
    assert_eq!(written, json!({"density": 10.0, "mode": "fine", "_context": {"mode": "export", "extension": "tsq", "name": "Poster"}}));

    // Bad parameters fail before the plug-in runs, and nothing is written.
    let bad = dir.join("Bad.tsp");
    let e = s.execute("document.export", &json!({"path": path_of(&bad), "params": {"mode": "slow"}})).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
    assert!(!bad.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

/// Export for Screens writes an exporter's format from a row, with the row's `params`, and takes
/// settings for that format.
#[test]
fn export_for_screens_takes_an_exporter_s_format_and_params() {
    let mut s = session();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.screens", r#"["tss"]"#, params), Echo::Params));
    let r = s.execute("document.exportForScreens", &json!({"formats": [{"format": "plugin.test.screens", "params": {"density": 7}}]})).unwrap();
    let file = &r["files"][0];
    assert!(file["name"].as_str().unwrap().ends_with(".tss"), "{r}");
    let got: Value = serde_json::from_slice(&vectorcraft_format::base64_decode(file["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert_eq!(got["density"], json!(7.0));
    let settings = json!({"formats": [{"format": "plugin.test.screens"}], "settings": {"plugin.test.screens": {"params": {"density": 2}}}});
    s.execute("document.exportForScreens", &settings).unwrap();
}

/// Export commands refuse undeclared plug-in parameters, suggest the nearest declared name, and write nothing.
/// Serialization without a format uses the native format even when the path has a plug-in extension.
/// Replayed steps and saved presets export without undeclared plug-in parameters.
#[test]
fn a_parameter_the_exporter_does_not_declare_is_refused() {
    let dir = tmp_dir("undeclared");
    let mut s = session();
    let declared = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.undeclared", r#"["tsu"]"#, declared), Echo::Params));
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.undeclared.none", r#"["tsun"]"#, "{}"), Echo::Params));
    let format = "plugin.test.undeclared";
    let params = json!({"density": 7, "densty": 2});
    let row = json!({"format": format, "params": params});
    let plain = json!({"format": format});
    let out = path_of(&dir);
    let file = path_of(&dir.join("Out.tsu"));
    let calls = [
        ("document.export", json!({"format": format, "params": params}), ""),
        ("document.export", json!({"path": file, "params": params}), ""),
        ("document.exportSelection", json!({"path": file, "params": params}), ""),
        ("document.serialize", json!({"format": format, "params": params}), ""),
        ("document.exportForScreens", json!({"folder": out, "formats": [plain, row]}), "formats[1]."),
        (
            "document.exportForScreens",
            json!({"folder": out, "formats": [plain], "settings": {"plugin.test.undeclared": {"params": params}}}),
            "settings.plugin.test.undeclared.",
        ),
        ("assets.settings.set", json!({"formats": [row]}), "formats[0]."),
    ];
    for (cmd, call, within) in &calls {
        let e = s.execute(cmd, call).unwrap_err();
        let want = format!("unknown parameter `{within}params.densty`; did you mean `{within}params.density`?");
        assert!(matches!(e, EngineError::BadParams { .. }), "{cmd}: {e}");
        assert!(e.to_string().contains(&want), "{cmd}: {e}");
    }
    s.execute("document.serialize", &json!({"path": file, "params": params})).unwrap();
    // A name that is near no parameter is answered with the parameters there are.
    for (format, why) in [(format, "`params` takes: density"), ("plugin.test.undeclared.none", "the plug-in takes no parameters")] {
        let e = s.execute("document.export", &json!({"format": format, "params": {"zzzzzzzz": 1}})).unwrap_err();
        assert!(e.to_string().contains(&format!("unknown parameter `params.zzzzzzzz`; {why}")), "{e}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing is written");

    let sent = |base64: &Value| -> Value {
        let bytes = vectorcraft_format::base64_decode(base64.as_str().expect("the file in base64")).unwrap();
        serde_json::from_slice(&bytes).unwrap()
    };
    let replayed = s.replay("document.export", &json!({"format": format, "params": params})).unwrap();
    let replayed = sent(&replayed["dataBase64"]);
    assert_eq!((&replayed["density"], replayed.get("densty")), (&json!(7.0), None));
    let replayed = s.replay("document.exportForScreens", &json!({"formats": [row]})).unwrap();
    assert_eq!(sent(&replayed["files"][0]["dataBase64"])["density"], json!(7.0));

    let presets = json!({"format": "vcexportpresets", "presets": [{"name": "Old", "settings": {"formats": [row]}}]});
    s.execute("document.exportPresets.import", &json!({"data": presets.to_string()})).unwrap();
    let r = s.execute("document.exportForScreens", &json!({"exportPreset": "Old"})).unwrap();
    assert_eq!(sent(&r["files"][0]["dataBase64"])["density"], json!(7.0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// Only the selected objects, with `selectedOnly`, as for the built-in formats.
#[test]
fn selected_only_hands_over_the_selection() {
    let mut s = session();
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.selection", r#"["tse"]"#, "{}"), Echo::Input));
    let ellipse = s.execute("shape.ellipse", &json!({"x": 200, "y": 10, "width": 50, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [ellipse]})).unwrap();
    let count = |r: &Value| String::from_utf8(exported(r)).unwrap().matches("\"anchors\"").count();
    let all = count(&s.execute("document.export", &json!({"format": "plugin.test.selection"})).unwrap());
    let selected = count(&s.execute("document.export", &json!({"format": "plugin.test.selection", "selectedOnly": true})).unwrap());
    assert!(selected >= 1 && selected < all, "{selected} of {all} paths");
}

/// A built-in format keeps its extension: an exporter that lists `svg` too writes it only when
/// asked for by its format id.
#[test]
fn built_in_formats_keep_their_extensions() {
    let dir = tmp_dir("builtin");
    let mut s = session();
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.svgtoo", r#"["tsv","svg"]"#, "{}"), Echo::Params));
    assert_eq!(fileio::format("svg").map(|f| f.id), Some("svg"));
    let svg = dir.join("a.svg");
    s.execute("document.export", &json!({"path": path_of(&svg)})).unwrap();
    assert!(String::from_utf8(std::fs::read(&svg).unwrap()).unwrap().contains("<svg"), "the built-in SVG");
    s.execute("document.export", &json!({"path": path_of(&svg), "format": "plugin.test.svgtoo"})).unwrap();
    let sent: Value = serde_json::from_slice(&std::fs::read(&svg).unwrap()).unwrap();
    assert_eq!(sent["_context"]["extension"], "svg", "an extension it lists, asked for by its format id");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn declines_and_bad_output_write_nothing_and_warnings_come_back() {
    let dir = tmp_dir("output");
    let mut s = session();
    let cases = [
        ("test.declines", r#"{"error":"Nothing to plot."}"#, "Nothing to plot."),
        ("test.badbase64", r#"{"dataBase64":"@@@"}"#, "`dataBase64` is not valid base64"),
        ("test.nodata", r#"{"warnings":[]}"#, "dataBase64"),
    ];
    for (id, output, why) in cases {
        install(&mut s, &tpl::returning(&tpl::exporter(id, r#"["tsd"]"#, "{}"), output));
        let path = dir.join(format!("{id}.tsd"));
        let e = s.execute("document.export", &json!({"path": path_of(&path), "format": format!("plugin.{id}")})).unwrap_err();
        assert!(e.to_string().contains(why), "{id}: {e}");
        assert!(!path.exists(), "{id}: nothing written");
    }
    install(
        &mut s,
        &tpl::returning(&tpl::exporter("test.warns", r#"["tsw"]"#, "{}"), r#"{"dataBase64":"SGk=","warnings":["3 colours over the limit"]}"#),
    );
    let path = dir.join("w.tsw");
    let r = s.execute("document.export", &json!({"path": path_of(&path)})).unwrap();
    assert_eq!((r["bytes"].as_u64(), &r["warnings"]), (Some(2), &json!(["3 colours over the limit"])));
    assert_eq!(std::fs::read(&path).unwrap(), b"Hi");
    // An exporter is not a filter.
    let e = s.execute("plugin.run", &json!({"id": "test.warns"})).unwrap_err();
    assert!(e.to_string().contains("document.export"), "{e}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An export a limit stops says which plug-in and which limit stopped it, and what this export had
/// of that limit: here one that never returns, held to a small instruction budget and to a time
/// budget that has passed at the first check between two slices. A document larger than the
/// exporter takes is not handed over, and the error says so rather than that the exporter
/// stopped. Nothing is written.
#[test]
fn an_export_past_a_limit_names_the_plug_in_and_the_limit() {
    use vectorcraft_plugins::{Limits, Plugin, registry};
    let dir = tmp_dir("limits");
    let small_memory = Limits { max_memory_bytes: 1 << 16, ..Limits::default() };
    let cases = [
        ("test.stop.fuel", Limits { export_fuel: 1_000_000, ..Limits::default() }, "stopped at its instruction budget ("),
        ("test.stop.time", Limits { export_fuel: 1_000_000_000, export_wall_time_ms: 0, ..Limits::default() }, "stopped at its time budget ("),
        ("test.stop.size", small_memory.clone(), "the document is too large for the exporter"),
    ];
    let mut s = session();
    // A document larger than half the small memory budget, as an exporter that returns it sees it.
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.stop.echo", r#"["tle"]"#, "{}"), Echo::Input));
    let handed = |s: &mut Session| exported(&s.execute("document.export", &json!({"format": "plugin.test.stop.echo"})).unwrap()).len();
    while handed(&mut s) <= small_memory.max_memory_bytes / 2 {
        for _ in 0..20 {
            s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
        }
    }
    s.execute("plugin.remove", &json!({"id": "test.stop.echo"})).unwrap();
    for (id, limits, why) in &cases {
        let wasm = wat::parse_str(tpl::module(&tpl::exporter(id, r#"["tlm"]"#, "{}"), "(loop $l (br $l)) (i64.const 0)", "", 1)).unwrap();
        registry::install(Plugin::load(&wasm, limits.clone()).unwrap()).unwrap();
        let path = dir.join(format!("{id}.tlm"));
        let e = s.execute("document.export", &json!({"path": path_of(&path), "format": format!("plugin.{id}")})).unwrap_err().to_string();
        registry::remove(id);
        assert!(e.contains(&format!("“Test {id}”")) && e.contains(why) && e.contains("no file was written"), "{id}: {e}");
        assert!(!path.exists(), "{id}: nothing written");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The parameters count with the document: a document the exporter takes with its default
/// parameters is too large with a long text parameter, and the error says so rather than that the
/// exporter stopped at its memory budget.
#[test]
fn the_parameters_count_toward_what_an_exporter_takes() {
    use vectorcraft_plugins::{Limits, Plugin, manifest::MAX_TEXT, registry};
    let dir = tmp_dir("limits-params");
    let limits = Limits { max_memory_bytes: 1 << 16, export_fuel: 1_000_000, ..Limits::default() };
    let half = limits.max_memory_bytes / 2;
    let mut s = session();
    // A document that leaves less room than a long text parameter takes, and more than the default.
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.params.echo", r#"["tpe"]"#, "{}"), Echo::Input));
    let handed = |s: &mut Session| exported(&s.execute("document.export", &json!({"format": "plugin.test.params.echo"})).unwrap()).len();
    while handed(&mut s) + MAX_TEXT * 3 / 4 <= half {
        s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    }
    let room = half - handed(&mut s);
    s.execute("plugin.remove", &json!({"id": "test.params.echo"})).unwrap();
    assert!(room > MAX_TEXT / 8 && room < MAX_TEXT, "room left for the parameters: {room}");
    let id = "test.params.size";
    let params = format!(r#"{{"note":{{"type":"string","maxLength":{MAX_TEXT},"default":""}}}}"#);
    let wasm = wat::parse_str(tpl::module(&tpl::exporter(id, r#"["tps"]"#, &params), "(loop $l (br $l)) (i64.const 0)", "", 1)).unwrap();
    registry::install(Plugin::load(&wasm, limits).unwrap()).unwrap();
    let export = |s: &mut Session, note: &str| {
        let path = dir.join(format!("{}.tps", note.len()));
        let e = s
            .execute("document.export", &json!({"path": path_of(&path), "format": format!("plugin.{id}"), "params": {"note": note}}))
            .unwrap_err()
            .to_string();
        assert!(!path.exists(), "nothing written: {e}");
        e
    };
    let fits = export(&mut s, "");
    let over = export(&mut s, &"x".repeat(MAX_TEXT));
    registry::remove(id);
    // With a short note the exporter is handed the document (here it then runs out of its own memory).
    assert!(!fits.contains("too large"), "the document fits with a short note: {fits}");
    assert!(over.contains("the document is too large for the exporter") && over.contains("no file was written"), "{over}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Background Export's Cancel stops an exporter between two slices of its budget: here one that
/// never returns after it reports its first step, cancelled when that report arrives, so the cancel
/// lands while it is running.
#[test]
fn a_cancelled_export_stops_the_exporter() {
    let mut s = session();
    let manifest = r#"{"id":"test.spins","name":"Test test.spins","version":"1","kind":"exporter","api":2,"extensions":["tss"],"params":{},"permissions":["doc.read","export.write","progress"]}"#;
    let spins = "(call $vc_progress (i64.const 1) (i64.const 7)) (loop $l (br $l))";
    let wasm = wat::parse_str(tpl::reporting(manifest, spins, r#"{"dataBase64":""}"#)).unwrap();
    let grant = json!(["doc.read", "export.write", "progress"]);
    s.allow_plugin_grants_from_requests();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    let token = vectorcraft_doc::cancel::CancelToken::new();
    let reports = std::rc::Rc::new(std::cell::Cell::new(0));
    let sink: vectorcraft_doc::cancel::ProgressSink = {
        let (token, reports) = (token.clone(), reports.clone());
        std::rc::Rc::new(move |done, total, _| {
            if (done, total) == (1, 7) {
                reports.set(reports.get() + 1);
                token.cancel();
            }
        })
    };
    let r = vectorcraft_doc::cancel::scope(&token, Some(sink), || s.execute("document.export", &json!({"format": "plugin.test.spins"})));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!(reports.get(), 1, "cancelled once the exporter was running, not before");
}

/// An exporter that asks for a heavy budget installs only once the user agrees, as a heavy filter
/// does, and is told so in an export's terms; once installed, its exports get more instructions
/// than a plain exporter's.
#[test]
fn a_heavy_exporter_installs_once_the_user_agrees() {
    let mut s = session();
    s.allow_plugin_grants_from_requests();
    let id = "test.heavy.exporter";
    let manifest = tpl::exporter(id, r#"["thx"]"#, "{}").replace(r#""kind":"exporter""#, r#""kind":"exporter","budget":"heavy""#);
    let data = vectorcraft_format::base64_encode(&wat::parse_str(tpl::returning(&manifest, r#"{"dataBase64":""}"#)).unwrap());
    assert_eq!(s.execute("plugin.inspect", &json!({"dataBase64": data})).unwrap()["budget"], "heavy");
    let e = s.execute("plugin.install", &json!({"dataBase64": data})).unwrap_err().to_string();
    assert!(e.contains("heavy budget") && e.contains("each export") && e.contains("allowHeavy"), "{e}");
    assert!(vectorcraft_plugins::registry::get(id).is_none());
    let info = s.execute("plugin.install", &json!({"dataBase64": data, "allowHeavy": true})).unwrap();
    assert_eq!((info["budget"].as_str(), info["format"].as_str()), (Some("heavy"), Some("plugin.test.heavy.exporter")));
    let p = vectorcraft_plugins::registry::get(id).unwrap();
    assert_eq!(vectorcraft_plugins::export::limits(&p).fuel_base, vectorcraft_plugins::Limits::default().heavy_export_fuel);
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

/// Every string in `v`, at any depth.
fn strings_in(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(items) => items.iter().for_each(|v| strings_in(v, out)),
        Value::Object(map) => map.values().for_each(|v| strings_in(v, out)),
        _ => {}
    }
}

/// A confined caller: an exporter, given the native document's JSON, is not run for a document
/// that links a JavaScript file, a data set's image or a placed file outside the read roots. Every
/// command whose file would hold the link refuses, before any file or folder is written, with an
/// error that names no file or folder, and the document keeps its links. A data set's image inside the
/// roots is given to it, the JSON it is given leaves out an Export for Screens folder outside them,
/// and the person's export gives it every path as stored.
#[test]
fn a_confined_exporter_is_refused_stored_paths_outside_the_read_roots() {
    use vectorcraft_engine::file_access::{AutomationRoots, confine};

    let away = tmp_dir("confined-away");
    let home = tmp_dir("confined-home");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 200})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s.execute("assets.add", &json!({"ids": [r["id"]]})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    install(&mut s, &tpl::echo_exporter(&tpl::exporter("test.confined", r#"["tsc"]"#, "{}"), Echo::Input));
    let format = "plugin.test.confined";
    let roots = AutomationRoots::new(&[home.as_path()], &[home.as_path()]).unwrap();
    let out = path_of(&home.join("out"));
    let outputs = [
        ("document.serialize", json!({"format": format})),
        ("document.export", json!({"format": format})),
        ("document.export", json!({"format": format, "path": path_of(&home.join("export.tsc"))})),
        ("document.exportSelection", json!({"format": format})),
        ("document.exportForScreens", json!({"folder": out, "formats": [{"format": format}]})),
        ("assets.export", json!({"folder": out, "formats": [{"format": format}]})),
    ];
    let hidden = [path_of(&away), path_of(&home)];
    // `but`: the commands whose file does not hold the path. The files of an asset and of the
    // selection hold their own art and what it uses.
    let refused = |s: &mut Session, why: &str, but: &[&str]| {
        for (cmd, p) in outputs.iter().filter(|(cmd, _)| !but.contains(cmd)) {
            let e = confine(roots.as_ref(), || s.execute(cmd, p)).expect_err(&format!("{cmd} {p}: {why}"));
            assert!(matches!(e, EngineError::BadParams { .. }), "{cmd} {p}: {e:?}");
            let e = e.to_string();
            assert!(e.contains(why), "{cmd} {p}: {e}");
            for h in &hidden {
                assert!(!e.contains(h.as_str()), "{cmd} {p} names {h}: {e}");
            }
        }
        assert_eq!(std::fs::read_dir(&home).unwrap().count(), 0, "nothing is written");
    };
    // The strings of the JSON the exporter is given.
    let given = |s: &mut Session, confined: bool| {
        let p = json!({"format": format});
        let r = if confined { confine(roots.as_ref(), || s.execute("document.export", &p)) } else { s.execute("document.export", &p) };
        let mut found = vec![];
        strings_in(&serde_json::from_slice(&exported(&r.unwrap())).unwrap(), &mut found);
        found
    };

    let script = path_of(&away.join("menu.js"));
    s.execute("svgInteractivity.addFile", &json!({"file": script})).unwrap();
    refused(&mut s, "a linked JavaScript file is outside the read roots", &[]);
    assert!(given(&mut s, false).contains(&script), "the person's export");
    s.execute("svgInteractivity.removeFile", &json!({"file": script})).unwrap();

    let set_image = |s: &mut Session, path: &str| {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let values = [("Photo".to_string(), vectorcraft_doc::DataValue::Image(path.into()))].into_iter().collect();
        doc.variables.datasets = vec![vectorcraft_doc::DataSet { name: "Row 1".into(), values }];
    };
    let photo = path_of(&away.join("photo.png"));
    set_image(&mut s, &photo);
    refused(&mut s, "a linked image file is outside the read roots", &["document.exportSelection", "assets.export"]);
    // The rectangle does not use the data set.
    let r = confine(roots.as_ref(), || s.execute("document.exportSelection", &json!({"format": format}))).unwrap();
    let mut found = vec![];
    strings_in(&serde_json::from_slice(&exported(&r)).unwrap(), &mut found);
    assert!(!found.contains(&photo), "{found:?}");
    assert!(given(&mut s, false).contains(&photo), "the person's export");
    let inside = path_of(&home.join("photo.png"));
    set_image(&mut s, &inside);
    assert!(given(&mut s, true).contains(&inside), "an image inside the read roots");
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).variables.datasets.clear();

    let folder = path_of(&away.join("screens"));
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).export_settings = serde_json::from_value(json!({"folder": folder})).unwrap();
    assert!(!given(&mut s, true).contains(&folder), "the export folder is left out");
    assert!(given(&mut s, false).contains(&folder), "the person's export");
    assert_eq!(s.doc().unwrap().doc.export_settings.get("folder"), Some(&json!(folder)), "the document keeps it");

    let mut part = Session::new();
    part.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let placed = path_of(&away.join("part.vectorcraft"));
    part.execute("file.saveAs", &json!({"path": placed})).unwrap();
    s.execute("file.place", &json!({"path": placed, "link": true})).unwrap();
    refused(&mut s, "a linked image file is outside the read roots", &["assets.export"]);
    // The asset's file holds the rectangle alone, without the placed file.
    let r = confine(roots.as_ref(), || s.execute("assets.export", &outputs[5].1)).unwrap();
    let mut found = vec![];
    strings_in(&serde_json::from_slice(&std::fs::read(r["files"][0].as_str().unwrap()).unwrap()).unwrap(), &mut found);
    assert!(!found.contains(&placed), "{found:?}");
    let _ = std::fs::remove_dir_all(&away);
    let _ = std::fs::remove_dir_all(&home);
}
