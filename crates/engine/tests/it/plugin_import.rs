//! Importer plug-ins (`"kind": "importer"`, docs/plugins.md › Importers) through the engine: the
//! formats they add to `document.formats` and `document.open`, which files they are given, the
//! document their objects become, and what happens when they fail, decline or are canceled.
//!
//! Each test runs in a process of its own: installed plug-ins are process-wide, and a test that checks
//! the exact list of formats would see these ones.

use std::path::PathBuf;

use serde_json::{Value, json};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::{EngineError, Session};
use vectorcraft_plugins::wat::{self as tpl, Given};
use vectorcraft_plugins::{Limits, Plugin};
use vectorcraft_testkit::in_own_process;

/// An importer's output: one red rectangle from (10, 20) to (110, 70) and a warning.
const RECT: &str = r#"{"objects":[{"type":"path","name":"Box","path":{"subpaths":[{"closed":true,"anchors":[{"p":[10,20]},{"p":[110,20]},{"p":[110,70]},{"p":[10,70]}]}]},"fills":[{"type":"solid","color":{"model":"rgb","r":1,"g":0,"b":0}}]}],"warnings":["2 layers merged"]}"#;

/// An importer's output: a horizontal line from (0, 5) to (50, 5).
const LINE: &str = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,5]},{"p":[50,5]}]}]}}]}"#;

/// The `vc_run` body of an importer that never returns.
const SPINS: &str = "(loop $l (br $l)) (i64.const 0)";

/// Installs the plug-in written in WAT `src` → its `plugin.list` entry.
fn install(s: &mut Session, src: &str) -> Value {
    let wasm = wat::parse_str(src).unwrap_or_else(|e| panic!("bad test WAT: {e}"));
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap()
}

/// An importer `id` reading `extensions` (a JSON list) whose objects are the file it is given.
fn echo(s: &mut Session, id: &str, extensions: &str) -> Value {
    install(s, &tpl::module(&tpl::importer(id, extensions, "{}"), tpl::ECHO, "", 1))
}

/// `document.open` of a file `name` holding `bytes`, with more params `extra`.
fn open(s: &mut Session, name: &str, bytes: &[u8], extra: Value) -> Result<Value, EngineError> {
    let mut p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(extra.clone());
    }
    s.execute("document.open", &p)
}

/// The active document's first artboard, as `(x0, y0, x1, y1)`.
fn artboard(s: &Session) -> (f64, f64, f64, f64) {
    let r = s.doc().unwrap().doc.artboards[0].rect;
    (r.x0, r.y0, r.x1, r.y1)
}

/// How many objects the active document's first layer holds.
fn objects(s: &Session) -> usize {
    s.doc().unwrap().doc.layers[0].children().unwrap().len()
}

/// The open documents' count, the active one's index, its undo and redo steps, whether it has
/// unsaved changes, and its content.
fn state(s: &mut Session) -> (usize, Option<usize>, usize, usize, bool, Value) {
    let content = s.execute("document.inspect", &json!({})).unwrap();
    let d = s.doc().unwrap();
    (s.documents().len(), s.active_index(), d.history.undo.len(), d.history.redo.len(), d.is_dirty(), content)
}

