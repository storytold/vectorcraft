//! Importer plug-ins whose manifests set `place` (docs/plugins.md › Importers) through `file.place`:
//! which files they are given, the group their objects become in the open document, and what happens
//! when they fail, decline or are canceled.
//!
//! A test binary of its own: installed plug-ins are process-wide, and the unit tests that check the
//! exact list of formats would see these ones.
// Integration tests: unwrapping and panicking on failure is fine here, unlike in shipped code (AGENTS.md › Robustness).
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::cmd::fileio;
use vectorcraft_engine::{EngineError, Session, ViewInfo};
use vectorcraft_plugins::wat::{self as tpl, Given};
use vectorcraft_tools::{PointerEvent, PointerKind};

/// An importer's output: a red rectangle "A" from (10, 20) to (110, 70) under a line "B" from
/// (10, 20) to (60, 20), and a warning.
const ART: &str = r#"{"objects":[{"type":"path","name":"A","path":{"subpaths":[{"closed":true,"anchors":[{"p":[10,20]},{"p":[110,20]},{"p":[110,70]},{"p":[10,70]}]}]},"fills":[{"type":"solid","color":{"model":"rgb","r":1,"g":0,"b":0}}]},{"type":"path","name":"B","path":{"subpaths":[{"closed":false,"anchors":[{"p":[10,20]},{"p":[60,20]}]}]}}],"warnings":["1 layer merged"]}"#;

/// An importer's output: the rectangle "A" of [`ART`] and a guide "G" from (500, 500) to (900, 500).
const GUIDED: &str = r#"{"objects":[{"type":"path","name":"A","path":{"subpaths":[{"closed":true,"anchors":[{"p":[10,20]},{"p":[110,20]},{"p":[110,70]},{"p":[10,70]}]}]},"fills":[{"type":"solid","color":{"model":"rgb","r":1,"g":0,"b":0}}]},{"type":"path","name":"G","guide":true,"path":{"subpaths":[{"closed":false,"anchors":[{"p":[500,500]},{"p":[900,500]}]}]}}]}"#;

/// The `vc_run` body of an importer that never returns.
const SPINS: &str = "(loop $l (br $l)) (i64.const 0)";

/// The manifest of an importer `id` reading `extensions` (a JSON list) that places its files.
fn placing(id: &str, extensions: &str) -> String {
    format!(r#"{{"id":"{id}","name":"Test {id}","version":"1","kind":"importer","extensions":{extensions},"place":true}}"#)
}

/// Installs the plug-in written in WAT `src` → its `plugin.list` entry.
fn install(s: &mut Session, src: &str) -> Value {
    let wasm = wat::parse_str(src).unwrap_or_else(|e| panic!("bad test WAT: {e}"));
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm)})).unwrap()
}

/// `file.place` of a file `name` holding `bytes`, with more params `extra`.
fn place(s: &mut Session, name: &str, bytes: &[u8], extra: Value) -> Result<Value, EngineError> {
    s.execute("file.place", &place_params(name, bytes, &extra))
}

/// [`place`] as a saved step, which also places art off the drawing area.
fn place_saved(s: &mut Session, name: &str, bytes: &[u8], extra: &Value) -> Result<Value, EngineError> {
    s.replay("file.place", &place_params(name, bytes, extra))
}

/// The params of [`place`].
fn place_params(name: &str, bytes: &[u8], extra: &Value) -> Value {
    let mut p = json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)});
    if let (Some(p), Some(extra)) = (p.as_object_mut(), extra.as_object()) {
        p.extend(extra.clone());
    }
    p
}

/// A session with a new document holding one rectangle, selected.
fn with_document() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 400.0, "y": 400.0, "width": 20.0, "height": 10.0})).unwrap();
    s
}

/// The active document's undo and redo steps, layers and content.
fn state(s: &mut Session) -> (usize, usize, usize, Value) {
    let content = s.execute("document.inspect", &json!({})).unwrap();
    let d = s.doc().unwrap();
    (d.history.undo.len(), d.history.redo.len(), d.doc.layers.len(), content)
}