/// Opens a document through a new importer `id`, with an undo step and a redo step → its [`state`].
fn open_edited(s: &mut Session, id: &str) -> (usize, Option<usize>, usize, usize, bool, Value) {
    install(s, &tpl::returning(&tpl::importer(id, r#"["tsk"]"#, "{}"), RECT));
    open(s, "Kept.tsk", b"?", json!({"importer": format!("plugin.{id}")})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    let before = state(s);
    assert!(before.2 > 0 && before.3 > 0, "{before:?}");
    before
}

/// Creates a fresh test folder and returns its ordinary absolute path.
fn tmp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("vc-plugin-import-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    vectorcraft_engine::cmd::findfiles::plain(std::fs::canonicalize(&d).unwrap())
}

fn path_of(p: &std::path::Path) -> String {
    p.to_string_lossy().into_owned()
}

#[test]
fn scripted_open_converts_importer_output_to_the_requested_color_space() {
    if !in_own_process("plugin_import::scripted_open_converts_importer_output_to_the_requested_color_space") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&tpl::importer("test.scriptcolorspace", r#"["tscmyk"]"#, "{}"), RECT));
    let dir = tmp_dir("scriptcolorspace");
    s.attach_script_data(dir.join("settings/Script Data"));
    let file = dir.join("drawing.tscmyk");
    std::fs::write(&file, b"importer input").unwrap();
    let script = dir.join("main.jsx");
    let path = serde_json::to_string(&file.to_string_lossy()).unwrap();
    for (argument, mode) in [
        ("", vectorcraft_doc::ColorMode::Rgb),
        (", DocumentColorSpace.CMYK", vectorcraft_doc::ColorMode::Cmyk),
        (", DocumentColorSpace.RGB", vectorcraft_doc::ColorMode::Rgb),
    ] {
        std::fs::write(&script, format!("Folder.userData; var d = app.open(new File({path}){argument}); vc.log(d.documentColorSpace);")).unwrap();
        let count = s.documents().len();
        let out = s.execute("script.run", &json!({"path": script.to_string_lossy()})).unwrap();
        assert_eq!(s.documents().len(), count + 1);
        let doc = &s.doc().unwrap().doc;
        assert_eq!(doc.color_mode, mode, "{argument}: {out}");
        let color = doc.layers[0].children().unwrap()[0].appearance.fill_paint().color().unwrap();
        if mode == vectorcraft_doc::ColorMode::Cmyk {
            assert!(matches!(color, vectorcraft_color::Color::Cmyk { .. }), "{color:?}");
            assert_eq!(out["log"], json!(["DocumentColorSpace.CMYK"]));
        } else {
            assert!(matches!(color, vectorcraft_color::Color::Rgb { .. }), "{color:?}");
            assert_eq!(out["log"], json!(["DocumentColorSpace.RGB"]));
        }
    }
    let _ = std::fs::remove_dir_all(dir);
}

/// A script's PDF open options are refused for a file the named importer reads, which is given
/// only the params, even when the file's extension is a PDF one.
#[test]
fn scripted_pdf_open_options_are_refused_for_an_importer() {
    if !in_own_process("plugin_import::scripted_pdf_open_options_are_refused_for_an_importer") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&tpl::importer("test.scriptpdfoptions", r#"["ai"]"#, "{}"), RECT));
    let dir = tmp_dir("scriptpdfoptions");
    s.attach_script_data(dir.join("settings/Script Data"));
    let file = dir.join("x.ai");
    std::fs::write(&file, b"importer input").unwrap();
    let script = dir.join("main.jsx");
    let path = serde_json::to_string(&file.to_string_lossy()).unwrap();
    for option in ["page: 1", "cropTo: 'media'", "pages: '1'", "crop: 'media'"] {
        std::fs::write(
            &script,
            format!("Folder.userData; vc.run('document.open', {{path: {path}, importer: 'plugin.test.scriptpdfoptions', {option}}});"),
        )
        .unwrap();
        let count = s.documents().len();
        let out = s.execute("script.run", &json!({"path": script.to_string_lossy()}));
        let text = format!("{out:?}");
        assert!(text.contains("PDF open options require a PDF file"), "{option}: {text}");
        assert_eq!(s.documents().len(), count, "{option}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn an_importer_adds_a_read_only_format_while_it_is_installed() {
    if !in_own_process("plugin_import::an_importer_adds_a_read_only_format_while_it_is_installed") {
        return;
    }
    let mut s = Session::new();
    let entry = echo(&mut s, "test.list", r#"["tsl","tsl2"]"#);
    assert_eq!((&entry["kind"], &entry["format"], &entry["extensions"]), (&json!("importer"), &json!("plugin.test.list"), &json!(["tsl", "tsl2"])));
    assert_eq!(entry["permissions"], json!(["import.read"]));
    let formats = s.execute("document.formats", &json!({})).unwrap();
    let listed = formats["formats"].as_array().unwrap().iter().find(|f| f["id"] == "plugin.test.list").expect("listed");
    assert_eq!((&listed["label"], &listed["extensions"]), (&json!("Test test.list"), &json!(["tsl", "tsl2"])));
    assert_eq!((&listed["read"], &listed["write"], &listed["plugin"]), (&json!(true), &json!(false), &json!("test.list")));
    assert!(formats["readable"].as_array().unwrap().contains(&json!("plugin.test.list")));
    assert!(!formats["writable"].as_array().unwrap().contains(&json!("plugin.test.list")));
    assert!(formats["openExtensions"].as_array().unwrap().contains(&json!("tsl2")));
    assert!(fileio::open_extensions().contains(&"tsl"));
    assert!(!fileio::export_extensions().contains(&"tsl"));
    assert_eq!(fileio::format(".TSL2").map(|f| f.id), Some("plugin.test.list"), "by any of its extensions, in any case");

    s.execute("plugin.remove", &json!({"id": "test.list"})).unwrap();
    let formats = s.execute("document.formats", &json!({})).unwrap();
    assert!(!formats["readable"].as_array().unwrap().contains(&json!("plugin.test.list")));
    assert!(!formats["openExtensions"].as_array().unwrap().contains(&json!("tsl")));
    assert!(fileio::format("tsl").is_none());
    assert!(open(&mut s, "a.tsl", RECT.as_bytes(), json!({})).is_err());
    assert!(s.documents().is_empty());
}

/// The new document an importer's objects go into has no symbols, so a 3D effect with a graphic is
/// refused and nothing opens, also when the active document has a symbol of that name. Without the
/// graphic the object opens with its 3D effect.
#[test]
fn an_imported_3d_effect_cannot_name_a_symbol() {
    if !in_own_process("plugin_import::an_imported_3d_effect_cannot_name_a_symbol") {
        return;
    }
    let mut s = Session::new();
    echo(&mut s, "test.graphics", r#"["tsgr"]"#);
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    let mark = s.execute("shape.rectangle", &json!({"x": 100, "y": 100, "width": 10, "height": 10})).unwrap();
    s.execute("threeD.addGraphic", &json!({"name": "Mark", "ids": [mark["id"]]})).unwrap();
    let before = state(&mut s);
    let mut file: Value = serde_json::from_str(RECT).unwrap();
    file["objects"][0]["effects"] = json!([{"id": "threeD.extrude", "params": {"graphics": [{"symbol": "Mark"}]}}]);
    let e = open(&mut s, "Solid.tsgr", file.to_string().as_bytes(), json!({})).unwrap_err().to_string();
    assert!(e.contains("objects[0].effects") && e.contains("no symbol named `Mark`"), "{e}");
    assert_eq!(state(&mut s), before);
    file["objects"][0]["effects"] = json!([{"id": "threeD.extrude"}]);
    open(&mut s, "Solid.tsgr", file.to_string().as_bytes(), json!({})).unwrap();
    let layer = &s.doc().unwrap().doc.layers[0];
    assert_eq!(layer.children().unwrap()[0].appearance.effects[0].id, "threeD.extrude");
}

/// A file of an extension only the importer lists opens as a new document of editable art, its
/// artboard the art's bounds, with the importer's warnings; Save then asks for a name.
#[test]
fn a_file_an_importer_reads_opens_as_editable_art() {
    if !in_own_process("plugin_import::a_file_an_importer_reads_opens_as_editable_art") {
        return;
    }
    let dir = tmp_dir("open");
    let mut s = Session::new();
    echo(&mut s, "test.open", r#"["tso"]"#);
    let r = open(&mut s, "Shapes.tso", RECT.as_bytes(), json!({})).unwrap();
    assert_eq!((&r["format"], &r["warnings"], &r["restored"]), (&json!("plugin.test.open"), &json!(["2 layers merged"]), &json!(false)));
    assert_eq!(s.documents().len(), 1);
    assert_eq!(objects(&s), 1);
    assert_eq!(artboard(&s), (10.0, 20.0, 110.0, 70.0));
    // Editable: the rectangle moves like any path.
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 5, "dy": 0})).unwrap();

    // A line's artboard is at least 1 pt high.
    open(&mut s, "Line.tso", LINE.as_bytes(), json!({})).unwrap();
    assert_eq!(artboard(&s), (0.0, 4.5, 50.0, 5.5));

    // Art at the edge of the canvas keeps its artboard within ±4,000,000 pt, so the document can
    // still be edited: a vertical line at x = 4,000,000 (its 1 pt moves inward) and a stroked line
    // along y = -4,000,000 (its stroke passes the edge).
    let edge = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[4000000,0]},{"p":[4000000,50]}]}]}}]}"#;
    open(&mut s, "Edge.tso", edge.as_bytes(), json!({})).unwrap();
    assert_eq!(artboard(&s), (3_999_999.0, 0.0, 4_000_000.0, 50.0));
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": -5, "dy": 0})).unwrap();
    let stroked = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,-4000000]},{"p":[50,-4000000]}]}]},"strokes":[{"paint":{"type":"solid","color":{"model":"rgb","r":0,"g":0,"b":0}},"width":10}]}]}"#;
    open(&mut s, "Stroked.tso", stroked.as_bytes(), json!({})).unwrap();
    let (x0, y0, x1, y1) = artboard(&s);
    assert!(x0 == 0.0 && x1 == 50.0 && y0 == -4_000_000.0 && y1 > y0 + 1.0, "{:?}", artboard(&s));
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.move", &json!({"dx": 0, "dy": 5})).unwrap();

    // From a path: the document keeps no path, so Save asks for a name.
    let path = dir.join("Shapes.tso");
    std::fs::write(&path, RECT).unwrap();
    let r = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap();
    assert_eq!(r["format"], "plugin.test.open");
    assert_eq!(s.doc().unwrap().path, None);
    assert!(s.doc().unwrap().doc.title.contains("Shapes"), "{}", s.doc().unwrap().doc.title);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A built-in format keeps its files: an importer that lists `svg` is given an `.svg` only when