#[test]
fn placing_importer_checks_the_transformed_bounds_before_editing() {
    let image = json!({"objects": [{
        "type": "image", "pixelSize": [1, 1], "pixelsBase64": vectorcraft_format::base64_encode(&[255, 0, 0, 255]),
        "transform": [20, 0, 0, 10, 0, 0],
    }]})
    .to_string();
    for (index, output, half_width) in [(0, ART, 50.0), (1, image.as_str(), 10.0)] {
        let mut s = with_document();
        let mut manifest: Value = serde_json::from_str(&placing(&format!("test.place.canvas{index}"), r#"["tpc"]"#)).unwrap();
        if index == 1 {
            manifest["api"] = json!(4);
            manifest["outputKinds"] = json!(["image"]);
        }
        install(&mut s, &tpl::returning(&manifest.to_string(), output));
        let importer = format!("plugin.test.place.canvas{index}");
        let before = state(&mut s);
        for at in [[4_000_000.0, 400.0], [-4_000_000.0, 400.0], [400.0, 4_000_000.0], [400.0, -4_000_000.0]] {
            for template in [false, true] {
                assert!(
                    place(&mut s, "Art.tpc", b"?", json!({"at": at, "template": template, "importer": importer})).is_err(),
                    "{index}: {at:?}, template: {template}"
                );
                assert_eq!(state(&mut s), before);
            }
        }
        let inside = place_saved(&mut s, "Art.tpc", b"?", &json!({"at": [4_000_000.0 - half_width, 400.0], "importer": importer}));
        assert!(inside.is_ok(), "{index}: {inside:?}");
        assert_eq!(s.doc().unwrap().history.undo.len(), before.0 + 1);
    }
}

#[test]
fn cropped_svg_placement_checks_art_outside_its_frame_before_editing() {
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 100 100"><path d="M-20 -20 L120 -20 L120 120 L-20 120 Z"/></svg>"#;
    for at in [[3_999_940.0, 400.0], [-3_999_940.0, 400.0], [400.0, 3_999_940.0], [400.0, -3_999_940.0]] {
        for template in [false, true] {
            let mut s = with_document();
            let before = state(&mut s);
            assert!(
                place(&mut s, "cropped.svg", svg, json!({"at": at, "crop": "crop", "template": template})).is_err(),
                "{at:?}, template: {template}"
            );
            assert_eq!(state(&mut s), before);
        }
    }
    let mut s = with_document();
    place_saved(&mut s, "cropped.svg", svg, &json!({"at": [3_999_930.0, 400.0], "crop": "crop"})).unwrap();
}

/// A placed group: its name, the names of its children, and its bounds as `(x0, y0, x1, y1)`.
type Placed = (Option<String>, Vec<Option<String>>, (f64, f64, f64, f64));

/// The group `id` of the active document.
fn object(s: &Session, id: u64) -> Placed {
    let d = &s.doc().unwrap().doc;
    let n = d.node(NodeId(id)).expect("placed");
    let kids = match &n.kind {
        NodeKind::Group { children, clip: false } => children.iter().map(|c| c.name.clone()).collect(),
        other => panic!("not a group: {other:?}"),
    };
    let b = n.geometric_bounds_with(&d.symbol_boxes()).unwrap();
    (n.name.clone(), kids, (b.x0, b.y0, b.x1, b.y1))
}

/// A file only a placing importer reads is placed as one group named after the file, its objects in
/// the order the importer returned them and centered on `at`, embedded (also with `link: true`), as
/// one undo step that undo takes back whole.
#[test]
fn a_placing_importer_places_one_group_as_one_undo_step() {
    let mut s = with_document();
    let entry = install(&mut s, &tpl::returning(&placing("test.place.one", r#"["tpo"]"#), ART));
    assert_eq!((&entry["place"], &entry["permissions"]), (&json!(true), &json!(["import.read"])));
    let formats = s.execute("document.formats", &json!({})).unwrap();
    let listed = formats["formats"].as_array().unwrap().iter().find(|f| f["id"] == "plugin.test.place.one").expect("listed");
    assert_eq!(listed["place"], json!(true));

    let before = state(&mut s);
    let r = place(&mut s, "Shapes.tpo", b"?", json!({"at": [300, 400], "link": true})).unwrap();
    assert_eq!(
        (&r["format"], &r["linked"], &r["warnings"], &r["name"]),
        (&json!("plugin.test.place.one"), &json!(false), &json!(["1 layer merged"]), &json!("Shapes.tpo"))
    );
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1);
    let id = ids[0].as_u64().unwrap();
    let (name, kids, bounds) = object(&s, id);
    assert_eq!((name.as_deref(), kids), (Some("Shapes.tpo"), vec![Some("A".to_string()), Some("B".to_string())]));
    assert_eq!(bounds, (250.0, 375.0, 350.0, 425.0));
    assert_eq!(s.doc().unwrap().selection.objects, [NodeId(id)]);
    let after = state(&mut s);
    assert_eq!(after.0, before.0 + 1, "one undo step");
    s.execute("edit.undo", &json!({})).unwrap();
    let undone = state(&mut s);
    assert_eq!((undone.0, undone.1, undone.2), (before.0, 1, before.2));
    assert_eq!((&undone.3["layers"], &undone.3["history"]), (&before.3["layers"], &before.3["history"]));
}

#[test]
fn a_placing_importer_reads_a_range_in_place_mode() {
    let mut s = with_document();
    let manifest = placing("test.place.parts", r#"["tpp"]"#).replace(r#""place":true"#, r#""place":true,"api":10,"readsParts":true"#);
    let head = b"header";
    // Look for the two overlapping halves of `"mode":"place"` in the parameters.
    let first = format!(
        r#"(local $i i32) (local $last i32)
    (if (i32.lt_u (local.get $pl) (i32.const 14)) (then (return (i64.const -1))))
    (local.set $i (local.get $pp))
    (local.set $last (i32.add (local.get $pp) (i32.sub (local.get $pl) (i32.const 14))))
    (block $found
      (loop $scan
        (br_if $found (i32.and
          (i64.eq (i64.load (local.get $i)) (i64.const {}))
          (i64.eq (i64.load offset=6 (local.get $i)) (i64.const {}))))
        (if (i32.eq (local.get $i) (local.get $last)) (then (return (i64.const -1))))
        (local.set $i (i32.add (local.get $i) (i32.const 1)))
        (br $scan)))"#,
        i64::from_le_bytes(*b"\"mode\":\""),
        i64::from_le_bytes(*b":\"place\""),
    );
    install(&mut s, &tpl::returning_part(&manifest, &first, head.len() as u64, ART.len()));
    let bytes = [head.as_slice(), ART.as_bytes()].concat();
    let r = place(&mut s, "Drawing.tpp", &bytes, json!({"importer": "plugin.test.place.parts"})).unwrap();
    assert_eq!(r["format"], "plugin.test.place.parts");
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1);
    let (name, kids, _) = object(&s, ids[0].as_u64().unwrap());
    assert_eq!(name.as_deref(), Some("Drawing.tpp"));
    assert_eq!(kids, [Some("A".to_string()), Some("B".to_string())]);
}

/// An importer that reads its file in parts places a file at a path past the input limit, named or by its
/// extension. The limit applies to one given as data, to one whose start leaves its format open, and to one
/// that a script places.
#[test]
fn a_file_read_in_parts_is_placed_past_the_input_limit() {
    use std::io::{Seek, SeekFrom, Write};
    use vectorcraft_plugins::import::MAX_INPUT_BYTES;
    let dir = vectorcraft_testkit::TempDir::new("plugin-place-parts");
    let mut s = with_document();
    let at = MAX_INPUT_BYTES as u64 + 7;
    let manifest = placing("test.place.large", r#"["tplarge"]"#).replace(r#""place":true"#, r#""place":true,"api":10,"readsParts":true"#);
    install(&mut s, &tpl::returning_part(&manifest, "", at, ART.len()));
    // A file without data between its first bytes and the art.
    let large = |name: &str, head: &[u8]| {
        let path = dir.join(name);
        let mut file = std::fs::File::create(&path).unwrap();
        file.write_all(head).unwrap();
        file.seek(SeekFrom::Start(at)).unwrap();
        file.write_all(ART.as_bytes()).unwrap();
        path.to_string_lossy().into_owned()
    };
    let (path, archive) = (large("big.tplarge", b"TPL"), large("archive.tplarge", b"PK\x03\x04"));
    let named = "plugin.test.place.large";
    for p in [json!({"path": path}), json!({"path": path, "importer": named}), json!({"path": archive, "importer": named})] {
        let r = s.execute("file.place", &p).unwrap();
        assert_eq!(r["format"], named, "{p}");
        let (_, kids, _) = object(&s, r["ids"][0].as_u64().unwrap());
        assert_eq!(kids, [Some("A".to_string()), Some("B".to_string())], "{p}");
        let info = s.execute("file.place.info", &p).unwrap();
        assert_eq!((&info["width"], &info["height"]), (&json!(100.0), &json!(50.0)), "{p}");
    }

    let before = state(&mut s);
    let e = s.execute("file.place", &json!({"path": archive})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    let e = place(&mut s, "big.tplarge", &vec![0; MAX_INPUT_BYTES + 1], json!({})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    s.attach_script_data(dir.join("settings/Script Data"));
    let script = dir.join("main.jsx");
    std::fs::write(&script, format!("Folder.userData; vc.run('file.place', {{path: {}, importer: '{named}'}});", json!(path))).unwrap();
    let e = s.execute("script.run", &json!({"path": script.to_string_lossy()})).unwrap_err();
    assert!(e.to_string().contains("larger than"), "{e}");
    assert_eq!(state(&mut s).3, before.3);
}

/// `rect` fits the group in with its aspect, Template puts it on a new template layer, Replace swaps
/// the selected object at its center and stacking place, and `file.place.info` and the place cursor
/// read the file the same way.
#[test]
fn placing_follows_rect_template_and_replace() {
    let mut s = with_document();
    install(&mut s, &tpl::returning(&placing("test.place.ways", r#"["tpw"]"#), ART));
    let r = place(&mut s, "a.tpw", b"?", json!({"rect": [0, 0, 50, 50]})).unwrap();
    assert_eq!(object(&s, r["ids"][0].as_u64().unwrap()).2, (0.0, 12.5, 50.0, 37.5));

    let layers = s.doc().unwrap().doc.layers.len();
    let r = place(&mut s, "b.tpw", b"?", json!({"template": true})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.len(), layers + 1);
    let layer = d.layer_of(NodeId(r["ids"][0].as_u64().unwrap())).and_then(|l| d.node(l)).unwrap();
    assert!(matches!(layer.kind, NodeKind::Layer { template: true, .. }) && layer.locked);

    let rect = s.execute("shape.rectangle", &json!({"x": 400.0, "y": 100.0, "width": 20.0, "height": 10.0})).unwrap();
    let old = NodeId(rect["id"].as_u64().unwrap());
    let (parent, index, _) = s.doc().unwrap().doc.position(old).unwrap();
    let r = place(&mut s, "c.tpw", b"?", json!({"replace": true})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    assert!(d.node(old).is_none());
    assert_eq!(d.position(id).map(|(p, i, _)| (p, i)), Some((parent, index)));
    assert_eq!(object(&s, id.0).2, (360.0, 80.0, 460.0, 130.0));

    let info = s.execute("file.place.info", &json!({"name": "d.tpw", "dataBase64": vectorcraft_format::base64_encode(b"?")})).unwrap();
    assert_eq!((&info["format"], &info["width"], &info["height"]), (&json!("plugin.test.place.ways"), &json!(100.0), &json!(50.0)));
    let q = s.execute("file.place.queue", &json!({"files": [{"name": "e.tpw", "dataBase64": vectorcraft_format::base64_encode(b"?")}]})).unwrap();
    assert_eq!((&q["count"], &q["files"][0]["format"], &q["skipped"]), (&json!(1), &json!("plugin.test.place.ways"), &json!([])));
}

/// Guides the importer returns are left out of the placed group, and its box is that of the art
/// left, so a guide beside the art doesn't move it; output of guides alone places nothing.
#[test]
fn guides_are_left_out_of_what_is_placed() {
    let mut s = with_document();
    install(&mut s, &tpl::returning(&placing("test.place.guided", r#"["tpg"]"#), GUIDED));
    let r = place(&mut s, "a.tpg", b"?", json!({"at": [300, 400]})).unwrap();
    let (_, kids, bounds) = object(&s, r["ids"][0].as_u64().unwrap());
    assert_eq!((kids, bounds), (vec![Some("A".to_string())], (250.0, 375.0, 350.0, 425.0)));
    let info = s.execute("file.place.info", &json!({"name": "b.tpg", "dataBase64": vectorcraft_format::base64_encode(b"?")})).unwrap();
    assert_eq!((&info["width"], &info["height"]), (&json!(100.0), &json!(50.0)));

    let guides = r#"{"objects":[{"type":"path","guide":true,"path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,0]},{"p":[100,0]}]}]}}]}"#;
    install(&mut s, &tpl::returning(&placing("test.place.guides", r#"["tpq"]"#), guides));
    let before = state(&mut s);
    let e = place(&mut s, "c.tpq", b"?", json!({})).unwrap_err().to_string();
    assert!(e.contains("`c.tpq` has no art to place"), "{e}");
    assert_eq!(state(&mut s), before);
}

/// An importer at plug-in API level 4 places its type and images with its paths: the objects of its
/// visible layers go in the group, in order, the objects of a hidden layer are left out, and its
/// artboards leave the document's as they were.
#[test]
fn an_api_4_importer_places_type_and_images_of_its_visible_layers() {
    let mut s = with_document();
    let manifest = r#"{"id":"test.place.rich","name":"Test test.place.rich","version":"1","kind":"importer","api":4,"extensions":["tpr"],"place":true,"outputKinds":["type","image","layer","artboard"]}"#;
    let rect: Value = serde_json::from_str(ART).unwrap();
    let output = json!({
        "objects": [
            {"type": "type", "text": "Hello", "fontFamily": "No Such Family P9129", "fontSize": 24, "transform": [1, 0, 0, 1, 10, 40], "name": "Title"},
            {"type": "image", "pixelSize": [2, 1], "pixelsBase64": vectorcraft_format::base64_encode(&[255, 0, 0, 255, 0, 0, 255, 128]), "transform": [10, 0, 0, 10, 0, 100], "name": "Pic"},
            rect["objects"][0],
        ],
        "layers": [{"name": "Shown", "objects": [0, 1]}, {"name": "Hidden", "visible": false, "objects": [2]}],
        "artboards": [{"name": "Front", "rect": [0, 0, 200, 100]}],
    });
    install(&mut s, &tpl::returning(manifest, &output.to_string()));
    let boards = s.doc().unwrap().doc.artboards.clone();
    let r = place(&mut s, "Rich.tpr", b"?", json!({"at": [300, 400]})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let d = &s.doc().unwrap().doc;
    let NodeKind::Group { children, .. } = &d.node(id).expect("placed").kind else { panic!("not a group") };
    let kinds: Vec<(Option<&str>, bool, bool)> = children
        .iter()
        .map(|c| (c.name.as_deref(), matches!(c.kind, NodeKind::Text(_)), matches!(&c.kind, NodeKind::Image(im) if d.images.contains_key(&im.key))))
        .collect();
    assert_eq!(kinds, [(Some("Title"), true, false), (Some("Pic"), false, true)]);
    assert_eq!(d.artboards, boards);
}

/// The importer is told it places the file (`_context.mode`), with the file's extension and name,
/// and is given its parameters.
#[test]
fn the_importer_is_told_it_places() {
    let mut s = with_document();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let manifest = placing("test.place.mode", r#"["tpm"]"#).replace(r#""place":true"#, &format!(r#""place":true,"params":{params}"#));
    for (i, needle) in [r#""mode":"place""#, r#""extension":"tpm""#, r#""name":"Shapes""#, r#""density":10.0"#].into_iter().enumerate() {
        // ART when the parameters hold the needle; the file, which isn't JSON, otherwise.
        let wasm = wat::parse_str(tpl::when_given(&manifest, Given::Params, needle, ART)).unwrap();
        s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": i > 0})).unwrap();
        let r = place(&mut s, "Shapes.tpm", b"not json", json!({"params": {"density": 12}}));
        assert_eq!(r.map(|r| r["format"].clone()).map_err(|e| e.to_string()), Ok(json!("plugin.test.place.mode")), "{needle}");
        // The place cursor reads a file with the importer and the parameters it is given.
        let file = json!({"name": "Shapes.tpm", "dataBase64": vectorcraft_format::base64_encode(b"not json")});
        let files = json!({"files": [file], "importer": "plugin.test.place.mode", "params": {"density": 12}});
        let q = s.execute("file.place.queue", &files).unwrap();
        assert_eq!(q["files"][0]["format"], "plugin.test.place.mode", "{needle}: {q}");
    }
    let before = state(&mut s);
    let e = place(&mut s, "Shapes.tpm", b"", json!({"params": {"density": "lots"}})).unwrap_err();
    assert!(matches!(e, EngineError::BadParams { .. }), "{e}");
    assert_eq!(state(&mut s), before);
}

/// A parameter that the importer doesn't declare is refused with the nearest one it declares when a
/// file is placed, described or queued, and the document stays as it is. `file.place.queue` keeps
/// the files that another reader takes and names the error for this one. A replayed `file.place`
/// places the file without that parameter, and a file that a replayed `file.place.queue` loaded is placed by a click.
#[test]
fn a_parameter_the_importer_does_not_declare_places_nothing() {
    let mut s = with_document();
    let params = r#"{"density":{"type":"number","min":0,"max":10,"default":4}}"#;
    let manifest = placing("test.place.undeclared", r#"["tpu"]"#).replace(r#""place":true"#, &format!(r#""place":true,"params":{params}"#));
    install(&mut s, &tpl::returning(&manifest, ART));
    let why = "unknown parameter `params.densty`; did you mean `params.density`?";
    let shapes = json!({"name": "Shapes.tpu", "dataBase64": vectorcraft_format::base64_encode(b"?")});
    let mut call = shapes.clone();
    call["params"] = json!({"density": 2, "densty": 3});
    let before = state(&mut s);
    for (cmd, p) in [("file.place", &call), ("file.place.info", &call), ("file.place.queue", &json!({"files": [shapes], "params": {"densty": 3}}))] {
        let e = s.execute(cmd, p).unwrap_err();
        assert!(e.to_string().contains(why), "{cmd}: {e}");
        assert_eq!(state(&mut s), before, "{cmd}");
    }
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><rect width="10" height="10"/></svg>"#;
    let art = json!({"name": "a.svg", "dataBase64": vectorcraft_format::base64_encode(svg)});
    let q = s.execute("file.place.queue", &json!({"files": [art, shapes], "params": {"densty": 3}})).unwrap();
    assert_eq!(q["files"].as_array().map(Vec::len), Some(1), "{q}");
    assert!(q["skipped"][0].to_string().contains(why), "{q}");
    s.execute("file.place.info", &json!({"name": "Shapes.tpu", "dataBase64": shapes["dataBase64"], "params": {"density": 2}})).unwrap();

    let r = s.replay("file.place", &call).unwrap();
    assert_eq!(r["format"], "plugin.test.place.undeclared");
    assert_eq!(state(&mut s).0, before.0 + 1);

    s.replay("file.place.queue", &json!({"files": [shapes], "params": {"density": 2, "densty": 3}})).unwrap();
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 100.0, 100.0), ViewInfo::default()).unwrap();
    }
    assert_eq!(state(&mut s).0, before.0 + 2);
}

/// A click places a queued file when its importer has dropped a parameter the queue used.
#[test]
fn the_place_cursor_uses_the_replacement_importers_parameters() {
    let mut s = with_document();
    let manifest = placing("test.place.replaced", r#"["tprepl"]"#);
    let with_density = manifest.replace(r#""place":true"#, r#""place":true,"params":{"density":{"type":"number","default":4}}"#);
    install(&mut s, &tpl::returning(&with_density, ART));
    let file = json!({"name": "Shapes.tprepl", "dataBase64": vectorcraft_format::base64_encode(b"?")});
    let q = s.execute("file.place.queue", &json!({"files": [file], "params": {"density": 2}})).unwrap();
    assert_eq!(q["files"][0]["format"], "plugin.test.place.replaced");

    let wasm = wat::parse_str(tpl::returning(&manifest, ART)).unwrap();
    s.execute("plugin.install", &json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "replace": true})).unwrap();
    let before = state(&mut s);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 100.0, 100.0), ViewInfo::default()).unwrap();
    }
    assert_eq!(state(&mut s).0, before.0 + 1);
}

/// A click places a queued file when an importer installed since then comes first for its extension and does
/// not declare a parameter the queue used.
#[test]
fn the_place_cursor_uses_the_parameters_of_the_importer_that_now_comes_first() {
    let mut s = with_document();
    let manifest = placing("test.place.second", r#"["tpfirst"]"#);
    let with_density = manifest.replace(r#""place":true"#, r#""place":true,"params":{"density":{"type":"number","default":4}}"#);
    install(&mut s, &tpl::returning(&with_density, ART));
    let file = json!({"name": "Shapes.tpfirst", "dataBase64": vectorcraft_format::base64_encode(b"?")});
    let q = s.execute("file.place.queue", &json!({"files": [file], "params": {"density": 2}})).unwrap();
    assert_eq!(q["files"][0]["format"], "plugin.test.place.second");

    install(&mut s, &tpl::returning(&placing("test.place.first", r#"["tpfirst"]"#), ART));
    let before = state(&mut s);
    for kind in [PointerKind::Down, PointerKind::Up] {
        s.pointer(&PointerEvent::new(kind, 100.0, 100.0), ViewInfo::default()).unwrap();
    }
    assert_eq!(state(&mut s).0, before.0 + 1);
}

/// Built-in formats keep their files: an importer that lists `svg` places an `.svg` only when
/// `importer` names it. An importer whose manifest doesn't set `place` opens its files and places
/// none: File › Place doesn't read them, and naming it is an error, as is naming it for a file of an
/// extension it doesn't list.
#[test]
fn built_in_formats_and_open_only_importers_keep_their_files() {
    let mut s = with_document();
    install(&mut s, &tpl::returning(&placing("test.place.svg", r#"["tps","svg"]"#), ART));
    install(&mut s, &tpl::returning(&tpl::importer("test.place.openonly", r#"["tpx"]"#, "{}"), ART));
    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"><rect width="10" height="10"/></svg>"#;
    assert_eq!(place(&mut s, "a.svg", svg, json!({})).unwrap()["format"], "svg");
    assert_eq!(place(&mut s, "b.svg", svg, json!({"importer": "plugin.test.place.svg"})).unwrap()["format"], "plugin.test.place.svg");
    assert_eq!(place(&mut s, "c.tps", svg, json!({})).unwrap()["format"], "svg", "an SVG named as the importer's file");

    let before = state(&mut s);
    let e = place(&mut s, "d.tpx", b"?", json!({})).unwrap_err().to_string();
    assert!(e.contains("not a format VectorCraft reads"), "{e}");
    let e = place(&mut s, "d.tpx", b"?", json!({"importer": "plugin.test.place.openonly"})).unwrap_err().to_string();
    assert!(e.contains("doesn't place them") && e.contains("Test test.place.openonly"), "{e}");
    let e = place(&mut s, "d.tpx", b"?", json!({"importer": "plugin.test.place.svg"})).unwrap_err().to_string();
    assert!(e.contains(".tps, .svg") && e.contains("d.tpx"), "{e}");
    let e = place(&mut s, "d.tps", b"?", json!({"importer": 3})).unwrap_err().to_string();
    assert!(e.contains("`importer` must be"), "{e}");
    assert_eq!(state(&mut s), before);
    // The open-only importer still opens its files.
    let r = s.execute("document.open", &json!({"name": "d.tpx", "dataBase64": vectorcraft_format::base64_encode(b"?")})).unwrap();
    assert_eq!(r["format"], "plugin.test.place.openonly");
}

#[test]
fn a_freehand_extension_alone_does_not_displace_an_installed_importer() {
    use vectorcraft_plugins::import::{MAX_INPUT_BYTES, Mode};
    let mut s = with_document();
    install(&mut s, &tpl::returning(&placing("test.place.shared", r#"["fh11"]"#), ART));
    install(&mut s, &tpl::returning(&tpl::importer("test.place.fhopen", r#"["ft11"]"#, "{}"), ART));
    let data = b"other drawing";
    assert_eq!(fileio::document_prefix_limit("other.fh11", data, Some(Mode::Place)).unwrap(), Some(MAX_INPUT_BYTES));
    assert_eq!(fileio::read_document_stream_for("other.ft11", data.as_slice(), 8, Some(Mode::Import)).unwrap(), data);
    assert!(fileio::read_document_stream_for("other.ft11", data.as_slice(), 8, Some(Mode::Place)).is_err());
    assert!(fileio::read_document_stream_for("bad.fh11", &b"AGD6....."[..], 8, Some(Mode::Import)).is_err());
    // The FreeHand limit is higher than the importers' on 64-bit builds only. The importers' limit
    // stops a file that only an importer can read on every build.
    let limit = fileio::freehand_input_limit();
    assert_eq!(limit > MAX_INPUT_BYTES, cfg!(target_pointer_width = "64"));
    let endless = std::io::Read::chain(data.as_slice(), std::io::repeat(b' '));
    let error = fileio::read_document_stream_for("other.fh11", endless, limit, Some(Mode::Place)).unwrap_err();
    assert!(error.to_string().contains(&format!("{MAX_INPUT_BYTES} bytes")), "{error}");
    let mut big = data.to_vec();
    big.resize(MAX_INPUT_BYTES + 3, b' ');
    let error = place(&mut s, "other.fh11", &big, json!({})).unwrap_err();
    assert!(error.to_string().contains(&format!("{MAX_INPUT_BYTES} bytes")), "{error}");
    let open = |s: &mut Session, name: &str, bytes: &[u8]| {
        s.execute("document.open", &json!({"name": name, "dataBase64": vectorcraft_format::base64_encode(bytes)}))
    };
    assert_eq!(open(&mut s, "other.FH11", data).unwrap()["format"], "plugin.test.place.shared");
    assert_eq!(place(&mut s, "other.fh11", data, json!({})).unwrap()["format"], "plugin.test.place.shared");
    assert_eq!(open(&mut s, "other.ft11", data).unwrap()["format"], "plugin.test.place.fhopen");
    assert!(place(&mut s, "other.ft11", data, json!({})).is_err());

    let drawing = vectorcraft_freehand::synth::demo_at(11);
    assert_eq!(open(&mut s, "art.fh11", &drawing).unwrap()["format"], "freehand");
    assert_eq!(place(&mut s, "art.fh11", &drawing, json!({})).unwrap()["format"], "freehand");
    assert!(open(&mut s, "bad.fh11", b"AGD6....").is_err());
    assert!(place(&mut s, "bad.fh11", b"AGD6....", json!({})).is_err());
    assert_eq!(place(&mut s, "art.fh11", &drawing, json!({"importer":"plugin.test.place.shared"})).unwrap()["format"], "plugin.test.place.shared");
}

/// With a FreeHand limit below the importers', as on 32-bit builds, a stream of an importer's
/// extension is read up to the importers' limit, and past it only for a format VectorCraft reads.
#[test]
fn an_importers_stream_past_the_freehand_limit_stops_at_the_importers_limit() {
    use std::io::Read;
    use vectorcraft_plugins::import::{MAX_INPUT_BYTES, Mode};
    let mut s = with_document();
    install(&mut s, &tpl::returning(&tpl::importer("test.place.reach", r#"["tpr"]"#, "{}"), ART));
    // `start` followed by spaces, 100 bytes past the importers' limit.
    let length = MAX_INPUT_BYTES + 100;
    let long = |start: &'static [u8]| start.chain(std::io::repeat(b' ')).take(length as u64);

    let mut other = long(b"other drawing");
    let error = fileio::read_document_stream_for("large.tpr", &mut other, 8, Some(Mode::Import)).unwrap_err();
    assert!(error.to_string().contains(&format!("{MAX_INPUT_BYTES} bytes")), "{error}");
    assert_eq!(other.limit(), 99, "one byte past the limit is read");

    let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" width="50" height="40"/>"#;
    let read = fileio::read_document_stream_for("svg.tpr", long(svg), 8, Some(Mode::Import)).unwrap();
    assert_eq!(read.len(), length, "an SVG named as the importer's file");
    let read = fileio::read_document_stream_for("small.tpr", b"other drawing".as_slice(), 8, Some(Mode::Import)).unwrap();
    assert_eq!(read, b"other drawing");
}

/// File › Place's dialog lists a placing importer's extensions, under its name and in "All placeable
/// files", and not an open-only importer's; relinking an image keeps the built-in filters. A file only
/// a placing importer reads is dropped onto the canvas to be placed rather than opened.
#[test]
fn the_place_dialog_lists_placing_importers() {
    let mut s = Session::new();
    install(&mut s, &tpl::returning(&placing("test.place.list", r#"["tpl","svg"]"#), ART));
    install(&mut s, &tpl::returning(&tpl::importer("test.place.listopen", r#"["tpy"]"#, "{}"), ART));
    let filters: Vec<_> = fileio::place_dialog_filters().collect();
    assert!(filters.contains(&("Test test.place.list", &["tpl"][..])), "{filters:?}");
    let at = |label: &str| filters.iter().position(|f| f.0 == label);
    assert!(at("Targa") < at("Test test.place.list") && at("Test test.place.list") < at("TIFF"), "sorted among the formats: {filters:?}");
    let all = filters.first().unwrap();
    assert_eq!(all.0, "All placeable files");
    assert!(all.1.contains(&"tpl") && !all.1.contains(&"tpy"), "{all:?}");
    assert_eq!(all.1.iter().filter(|e| **e == "svg").count(), 1);
    assert!(!filters.iter().any(|(_, exts)| exts.contains(&"tpy")));
    assert!(!fileio::place_filters().any(|(_, exts)| exts.contains(&"tpl")));
    assert!(fileio::places_with_importer("x.TPL") && !fileio::opens_with_importer("x.tpl"));
    assert!(!fileio::places_with_importer("x.tpy") && fileio::opens_with_importer("x.tpy"));
    assert!(!fileio::places_with_importer("x.svg"));
}

/// Nothing is placed, and the document keeps its content and undo steps, when the importer declines,
/// returns output that doesn't pass the checks, traps or is canceled, or when the file is larger
/// than an importer reads: that file is refused from its size, before it is read.
#[test]
fn failures_place_nothing() {
    let mut s = with_document();
    let far = r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[0,0]},{"p":[9000000,0]}]}]}}]}"#;
    let cases = [
        ("test.place.fail.declines", r#"{"error":"Not a drawing."}"#, "Not a drawing."),
        ("test.place.fail.notjson", "not json", "JSON"),
        ("test.place.fail.empty", r#"{"objects":[]}"#, "the importer returned no objects"),
        ("test.place.fail.key", r#"{"objects":[],"layers":[]}"#, "not `layers`"),
        ("test.place.fail.far", far, "4000000"),
        (
            "test.place.fail.point",
            r#"{"objects":[{"type":"path","path":{"subpaths":[{"closed":false,"anchors":[{"p":[5,5]}]}]}}]}"#,
            "no art to place",
        ),
    ];
    for (id, output, _) in cases {
        install(&mut s, &tpl::returning(&placing(id, r#"["tpf"]"#), output));
    }
    install(&mut s, &tpl::module(&placing("test.place.fail.traps", r#"["tpf"]"#), "(unreachable)", "", 1));
    install(&mut s, &tpl::module(&placing("test.place.fail.spins", r#"["tpf"]"#), SPINS, "", 1));
    let before = state(&mut s);
    for (id, _, why) in cases {
        let e = place(&mut s, "x.tpf", b"?", json!({"importer": format!("plugin.{id}")})).unwrap_err().to_string();
        assert!(e.contains(why) && e.contains("x.tpf"), "{id}: {e}");
        assert_eq!(state(&mut s), before, "{id}");
    }
    assert!(place(&mut s, "x.tpf", b"?", json!({"importer": "plugin.test.place.fail.traps"})).is_err());
    assert_eq!(state(&mut s), before, "trapped");
    let token = vectorcraft_doc::cancel::CancelToken::new();
    token.cancel();
    let r = vectorcraft_doc::cancel::scope(&token, None, || place(&mut s, "x.tpf", b"?", json!({"importer": "plugin.test.place.fail.spins"})));
    assert!(matches!(r, Err(EngineError::Cancelled)), "{r:?}");
    assert_eq!(state(&mut s), before, "canceled");

    // A file one byte past the limit, without data in it: the size alone refuses it.
    let dir = std::env::temp_dir().join(format!("vc-plugin-place-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let big = dir.join("big.tpf");
    std::fs::File::create(&big).unwrap().set_len(vectorcraft_plugins::import::MAX_INPUT_BYTES as u64 + 1).unwrap();
    let e = s.execute("file.place", &json!({"path": big.to_string_lossy(), "importer": "plugin.test.place.fail.declines"})).unwrap_err().to_string();
    assert!(e.contains("can't place `big.tpf`") && e.contains("larger than"), "{e}");
    let e = s.execute("file.place", &json!({"path": big.to_string_lossy()})).unwrap_err().to_string();
    assert!(e.contains("larger than"), "by its extension: {e}");
    assert_eq!(state(&mut s), before, "too large");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A file past the limit, placed with `importer` named, is refused from its size before any of it
/// is read: here the file can't be read at all, and the error is still the size.
#[test]
fn a_named_importer_refuses_a_large_file_before_reading_it() {
    let mut s = with_document();
    install(&mut s, &tpl::returning(&placing("test.place.unread", r#"["tpu"]"#), ART));
    let dir = std::env::temp_dir().join(format!("vc-plugin-place-unread-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let big = dir.join("big.tpu");
    std::fs::File::create(&big).unwrap().set_len(vectorcraft_plugins::import::MAX_INPUT_BYTES as u64 + 1).unwrap();
    // Unix: no read permission. Windows: another handle that shares nothing.
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&big, std::fs::Permissions::from_mode(0o000)).unwrap();
    }
    #[cfg(windows)]
    let _held = {
        use std::os::windows::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().read(true).share_mode(0).open(&big).unwrap()
    };
    // A user that reads the file anyway (root) can't show the order of the checks.
    if std::fs::File::open(&big).is_ok() {
        let _ = std::fs::remove_dir_all(&dir);
        return;
    }
    let before = state(&mut s);
    let e = s.execute("file.place", &json!({"path": big.to_string_lossy(), "importer": "plugin.test.place.unread"})).unwrap_err().to_string();
    assert!(e.contains("can't place `big.tpu`") && e.contains("larger than"), "{e}");
    assert_eq!(state(&mut s), before);
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&big, std::fs::Permissions::from_mode(0o644));
    }
    #[cfg(windows)]
    drop(_held);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn nested_importer_placement_keeps_visible_sublayers_as_ordered_groups() {
    let mut s = with_document();
    let manifest = r#"{"id":"test.place.nested","name":"Nested placement","version":"1","kind":"importer","api":4,"extensions":["tpn"],"place":true,"outputKinds":["layer"]}"#;
    let art: Value = serde_json::from_str(ART).unwrap();
    let mut objects = vec![art["objects"][0].clone(); 6];
    for (i, object) in objects.iter_mut().enumerate() {
        object["name"] = json!(format!("Art {i}"));
    }
    let output = json!({"objects": objects, "layers": [
        {"name":"Outer", "children":[2,
            {"name":"Inside", "locked":true, "children":[1,
                {"name":"Hidden child", "visible":false, "objects":[3]},
                {"name":"Deep", "objects":[4]}]},
            0]},
        {"name":"Hidden parent", "visible":false, "children":[{"name":"Visible child", "objects":[5]}]}
    ]});
    let entry = install(&mut s, &tpl::returning(manifest, &output.to_string()));
    assert_eq!(entry["permissions"], json!(["import.read"]));
    let before = state(&mut s);
    let r = place(&mut s, "Nested.tpn", b"?", json!({"at": [300, 400]})).unwrap();
    let id = r["ids"][0].as_u64().unwrap();
    let check = |s: &Session| {
        let d = &s.doc().unwrap().doc;
        let root = d.node(NodeId(id)).unwrap();
        let NodeKind::Group { children, .. } = &root.kind else { panic!("not a placed group") };
        let [first, inside, last] = children.as_slice() else { panic!("wrong visible outer members") };
        assert_eq!((first.name.as_deref(), last.name.as_deref()), (Some("Art 2"), Some("Art 0")));
        assert!(matches!(first.kind, NodeKind::Path { .. }) && matches!(last.kind, NodeKind::Path { .. }));
        assert_eq!(inside.name.as_deref(), Some("Inside"));
        assert!(inside.locked);
        let NodeKind::Group { children, .. } = &inside.kind else { panic!("sublayer is not a group") };
        let [middle, deep] = children.as_slice() else { panic!("wrong visible inner members") };
        assert_eq!(middle.name.as_deref(), Some("Art 1"));
        assert!(matches!(middle.kind, NodeKind::Path { .. }));
        assert_eq!(deep.name.as_deref(), Some("Deep"));
        let NodeKind::Group { children, .. } = &deep.kind else { panic!("deep sublayer is not a group") };
        let [path] = children.as_slice() else { panic!("wrong deep members") };
        assert_eq!(path.name.as_deref(), Some("Art 4"));
        assert!(matches!(path.kind, NodeKind::Path { .. }));
    };
    check(&s);
    assert_eq!(state(&mut s).0, before.0 + 1);
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(state(&mut s).3["layers"], before.3["layers"]);
    assert!(s.doc().unwrap().doc.node(NodeId(id)).is_none());
    s.execute("edit.redo", &json!({})).unwrap();
    check(&s);
}