/// `importer` names it, and a file with a built-in format's content opens with the built-in reader
/// whatever its extension.
#[test]
fn built_in_formats_keep_their_files() {
    if !in_own_process("plugin_import::built_in_formats_keep_their_files") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&tpl::importer("test.svgtoo", r#"["tsv","svg"]"#, "{}"), RECT));
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><rect width="10" height="10"/></svg>"#;
    assert_eq!(open(&mut s, "a.svg", svg, json!({})).unwrap()["format"], "svg");
    // A damaged SVG reports the SVG reader's error; the importer isn't tried instead.
    match open(&mut s, "b.svg", b"<svg not closed", json!({})) {
        Ok(r) => assert_eq!(r["format"], "svg"),
        Err(e) => assert!(!e.to_string().contains("importer"), "{e}"),
    }
    // Named, the importer opens an .svg.
    let r = open(&mut s, "c.svg", svg, json!({"importer": "plugin.test.svgtoo"})).unwrap();
    assert_eq!(r["format"], "plugin.test.svgtoo");
    // An SVG named as the importer's file is still an SVG.
    assert_eq!(open(&mut s, "d.tsv", svg, json!({})).unwrap()["format"], "svg");
    assert_eq!(fileio::format("svg").map(|f| f.id), Some("svg"));
    assert_eq!(fileio::open_extensions().iter().filter(|e| **e == "svg").count(), 1);
}

/// File › Open lists an importer's extensions only where it would open the file with the importer:
/// not those a built-in format reads, and not those it opens as a plug-in, a shortcut set, a
/// script, presets or a library. An importer with none of its own gets no filter.
#[test]
fn file_open_lists_only_the_extensions_it_opens_with_an_importer() {
    if !in_own_process("plugin_import::file_open_lists_only_the_extensions_it_opens_with_an_importer") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&tpl::importer("test.claimed", r#"["tcl","ase","wasm","kys","jsx","vcstyles","svg"]"#, "{}"), RECT));
    install(&mut s, &tpl::returning(&tpl::importer("test.claimedonly", r#"["ase","gpl"]"#, "{}"), RECT));
    for ext in ["ase", "gpl", "wasm", "kys", "jsx", "vcstyles"] {
        assert!(fileio::opens_as_other(ext), "{ext}");
        assert!(!fileio::open_extensions().contains(&ext), "All readable files: {ext}");
    }
    assert!(!fileio::opens_as_other("tcl") && !fileio::opens_as_other("svg"));
    assert!(fileio::open_extensions().contains(&"tcl"));
    let filters: Vec<_> = fileio::open_filters().collect();
    assert!(filters.contains(&("Test test.claimed", &["tcl"][..])), "{filters:?}");
    let at = |label: &str| filters.iter().position(|f| f.0 == label);
    assert!(at("Targa") < at("Test test.claimed") && at("Test test.claimed") < at("TIFF"), "sorted among the formats: {filters:?}");
    assert!(!filters.iter().any(|(label, _)| *label == "Test test.claimedonly"), "{filters:?}");
    assert!(filters.contains(&("Composite fonts", vectorcraft_engine::cmd::compositefonts::EXTS)), "{filters:?}");
    s.execute("plugin.remove", &json!({"id": "test.claimed"})).unwrap();
    s.execute("plugin.remove", &json!({"id": "test.claimedonly"})).unwrap();
}

/// A text file opens as a document of its text even when an importer lists `.txt`: the importer
/// reads it only when `importer` names it, and File › Open's filter for it leaves `.txt` out.
#[test]
fn text_files_open_as_text_unless_an_importer_is_named() {
    if !in_own_process("plugin_import::text_files_open_as_text_unless_an_importer_is_named") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&tpl::importer("test.textclaim", r#"["txt","tcx"]"#, "{}"), RECT));
    assert_eq!(open(&mut s, "notes.txt", b"words", json!({})).unwrap()["format"], "txt");
    assert_eq!(open(&mut s, "notes.txt", b"words", json!({"importer": "plugin.test.textclaim"})).unwrap()["format"], "plugin.test.textclaim");
    let filters: Vec<_> = fileio::open_filters().collect();
    assert!(filters.contains(&("Test test.textclaim", &["tcx"][..])), "{filters:?}");
    assert_eq!(filters[0].1.iter().filter(|e| **e == "txt").count(), 1, "All readable files lists .txt once");
    assert!(!fileio::open_extensions().contains(&"txt"));
    s.execute("plugin.remove", &json!({"id": "test.textclaim"})).unwrap();
}

/// Several importers list one extension: the one whose id sorts first opens the file, and
/// `importer` picks another (by its format id or its id).
#[test]
fn the_first_importer_by_id_opens_a_shared_extension() {
    if !in_own_process("plugin_import::the_first_importer_by_id_opens_a_shared_extension") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&tpl::importer("test.shared.b", r#"["tsh"]"#, "{}"), LINE));
    install(&mut s, &tpl::returning(&tpl::importer("test.shared.a", r#"["tsh"]"#, "{}"), RECT));
    assert_eq!(open(&mut s, "x.tsh", b"?", json!({})).unwrap()["format"], "plugin.test.shared.a");
    assert_eq!(open(&mut s, "x.tsh", b"?", json!({"importer": "plugin.test.shared.b"})).unwrap()["format"], "plugin.test.shared.b");
    assert_eq!(open(&mut s, "x.tsh", b"?", json!({"importer": "test.shared.b"})).unwrap()["format"], "plugin.test.shared.b");
}

#[test]
fn importer_names_that_do_not_fit_are_errors() {
    if !in_own_process("plugin_import::importer_names_that_do_not_fit_are_errors") {
        return;
    }
    let mut s = Session::new();
    echo(&mut s, "test.names", r#"["tsn"]"#);
    install(&mut s, &tpl::returning(&tpl::manifest("test.names.filter", "filter", "{}"), r#"{"objects":[]}"#));
    install(&mut s, &tpl::returning(&tpl::exporter("test.names.exporter", r#"["tsx"]"#, "{}"), r#"{"dataBase64":""}"#));
    let cases = [
        (json!({"importer": "plugin.test.names"}), "x.png", "opens .tsn files, not `x.png`"),
        (json!({"importer": "plugin.test.names.filter"}), "x.tsn", "is a plug-in of kind `filter`, not an importer"),
        (json!({"importer": "plugin.test.names.exporter"}), "x.tsn", "is a plug-in of kind `exporter`, not an importer"),
        (json!({"importer": "plugin.test.nothere"}), "x.tsn", "test.nothere"),
        (json!({"importer": 3}), "x.tsn", "`importer` must be a plug-in format id"),
    ];
    for (extra, name, why) in cases {
        let e = open(&mut s, name, RECT.as_bytes(), extra.clone()).unwrap_err();
        assert!(matches!(e, EngineError::BadParams { .. }), "{extra}: {e}");
        assert!(e.to_string().contains(why), "{extra}: {e}");
    }
    assert!(s.documents().is_empty());
    // Without an importer, a file nothing reads stays unsupported.
    assert!(open(&mut s, "x.tsunknown", RECT.as_bytes(), json!({})).is_err());
    // An importer is not a filter.
    s.execute("file.new", &json!({})).unwrap();
    let e = s.execute("plugin.run", &json!({"id": "test.names"})).unwrap_err();
    assert!(e.to_string().contains("document.open"), "{e}");
}

/// The importer is given its parameters, checked against its manifest, and `_context` with the
/// file's extension and name.
#[test]
fn the_importer_is_given_its_parameters_and_the_file_s_name() {
    if !in_own_process("plugin_import::the_importer_is_given_its_parameters_and_the_file_s_name") {
        return;
    }
    let mut s = Session::new();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let needles = [r#""mode":"import""#, r#""extension":"tsc""#, r#""name":"Shapes""#, r#""density":10.0"#];
    for (i, needle) in needles.into_iter().enumerate() {
        // RECT when the parameters hold the needle; the file, which isn't JSON, otherwise.
        let wasm = wat::parse_str(tpl::when_given(&tpl::importer("test.params", r#"["tsc"]"#, params), Given::Params, needle, RECT)).unwrap();
        s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": i > 0})).unwrap();
        let r = open(&mut s, "Shapes.tsc", b"not json", json!({"params": {"density": 12}}));
        assert_eq!(r.map(|r| r["format"].clone()).map_err(|e| e.to_string()), Ok(json!("plugin.test.params")), "{needle}");
    }
    let before = s.documents().len();
    let e = open(&mut s, "Shapes.tsc", b"", json!({"params": {"density": "lots"}})).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
    assert_eq!(s.documents().len(), before);
}

#[test]
fn failures_open_nothing() {
    if !in_own_process("plugin_import::failures_open_nothing") {
        return;
    }
    let mut s = Session::new();
    let far = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,0]},{"p":[9000000,0]}]}]}}]}"#;
    let bad_warnings = LINE.replace("]}]}}]}", r#"]}]}}],"warnings":"no"}"#);
    let cases = [
        ("test.fail.declines", r#"{"error":"Not a drawing."}"#, "Not a drawing."),
        ("test.fail.notjson", "not json", "JSON"),
        ("test.fail.empty", r#"{"objects":[]}"#, "the importer returned no objects"),
        ("test.fail.key", r#"{"objects":[],"layers":[]}"#, "an importer returns `objects` and `warnings`, not `layers`"),
        ("test.fail.id", r#"{"objects":[{"id":3}]}"#, "an importer returns new paths without `id`"),
        ("test.fail.far", far, "4000000"),
        ("test.fail.warnings", bad_warnings.as_str(), "`warnings` must be a list of strings"),
    ];
    for (id, output, why) in cases {
        install(&mut s, &tpl::returning(&tpl::importer(id, r#"["tsf"]"#, "{}"), output));
        let e = open(&mut s, "x.tsf", b"?", json!({"importer": format!("plugin.{id}")})).unwrap_err();
        assert!(e.to_string().contains(why), "{id}: {e}");
        assert!(e.to_string().contains("x.tsf"), "{id}: names the file: {e}");
    }
    install(&mut s, &tpl::module(&tpl::importer("test.fail.traps", r#"["tsf"]"#, "{}"), "(unreachable)", "", 1));
    assert!(open(&mut s, "x.tsf", b"?", json!({"importer": "plugin.test.fail.traps"})).is_err());
    assert!(s.documents().is_empty(), "nothing opened");

    // A document that is already open keeps its tab, content and undo and redo steps.
    install(&mut s, &tpl::module(&tpl::importer("test.fail.spins", r#"["tsf"]"#, "{}"), SPINS, "", 1));
    let before = open_edited(&mut s, "test.fail.opens");
    for id in cases.iter().map(|c| c.0).chain(["test.fail.traps"]) {
        assert!(open(&mut s, "x.tsf", b"?", json!({"importer": format!("plugin.{id}")})).is_err(), "{id}");
        assert_eq!(state(&mut s), before, "{id}");
    }
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || open(&mut s, "x.tsf", b"?", json!({"importer": "plugin.test.fail.spins"})));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!(state(&mut s), before, "canceled");
}

/// Cancel stops an importer between two slices of its budget, and nothing opens: here one that
/// never returns, run with a token canceled beforehand.
#[test]
fn a_canceled_open_stops_the_importer() {
    if !in_own_process("plugin_import::a_canceled_open_stops_the_importer") {
        return;
    }
    let mut s = Session::new();
    install(&mut s, &tpl::module(&tpl::importer("test.spins", r#"["tss"]"#, "{}"), SPINS, "", 1));
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || open(&mut s, "x.tss", b"?", json!({})));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert!(s.documents().is_empty());
}

/// An importer that never returns, held to a small import budget, ends at its instruction limit
/// or at its time limit (0 ms, which has passed at the first check between two slices of the
/// budget). The open reports the limit, opens no document, and leaves an open document's content
/// and undo and redo steps as they were.
#[test]
fn an_importer_past_its_budget_opens_nothing() {
    if !in_own_process("plugin_import::an_importer_past_its_budget_opens_nothing") {
        return;
    }
    let cases = [
        ("test.budget.fuel", Limits { export_fuel: 1_000_000, ..Limits::default() }, "instruction budget"),
        ("test.budget.time", Limits { export_fuel: 1_000_000_000, export_wall_time_ms: 0, ..Limits::default() }, "time budget"),
    ];
    for (id, limits, _) in &cases {
        let wasm = wat::parse_str(tpl::module(&tpl::importer(id, r#"["tbg"]"#, "{}"), SPINS, "", 1)).unwrap();
        vectorcraft_plugins::registry::install(Plugin::load(&wasm, limits.clone()).unwrap()).unwrap();
    }
    let mut s = Session::new();
    for (id, _, why) in &cases {
        let e = open(&mut s, "x.tbg", b"?", json!({"importer": format!("plugin.{id}")})).unwrap_err();
        assert!(e.to_string().contains(why) && e.to_string().contains("x.tbg"), "{id}: {e}");
        assert!(s.documents().is_empty(), "{id}");
    }
    let before = open_edited(&mut s, "test.budget.opens");
    for (id, _, why) in &cases {
        let e = open(&mut s, "x.tbg", b"?", json!({"importer": format!("plugin.{id}")})).unwrap_err();
        assert!(e.to_string().contains(why), "{id}: {e}");
        assert_eq!(state(&mut s), before, "{id}");
    }
    for (id, _, _) in &cases {
        vectorcraft_plugins::registry::remove(id);
    }
}

/// A file past the importer's input limit is not read past it, and doesn't open: an open document
/// keeps its content and its undo and redo steps. Given as data, it is refused the same way.
#[test]
fn a_file_past_the_input_limit_is_refused() {
    if !in_own_process("plugin_import::a_file_past_the_input_limit_is_refused") {
        return;
    }
    let dir = tmp_dir("large");
    let mut s = Session::new();
    echo(&mut s, "test.large", r#"["tsb"]"#);
    let path = dir.join("big.tsb");
    let max = vectorcraft_plugins::import::MAX_INPUT_BYTES;
    std::fs::File::create(&path).unwrap().set_len(max as u64 + 1).unwrap();
    let e = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    assert!(e.to_string().contains("big.tsb"), "{e}");
    assert!(s.documents().is_empty());

    let before = open_edited(&mut s, "test.large.opens");
    let e = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    assert_eq!(state(&mut s), before, "by path");
    let e = open(&mut s, "big.tsb", &vec![0; max + 1], json!({})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    assert_eq!(state(&mut s), before, "as data");
    // The size is checked before the text is decoded: this text is not base64 at all.
    let not_base64 = "!".repeat((max + 1) / 3 * 4 + 8);
    for extra in [json!({}), json!({"importer": "plugin.test.large"})] {
        let mut p = json!({"name": "big.tsb", "dataBase64": not_base64});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        let e = s.execute("document.open", &p).unwrap_err();
        assert!(e.to_string().contains("larger than"), "{e}");
        assert_eq!(state(&mut s), before, "before decoding");
    }
    // White space is not part of the file's size.
    let spaced = format!("QUJD{}", " ".repeat(max / 3 * 4 + 8));
    if let Err(e) = s.execute("document.open", &json!({"name": "small.tsb", "dataBase64": spaced})) {
        assert!(!e.to_string().contains("larger than"), "{e}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The manifest of an importer `id` reading files of extension `ext` in parts.
fn in_parts(id: &str, ext: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"importer","api":10,"extensions":["{ext}"],"readsParts":true}}"#)
}

/// A file at `path` holding `head`, then zeros up to `at`, where [`RECT`] is.
fn sparse(path: &std::path::Path, head: &[u8], at: u64) {
    use std::io::{Seek as _, SeekFrom, Write as _};
    let mut file = std::fs::File::create(path).unwrap();
    file.write_all(head).unwrap();
    file.seek(SeekFrom::Start(at)).unwrap();
    file.write_all(RECT.as_bytes()).unwrap();
}

/// A file that changes after the importer's last read opens nothing, though every read succeeded.
#[test]
fn a_change_after_the_last_import_read_prevents_opening() {
    if !in_own_process("plugin_import::a_change_after_the_last_import_read_prevents_opening") {
        return;
    }
    use std::io::Write as _;
    use std::rc::Rc;
    use vectorcraft_doc::cancel::{CancelToken, ProgressSink, scope};
    use vectorcraft_doc::source::{HEAD, READ_STEP, SourceError};

    let mut s = Session::new();
    let dir = tmp_dir("parts-changed");
    let path = dir.join("drawing.vcpartchange");
    let len = 1 << 20;
    let mut bytes = vec![b' '; HEAD + len + 1];
    bytes[HEAD..HEAD + RECT.len()].copy_from_slice(RECT.as_bytes());
    std::fs::write(&path, &bytes).unwrap();
    install(&mut s, &tpl::returning_part(&in_parts("test.parts.changed", "vcpartchange"), "", HEAD as u64, len));
    let changed = path.clone();
    let sink: ProgressSink = Rc::new(move |done, total, what| {
        // The prefix is too short to report progress. The importer reads one range,
        // and its report comes after that range has been read.
        if what == READ_STEP && done < total {
            std::fs::OpenOptions::new().append(true).open(&changed).unwrap().write_all(b"x").unwrap();
        }
    });
    let e = scope(&CancelToken::new(), Some(sink), || {
        s.execute("document.open", &json!({"path": path_of(&path), "importer": "plugin.test.parts.changed"}))
    })
    .unwrap_err();
    assert_eq!(e.to_string(), SourceError::Changed.to_string());
    assert!(s.documents().is_empty());
    assert_eq!(std::fs::metadata(&path).unwrap().len(), bytes.len() as u64 + 1);
    let _ = std::fs::remove_dir_all(dir);
}

/// A script reads no file past the input limit, also with an importer that reads it in parts, named or
/// chosen by the extension.
#[test]
fn scripted_open_refuses_a_large_file_even_when_the_importer_reads_in_parts() {
    if !in_own_process("plugin_import::scripted_open_refuses_a_large_file_even_when_the_importer_reads_in_parts") {
        return;
    }
    let mut s = Session::new();
    let dir = tmp_dir("parts-script");
    s.attach_script_data(dir.join("settings/Script Data"));
    let at = vectorcraft_plugins::import::MAX_INPUT_BYTES as u64 + 7;
    let path = dir.join("big.vcpartscript");
    // No built-in format has this start or extension, so app.open chooses the importer.
    sparse(&path, b"TSS", at);
    install(&mut s, &tpl::returning_part(&in_parts("test.parts.script", "vcpartscript"), "", at, RECT.len()));
    let script = dir.join("main.jsx");
    let quoted = serde_json::to_string(&path_of(&path)).unwrap();
    let params = json!({"path": path_of(&script)});
    std::fs::write(&script, format!("Folder.userData; vc.run('document.open', {{path: {quoted}, importer: 'plugin.test.parts.script'}});")).unwrap();
    let e = s.execute("script.run", &params).unwrap_err().to_string();
    assert!(e.contains(&vectorcraft_plugins::import::too_large().to_string()), "{e}");
    assert!(s.documents().is_empty());

    std::fs::write(&script, format!("Folder.userData; app.open(new File({quoted}));")).unwrap();
    let e = s.execute("script.run", &params).unwrap_err().to_string();
    assert!(e.contains(&vectorcraft_plugins::import::too_large().to_string()), "{e}");
    assert!(s.documents().is_empty());

    let opened = s.execute("document.open", &json!({"path": path_of(&path), "importer": "plugin.test.parts.script"})).unwrap();
    assert_eq!(opened["format"], "plugin.test.parts.script");
    let _ = std::fs::remove_dir_all(dir);
}

/// An importer that reads its file in parts opens a file at a path past the input limit, by its
/// extension or named. The limit applies to the same file given as data.
#[test]
fn a_file_read_in_parts_may_be_past_the_input_limit() {
    if !in_own_process("plugin_import::a_file_read_in_parts_may_be_past_the_input_limit") {
        return;
    }
    let dir = tmp_dir("parts");
    let mut s = Session::new();
    let max = vectorcraft_plugins::import::MAX_INPUT_BYTES;
    let at = max as u64 + 7;
    let entry = install(&mut s, &tpl::returning_part(&in_parts("test.parts", "trp"), "", at, RECT.len()));
    assert_eq!((&entry["readsParts"], &entry["api"], &entry["permissions"]), (&json!(true), &json!(10), &json!(["import.read"])));
    let listed = s.execute("plugin.info", &json!({"id": "test.parts"})).unwrap();
    assert_eq!(listed["readsParts"], json!(true));
    let path = dir.join("big.trp");
    sparse(&path, b"TRP", at);
    for (count, extra) in [(1, json!({})), (2, json!({"importer": "plugin.test.parts"}))] {
        let mut p = json!({"path": path_of(&path)});
        p.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
        assert_eq!(s.execute("document.open", &p).unwrap()["format"], "plugin.test.parts");
        assert_eq!((s.documents().len(), objects(&s), artboard(&s)), (count, 1, (10.0, 20.0, 110.0, 70.0)));
    }
    let e = open(&mut s, "big.trp", &vec![0; max + 1], json!({})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    assert_eq!(s.documents().len(), 2);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file whose built-in format shows only past its first bytes opens as that format though an importer
/// that reads in parts lists its extension. A template is never handed to such an importer.
#[test]
fn an_importer_that_reads_in_parts_leaves_built_in_files_alone() {
    if !in_own_process("plugin_import::an_importer_that_reads_in_parts_leaves_built_in_files_alone") {
        return;
    }
    let dir = tmp_dir("partsbuiltin");
    let mut s = Session::new();
    install(&mut s, &tpl::returning_part(&in_parts("test.partsbuiltin", "tsq"), "", 0, RECT.len()));
    let line = b"@PJL COMMENT a job line of some length\r\n";
    let lines = vectorcraft_doc::source::HEAD / line.len() + 1;
    let plot = [&b"\x1b%-12345X"[..], &line.repeat(lines), b"\x1bE\x1b%0BIN;SP1;PD100,0;"].concat();
    let path = dir.join("plot.tsq");
    std::fs::write(&path, &plot).unwrap();
    let r = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap();
    assert_eq!(r["format"], "hpgl");

    let path = dir.join("art.tsq");
    std::fs::write(&path, RECT).unwrap();
    s.execute("file.newFromTemplate", &json!({"path": path_of(&path)})).unwrap_err();
    assert_eq!(s.documents().len(), 1);
    let r = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap();
    assert_eq!(r["format"], "plugin.test.partsbuiltin");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file that starts as a ZIP archive goes to such an importer from disk only when it is named: what
/// an archive holds is known at its end. A short file, and one given as data, open either way.
#[test]
fn an_archive_is_read_in_parts_by_a_named_importer() {
    if !in_own_process("plugin_import::an_archive_is_read_in_parts_by_a_named_importer") {
        return;
    }
    let dir = tmp_dir("partszip");
    let mut s = Session::new();
    let max = vectorcraft_plugins::import::MAX_INPUT_BYTES as u64;
    install(&mut s, &tpl::returning_part(&in_parts("test.partszip", "tsz"), "", max + 7, RECT.len()));
    let path = dir.join("big.tsz");
    sparse(&path, b"PK\x03\x04", max + 7);
    let e = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    s.execute("document.open", &json!({"path": path_of(&path), "importer": "plugin.test.partszip"})).unwrap();
    assert_eq!(artboard(&s), (10.0, 20.0, 110.0, 70.0));

    install(&mut s, &tpl::returning_part(&in_parts("test.partsshort", "tsy"), "", 4, RECT.len()));
    let path = dir.join("small.tsy");
    let bytes = [b"PK\x03\x04", RECT.as_bytes()].concat();
    std::fs::write(&path, &bytes).unwrap();
    s.execute("document.open", &json!({"path": path_of(&path)})).unwrap();
    open(&mut s, "small.tsy", &bytes, json!({})).unwrap();
    assert_eq!(s.documents().len(), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Without a named importer, the start of a file may leave its format uncertain. ZIP archives,
/// possible FreeHand drawings, and files starting with `WL` can need more data. Templates open
/// without importers.
#[test]
fn a_file_that_may_be_built_in_is_read_in_parts_by_a_named_importer() {
    if !in_own_process("plugin_import::a_file_that_may_be_built_in_is_read_in_parts_by_a_named_importer") {
        return;
    }
    let mut s = Session::new();
    let manifest = in_parts("test.partsmaybe", "ft11").replace(r#"["ft11"]"#, r#"["ft11","tsm"]"#);
    install(&mut s, &tpl::returning_part(&manifest, "", 0, RECT.len()));
    let (unnamed, named) = (json!({}), json!({"importer": "plugin.test.partsmaybe"}));
    let max = vectorcraft_plugins::import::MAX_INPUT_BYTES as u64;
    for (name, head, len, left) in [
        ("art.tsm", b"head", 4, true),
        ("art.tsm", b"head", 5, false),
        ("art.tsm", b"head", max, false),
        ("art.tsm", b"head", max + 1, true),
        ("art.tsm", b"PK\x03\x04", max + 1, false),
        ("art.tsm", b"\x1C\0\0\0", max + 1, false),
        ("art.tsm", b"WL\0\0", max + 1, false),
        ("art.ft11", b"head", 4, true),
        ("art.ft11", b"head", max + 1, false),
    ] {
        assert_eq!(fileio::imports_in_parts(name, head, len, &unnamed), left, "{name}, {head:?}, {len}");
        assert!(fileio::imports_in_parts(name, head, len, &named), "{name}, {head:?}, {len}, named");
        assert!(!fileio::opens_in_parts(name, head, &unnamed), "a template: {name}, {head:?}");
    }
    // The printer job lines before a plot take up the first bytes.
    let prolog = [&b"\x1b%-12345X"[..], &b"@PJL COMMENT a job line\r\n".repeat(3000)].concat();
    let head = &prolog[..vectorcraft_doc::source::HEAD];
    assert!(!fileio::imports_in_parts("art.tsm", head, max + 1, &unnamed));
    assert!(fileio::imports_in_parts("art.tsm", head, max + 1, &named));
    assert!(!fileio::imports_in_parts("art.ft11", b"AGD6 and more", 13, &unnamed), "a built-in reader takes it");
    assert!(!fileio::imports_in_parts("art.tsm", b"head", 4, &json!({"linkPages": true})));
    assert!(!fileio::imports_in_parts("art.other", b"head", 4, &named), "an extension it doesn't list");
}

/// A file that may be a plot by the bytes after its first ones isn't read further when an importer lists its
/// extension: a canceled read isn't noticed.
#[test]
fn a_file_with_an_importer_s_extension_is_not_searched_for_a_plot() {
    if !in_own_process("plugin_import::a_file_with_an_importer_s_extension_is_not_searched_for_a_plot") {
        return;
    }
    use vectorcraft_doc::cancel::{CancelToken, scope};
    let dir = tmp_dir("plotprolog");
    let mut s = Session::new();
    let prolog = "\x1b%-12345X@PJL COMMENT ".to_owned() + &"x".repeat(1 << 17);
    let checked = |name: &str| {
        let path = dir.join(name);
        std::fs::write(&path, &prolog).unwrap();
        let file = fileio::OpenFile::open(&path).unwrap();
        let token = CancelToken::new();
        token.cancel();
        scope(&token, None, || fileio::file_opens_in_parts(&path_of(&path), &file, &json!({})))
    };
    echo(&mut s, "test.plotprolog", r#"["tpp"]"#);
    assert!(matches!(checked("art.tpp"), Ok(false)));
    assert!(matches!(checked("art.tpq"), Err(EngineError::Cancelled)));
}

/// A file past the importer's input limit whose start shows a built-in format opens as that format,
/// whatever its extension; named, the importer's limit applies to it.
#[test]
fn a_built_in_file_past_the_input_limit_still_opens() {
    if !in_own_process("plugin_import::a_built_in_file_past_the_input_limit_still_opens") {
        return;
    }
    let dir = tmp_dir("largebuiltin");
    let mut s = Session::new();
    echo(&mut s, "test.largepng", r#"["tsp"]"#);
    let path = dir.join("big.tsp");
    let mut png = std::io::Cursor::new(vec![]);
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::new(2, 2)).into();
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
            .map(|__b| png.get_mut().extend_from_slice(&__b))
    }
    .unwrap();
    std::fs::write(&path, png.get_ref()).unwrap();
    std::fs::OpenOptions::new().write(true).open(&path).unwrap().set_len(vectorcraft_plugins::import::MAX_INPUT_BYTES as u64 + 1).unwrap();
    let e = s.execute("document.open", &json!({"path": path_of(&path), "importer": "plugin.test.largepng"})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    assert!(s.documents().is_empty());
    let r = s.execute("document.open", &json!({"path": path_of(&path)})).unwrap();
    assert_eq!(r["format"], "png");
    let mut data = png.into_inner();
    data.resize((vectorcraft_plugins::import::MAX_INPUT_BYTES + 3) / 3 * 3, 0);
    let encoded = json!({"name": "big.tsp", "dataBase64": vectorcraft_format::base64_encode(&data)});
    assert_eq!(s.execute("document.open", &encoded).unwrap()["format"], "png");
    let _ = std::fs::remove_dir_all(&dir);
}

/// An importer at plug-in API level 4 `id` reading `.trc` files, listing `kinds` (a JSON list) in
/// `outputKinds`, whose output is the file it is given.
fn rich_echo(s: &mut Session, id: &str, kinds: &str) -> Value {
    let manifest =
        format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"importer","api":4,"extensions":["trc"],"outputKinds":{kinds}}}"#);
    install(s, &tpl::module(&manifest, tpl::ECHO, "", 1))
}

/// The pixels of a 2 × 1 image: opaque red, then half-transparent blue.
const PIXELS: [u8; 8] = [255, 0, 0, 255, 0, 0, 255, 128];

/// Rich importer output: type, the image of [`PIXELS`] and the rectangle of [`RECT`], with two
/// layers (the image and the rectangle in "Art", the type in the hidden, locked "Words") and two
/// artboards.
fn rich_output() -> Value {
    let rect: Value = serde_json::from_str(RECT).unwrap();
    json!({
        "objects": [
            {"type": "type", "text": "Hello\nWorld", "fontFamily": "No Such Family Q9617", "fontSize": 24,
             "fill": {"type": "solid", "color": {"model": "rgb", "r": 0, "g": 0, "b": 1}}, "transform": [1, 0, 0, 1, 10, 40], "name": "Title"},
            {"type": "image", "pixelSize": [2, 1], "pixelsBase64": vectorcraft_format::base64_encode(&PIXELS), "transform": [10, 0, 0, 10, 0, 100]},
            rect["objects"][0],
        ],
        "layers": [{"name": "Art", "objects": [1, 2]}, {"name": "Words", "visible": false, "locked": true, "objects": [0]}],
        "artboards": [{"name": "Front", "rect": [0, 0, 200, 100]}, {"name": "Back", "rect": [220, 0, 200, 100]}],
        "warnings": ["from the importer"],
    })
}

/// The active document's layers (name, shown, locked, kinds of its objects), its artboards (name
/// and rectangle), its type (text, family, size, fill), the RGBA of its first image, and the transforms
/// of its text and images.
#[allow(clippy::type_complexity)]
fn structure(
    s: &Session,
) -> (Vec<(String, bool, bool, Vec<&'static str>)>, Vec<(String, [f64; 4])>, Vec<(String, String, f64, String)>, Vec<u8>, Vec<(&'static str, [f64; 6])>)
{
    let d = &s.doc().unwrap().doc;
    let kind = |n: &vectorcraft_doc::Node| match &n.kind {
        vectorcraft_doc::NodeKind::Text(_) => "type",
        vectorcraft_doc::NodeKind::Image(_) => "image",
        vectorcraft_doc::NodeKind::Path { .. } => "path",
        _ => "other",
    };
    let layers = d
        .layers
        .iter()
        .map(|l| (l.name.clone().unwrap_or_default(), l.visible, l.locked, l.children().unwrap().iter().map(|c| kind(c)).collect()))
        .collect();
    let boards = d.artboards.iter().map(|a| (a.name.clone(), [a.rect.x0, a.rect.y0, a.rect.x1, a.rect.y1])).collect();
    let (mut types, mut pixels, mut transforms) = (Vec::new(), Vec::new(), Vec::new());
    d.walk(|n| match &n.kind {
        vectorcraft_doc::NodeKind::Text(t) => {
            transforms.push(("type", t.xf.as_coeffs()));
            let st = &t.runs[0].style;
            let text: String = t.runs.iter().map(|r| r.text.as_str()).collect();
            types.push((text, st.font_family.clone(), st.size, serde_json::to_string(&st.fill).unwrap()));
        }
        vectorcraft_doc::NodeKind::Image(im) => {
            transforms.push(("image", im.xf.as_coeffs()));
            // Read back through the filter input's own decoder, not the importer's.
            if pixels.is_empty() {
                let o = vectorcraft_plugins::objects::encode_read_only(d, n).unwrap();
                pixels = vectorcraft_format::base64_decode(o["pixelsBase64"].as_str().unwrap()).unwrap();
            }
        }
        _ => {}
    });
    (layers, boards, types, pixels, transforms)
}

/// An importer at API level 4 that lists every output kind opens editable type, an embedded image,
/// paths, layers and artboards as it returned them; the artboards replace the one around the art,
/// a missing font is reported with the importer's warnings, and the document saves and opens again
/// in the native format with all of it.
#[test]
fn an_api_4_importer_opens_type_images_layers_and_artboards() {
    if !in_own_process("plugin_import::an_api_4_importer_opens_type_images_layers_and_artboards") {
        return;
    }
    let mut s = Session::new();
    let entry = rich_echo(&mut s, "test.rich", r#"["type","image","layer","artboard"]"#);
    assert_eq!((&entry["api"], &entry["outputKinds"]), (&json!(4), &json!(["type", "image", "layer", "artboard"])));
    assert_eq!(entry["permissions"], json!(["import.read"]));
    let r = open(&mut s, "Rich.trc", rich_output().to_string().as_bytes(), json!({})).unwrap();
    let warnings = r["warnings"].as_array().unwrap();
    assert_eq!(warnings.first(), Some(&json!("from the importer")));
    assert!(warnings.iter().any(|w| w.as_str().unwrap().contains("No Such Family Q9617")), "{warnings:?}");
    let opened = structure(&s);
    let blue = serde_json::to_string(&vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0))).unwrap();
    assert_eq!(opened.0, [("Art".to_string(), true, false, vec!["image", "path"]), ("Words".to_string(), false, true, vec!["type"])]);
    assert_eq!(opened.1, [("Front".to_string(), [0.0, 0.0, 200.0, 100.0]), ("Back".to_string(), [220.0, 0.0, 420.0, 100.0])]);
    assert_eq!(opened.2, [("Hello\nWorld".to_string(), "No Such Family Q9617".to_string(), 24.0, blue)]);
    assert_eq!(opened.3, PIXELS);
    assert_eq!(opened.4, [("image", [10.0, 0.0, 0.0, 10.0, 0.0, 100.0]), ("type", [1.0, 0.0, 0.0, 1.0, 10.0, 40.0])]);
    // The type is laid out at the place the transform gives: its first baseline starts at (10, 40).
    let d = &s.doc().unwrap().doc;
    let words = d.layers[1].children().unwrap()[0].clone();
    let b = d.bounds_of(&[words.id], false).unwrap();
    assert!(b.x0 >= 9.0 && b.x0 < 12.0 && b.y0 < 40.0 && b.y1 > 40.0, "{b:?}");

    let native = fileio::encode(&s.doc().unwrap().doc, "vectorcraft", &json!({})).unwrap();
    open(&mut s, "Again.vectorcraft", &native, json!({})).unwrap();
    assert_eq!(structure(&s), opened, "saved and opened again");
}

#[test]
fn an_importer_area_type_frame_stays_editable_after_save_and_open() {
    if !in_own_process("plugin_import::an_importer_area_type_frame_stays_editable_after_save_and_open") {
        return;
    }
    use craft_geom::Rect;
    use vectorcraft_doc::{NodeKind, TextKind};

    let mut s = Session::new();
    rich_echo(&mut s, "test.area-type", r#"["type"]"#);
    let output = json!({"objects": [{
        "type": "type", "text": "Editable text", "fontFamily": "No Such Family Q9617", "fontSize": 12,
        "frame": [15, 20, 80, 40], "transform": [2, 0, 0, 1, 10, 40]
    }]});
    open(&mut s, "Area.trc", output.to_string().as_bytes(), json!({})).unwrap();
    let check_frame = |s: &Session| {
        let doc = &s.doc().unwrap().doc;
        let node = &doc.layers[0].children().unwrap()[0];
        let NodeKind::Text(text) = &node.kind else { panic!("expected editable text") };
        let TextKind::Area { frame } = &text.kind else { panic!("expected area type") };
        assert_eq!(text.plain_text(), "Editable text");
        assert_eq!(frame.bounds(), Some(Rect::new(15.0, 20.0, 95.0, 60.0)));
        assert_eq!(node.geometric_bounds(), Some(Rect::new(40.0, 60.0, 200.0, 100.0)));
    };
    check_frame(&s);

    let native = fileio::encode(&s.doc().unwrap().doc, "vectorcraft", &json!({})).unwrap();
    open(&mut s, "Area.vectorcraft", &native, json!({})).unwrap();
    check_frame(&s);
}

#[test]
fn an_importer_opens_editable_type_on_a_path() {
    if !in_own_process("plugin_import::an_importer_opens_editable_type_on_a_path") {
        return;
    }
    use craft_geom::Rect;
    use vectorcraft_doc::{NodeKind, TextKind};

    let mut s = Session::new();
    rich_echo(&mut s, "test.path-type", r#"["type"]"#);
    let output = json!({"objects": [{
        "type": "type", "text": "Editable path text", "fontFamily": "No Such Family Q9617", "fontSize": 12,
        "onPath": {"path": {"subpaths": [{"closed": false, "anchors": [{"p": [0, 0]}, {"p": [200, 0]}]}]},
                   "start": -0.25, "end": 0.75},
        "transform": [1, 0, 0, 1, 5, 10]
    }]});
    open(&mut s, "Path.trc", output.to_string().as_bytes(), json!({})).unwrap();
    let doc = &s.doc().unwrap().doc;
    let node = &doc.layers[0].children().unwrap()[0];
    let NodeKind::Text(text) = &node.kind else { panic!("expected editable text") };
    assert!(matches!(&text.kind, TextKind::OnPath { start, end, .. } if (*start, *end) == (-0.25, Some(0.75))));
    assert_eq!(text.plain_text(), "Editable path text");
    assert_eq!(node.geometric_bounds(), Some(Rect::new(5.0, 10.0, 205.0, 10.0)));
}

/// An importer at API level 4 that lists only some kinds: output with another kind, a malformed
/// image, a bad layer, or an image or type that reaches past the canvas opens nothing and leaves the open document as it was; a blank document of
/// artboards alone opens.
#[test]
fn rich_output_that_fails_its_checks_changes_nothing() {
    if !in_own_process("plugin_import::rich_output_that_fails_its_checks_changes_nothing") {
        return;
    }
    let mut s = Session::new();
    rich_echo(&mut s, "test.richsome", r#"["type","image","layer"]"#);
    let before = open_edited(&mut s, "test.richsome.edited");
    let mut short = rich_output();
    short["objects"][1]["pixelsBase64"] = json!(vectorcraft_format::base64_encode(&PIXELS[..4]));
    let mut twice = rich_output();
    twice["layers"][1]["objects"] = json!([0, 2]);
    let mut wide = rich_output();
    wide["objects"][1]["transform"] = json!([4000000, 0, 0, 1, 0, 0]);
    let mut far = rich_output();
    far["objects"][0]["transform"] = json!([1, 0, 0, 1, 4000000, 40]);
    let mut far_frame = rich_output();
    far_frame["objects"][0]["frame"] = json!([3999900, 0, 100, 40]);
    far_frame["objects"][0]["transform"] = json!([1, 0, 0, 1, 10, 40]);
    let cases = [
        (rich_output(), "`artboard`"),
        (short, "= 8 bytes"),
        (twice, "exactly one layer"),
        (wide, "objects[1]: it reaches more than 4000000 pt"),
        (far, "objects[0]: it reaches more than 4000000 pt"),
        (far_frame, "objects[0]: it reaches more than 4000000 pt"),
        (json!({"objects": [], "layers": [{"name": "A\u{202E}B"}]}), "text direction"),
    ];
    for (mut output, says) in cases {
        if says != "`artboard`" {
            output.as_object_mut().unwrap().remove("artboards");
        }
        let e = open(&mut s, "x.trc", output.to_string().as_bytes(), json!({"importer": "plugin.test.richsome"})).unwrap_err();
        assert!(e.to_string().contains(says) && e.to_string().contains("x.trc"), "{says}: {e}");
        assert_eq!(state(&mut s), before, "{says}");
    }
    rich_echo(&mut s, "test.richboards", r#"["artboard"]"#);
    let blank = json!({"objects": [], "artboards": [{"name": "Only", "rect": [0, 0, 50, 60]}]});
    open(&mut s, "Blank.trc", blank.to_string().as_bytes(), json!({"importer": "plugin.test.richboards"})).unwrap();
    let (layers, boards, types, _, _) = structure(&s);
    assert_eq!((layers.len(), layers[0].3.len(), boards, types.len()), (1, 0, vec![("Only".to_string(), [0.0, 0.0, 50.0, 60.0])], 0));
}

/// An importer below API level 4 reads paths alone, as it always has: type is not a path, and it
/// can't return layers.
#[test]
fn an_older_importer_reads_paths_alone() {
    if !in_own_process("plugin_import::an_older_importer_reads_paths_alone") {
        return;
    }
    let mut s = Session::new();
    echo(&mut s, "test.older", r#"["tol"]"#);
    let e = open(&mut s, "x.tol", rich_output().to_string().as_bytes(), json!({})).unwrap_err();
    assert!(e.to_string().contains("an importer returns `objects` and `warnings`, not `"), "{e}");
    let typed = json!({"objects": [rich_output()["objects"][0]]});
    let e = open(&mut s, "x.tol", typed.to_string().as_bytes(), json!({})).unwrap_err();
    assert!(e.to_string().contains("`type` must be \"path\" or \"compound\""), "{e}");
    assert!(s.documents().is_empty());
    open(&mut s, "Shapes.tol", RECT.as_bytes(), json!({})).unwrap();
    assert_eq!((objects(&s), artboard(&s), s.doc().unwrap().doc.layers.len()), (1, (10.0, 20.0, 110.0, 70.0), 1));
}

/// Native layer structure, including the identities of every retained node.
fn nested_structure(n: &vectorcraft_doc::Node) -> Value {
    json!({
        "id": n.id.0, "name": n.name, "visible": n.visible, "locked": n.locked,
        "layer": matches!(n.kind, vectorcraft_doc::NodeKind::Layer { .. }),
        "children": n.children().map(|kids| kids.iter().map(|c| nested_structure(c)).collect::<Vec<_>>()),
    })
}

#[test]
fn nested_import_keeps_native_layers_and_mixed_paint_order() {
    if !in_own_process("plugin_import::nested_import_keeps_native_layers_and_mixed_paint_order") {
        return;
    }
    use vectorcraft_doc::NodeKind;

    let mut s = Session::new();
    let entry = rich_echo(&mut s, "test.nested", r#"["layer"]"#);
    assert_eq!(entry["permissions"], json!(["import.read"]));
    let rect: Value = serde_json::from_str(RECT).unwrap();
    let mut art = vec![rect["objects"][0].clone(); 4];
    for (i, object) in art.iter_mut().enumerate() {
        object["name"] = json!(format!("Art {i}"));
    }
    // The hidden nested path extends beyond all the visible paths.
    art[2]["path"]["subpaths"][0]["anchors"][1]["p"] = json!([210, 20]);
    let output = json!({"objects": art, "layers": [
        {"name": "Outer", "children": [1, {"name": "Inside", "visible": false, "locked": true,
            "children": [2, {"name": "Empty", "objects": []}]}, 0]},
        {"name": "Top", "objects": [3]}
    ]});
    open(&mut s, "Nested.trc", output.to_string().as_bytes(), json!({"importer": "plugin.test.nested"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let [outer, top] = d.layers.as_slice() else { panic!("wrong top-level layers") };
    assert!(matches!(outer.kind, NodeKind::Layer { .. }) && matches!(top.kind, NodeKind::Layer { .. }));
    assert_eq!(outer.name.as_deref(), Some("Outer"));
    assert_eq!(top.name.as_deref(), Some("Top"));
    let [first, inside, last] = outer.children().unwrap().as_slice() else { panic!("wrong outer members") };
    assert_eq!((first.name.as_deref(), last.name.as_deref()), (Some("Art 1"), Some("Art 0")));
    assert!(matches!(first.kind, NodeKind::Path { .. }) && matches!(last.kind, NodeKind::Path { .. }));
    assert!(matches!(inside.kind, NodeKind::Layer { .. }));
    assert_eq!((inside.name.as_deref(), inside.visible, inside.locked), (Some("Inside"), false, true));
    let [middle, empty] = inside.children().unwrap().as_slice() else { panic!("wrong inner members") };
    assert_eq!(middle.name.as_deref(), Some("Art 2"));
    assert!(matches!(middle.kind, NodeKind::Path { .. }));
    assert!(matches!(empty.kind, NodeKind::Layer { .. }) && empty.children().unwrap().is_empty());
    assert_eq!(empty.name.as_deref(), Some("Empty"));
    assert!(outer.visible && !outer.locked && empty.visible && !empty.locked);
    let [top_art] = top.children().unwrap().as_slice() else { panic!("wrong legacy layer members") };
    assert_eq!(top_art.name.as_deref(), Some("Art 3"));
    assert!(matches!(top_art.kind, NodeKind::Path { .. }));
    let hidden_bounds = middle.geometric_bounds().unwrap();
    assert!(hidden_bounds.x1 > first.geometric_bounds().unwrap().x1);
    assert!(d.artboards[0].rect.x1 >= hidden_bounds.x1);
    let mut ids = std::collections::BTreeSet::new();
    d.walk(|n| assert!(ids.insert(n.id), "duplicate id"));
    let before: Vec<_> = d.layers.iter().map(|l| nested_structure(l)).collect();
    let native = fileio::encode(d, "vectorcraft", &json!({})).unwrap();
    open(&mut s, "Nested.vectorcraft", &native, json!({})).unwrap();
    let after: Vec<_> = s.doc().unwrap().doc.layers.iter().map(|l| nested_structure(l)).collect();
    assert_eq!(after, before);
}

#[test]
fn nested_import_rejects_invalid_partition_and_actual_tree_depth_atomically() {
    if !in_own_process("plugin_import::nested_import_rejects_invalid_partition_and_actual_tree_depth_atomically") {
        return;
    }
    let mut s = Session::new();
    rich_echo(&mut s, "test.nested.depth", r#"["layer"]"#);
    let before = open_edited(&mut s, "test.nested.edited");
    let rect: Value = serde_json::from_str(RECT).unwrap();
    let mut compound = rect["objects"][0].clone();
    compound["type"] = json!("compound");
    compound["path"]["subpaths"].as_array_mut().unwrap().push(json!({
        "closed": true, "anchors": [{"p": [20, 30]}, {"p": [30, 30]}, {"p": [30, 40]}]
    }));
    let chain = |depth| {
        let mut layer = json!({"name": "Leaf", "objects": [0]});
        for _ in 1..depth {
            layer = json!({"name": "Parent", "children": [layer]});
        }
        json!([layer])
    };
    let cap = vectorcraft_doc::MAX_DEPTH;
    let cases = [
        (json!([{"name": "A", "children": [0, {"name":"B", "objects":[0]}]}]), "exactly one layer"),
        (json!([{"name": "A", "children": [{"name":"B", "objects":[]}]}]), "exactly one layer"),
        (chain(cap + 1), "nested at most"),
        (chain(cap - 1), "objects nested more than"),
    ];
    let params = json!({"importer": "plugin.test.nested.depth"});
    for (layers, says) in cases {
        let output = json!({"objects": [compound], "layers": layers});
        let e = open(&mut s, "Depth.trc", output.to_string().as_bytes(), params.clone()).unwrap_err();
        assert!(e.to_string().contains(says), "{says}: {e}");
        assert_eq!(state(&mut s), before);
    }
    let output = json!({"objects": [compound], "layers": chain(cap - 2)});
    open(&mut s, "Depth.trc", output.to_string().as_bytes(), params).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(!d.too_deep(None));
    let mut leaf = d.layers[0].as_ref();
    for _ in 0..cap - 2 {
        assert!(matches!(leaf.kind, vectorcraft_doc::NodeKind::Layer { .. }));
        let [child] = leaf.children().unwrap().as_slice() else { panic!("wrong depth chain") };
        leaf = child;
    }
    assert!(matches!(leaf.kind, vectorcraft_doc::NodeKind::Compound { .. }));
    assert!(!leaf.children().unwrap().is_empty());
    let native = fileio::encode(d, "vectorcraft", &json!({})).unwrap();
    let before = nested_structure(&d.layers[0]);
    open(&mut s, "Depth.vectorcraft", &native, json!({})).unwrap();
    assert_eq!(nested_structure(&s.doc().unwrap().doc.layers[0]), before);
}
