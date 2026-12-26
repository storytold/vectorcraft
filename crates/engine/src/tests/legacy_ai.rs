//! Save As › `.ai` with `aiVersion: "7"`: legacy `.ai` files of version 7, one per artboard, that open with
//! their layers and groups (#868).

use serde_json::{Value, json};

use crate::tests_links::Folder;
use crate::tests_menucmds::{place_undecodable_png, place_undecodable_png_sized};
use crate::*;

/// Three artboards (named A, B and C) with a rectangle on each, on two layers: the first
/// rectangle's group (with a second one) on `Layer 1`, the others on `Top`.
fn three_boards() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "name": "A"})).unwrap();
    for (i, name) in ["B", "C"].iter().enumerate() {
        let x = 200.0 * (i + 1) as f64;
        s.execute("artboard.new", &json!({"x": x, "y": 0, "width": 100, "height": 100, "name": name})).unwrap();
    }
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("select.all", &json!({})).unwrap();
    s.execute("object.group", &json!({})).unwrap();
    s.execute("layer.new", &json!({"name": "Top"})).unwrap();
    for x in [210, 410] {
        s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 30, "height": 30})).unwrap();
    }
    s
}

fn layer_names(d: &vectorcraft_doc::Document) -> Vec<String> {
    d.layers.iter().map(|l| l.name.clone().unwrap_or_default()).collect()
}

fn warnings(r: &Value) -> Vec<String> {
    r["warnings"].as_array().map(|w| w.iter().filter_map(|w| w.as_str().map(str::to_string)).collect()).unwrap_or_default()
}

#[test]
fn each_artboard_is_a_file_that_opens_with_its_layers() {
    let dir = Folder::new("ai8");
    let mut s = three_boards();
    let path = dir.file("Poster.ai");
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7"})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(files, [dir.file("Poster-A.ai"), dir.file("Poster-B.ai"), dir.file("Poster-C.ai")], "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("file of its own")), "{r}");
    for (f, objects) in [(files[0], 1), (files[1], 1), (files[2], 1)] {
        let bytes = std::fs::read(f).unwrap();
        assert!(bytes.starts_with(b"%!PS-Adobe-3.0\n"), "{f}");
        s.execute("document.open", &json!({"path": f})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(d.artboards.len(), 1, "{f}");
        assert_eq!(layer_names(d), ["Layer 1", "Top"], "{f}");
        let count: usize = d.layers.iter().map(|l| l.children().map_or(0, Vec::len)).sum();
        assert_eq!(count, objects, "{f}");
    }
    // Artboard A's file: the group of two rectangles in Layer 1, nothing on Top.
    s.execute("document.open", &json!({"path": files[0]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let group = &d.layers[0].children().unwrap()[0];
    assert!(matches!(&group.kind, vectorcraft_doc::NodeKind::Group { children, clip: false } if children.len() == 2), "{:?}", group.kind);
    assert!(d.layers[1].children().unwrap().is_empty());
}

#[test]
fn one_artboard_is_the_file_itself_and_save_writes_it_again() {
    let dir = Folder::new("ai8-one");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    let path = dir.file("One.ai");
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7"})).unwrap();
    assert!(r["files"].is_null(), "{r}");
    assert!(std::fs::read(&path).unwrap().starts_with(b"%!PS"));
    // Save remembers the version.
    std::fs::remove_file(&path).unwrap();
    s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 30, "height": 30})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert!(std::fs::read(&path).unwrap().starts_with(b"%!PS"));
}

#[test]
fn the_default_stays_pdf_compatible_and_other_versions_are_refused() {
    let mut s = three_boards();
    for p in [json!({"format": "ai"}), json!({"format": "ai", "aiVersion": "pdf"})] {
        let r = s.execute("file.saveCopy", &p).unwrap();
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        assert!(bytes.starts_with(b"%PDF"), "{p}");
    }
    assert!(s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "3"})).is_err());
    let v = s.execute("file.formatOptions", &json!({"format": "ai"})).unwrap();
    assert_eq!(v["options"]["aiVersion"]["value"], "pdf", "{v}");
}

/// The file a save without a path answers.
fn base64(r: &Value) -> Vec<u8> {
    vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()
}

/// The editing copy for other apps that the `.ai` file `bytes` carries, read on its own, and its
/// program.
fn editing_copy(bytes: &[u8]) -> (vectorcraft_doc::Document, String) {
    let data = vectorcraft_pdf::illustrator_data(bytes, None).expect("an editing copy");
    let program = vectorcraft_eps::decode_ai_private(data.as_slice()).unwrap();
    (vectorcraft_eps::ai_alone(&data).unwrap().0, String::from_utf8_lossy(&program).into_owned())
}

/// `aiVersion: "14"` (or the number) saves one PDF-compatible file of every artboard, whose editing
/// copy has the version 14 form and holds the layers; the document it carries opens unchanged, and
/// a save that names no version writes that one again.
#[test]
fn version_14_is_a_pdf_with_the_older_editing_copy() {
    let dir = Folder::new("ai14");
    let mut s = three_boards();
    let before = layer_names(&s.doc().unwrap().doc);
    let path = dir.file("Poster.ai");
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": 14})).unwrap();
    assert!(r["files"].is_null(), "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("artboard names")), "{r}");
    let is_14 = |bytes: &[u8]| {
        assert!(bytes.starts_with(b"%PDF"));
        let (copy, program) = editing_copy(bytes);
        assert_eq!((copy.artboards.len(), layer_names(&copy)), (3, before.clone()));
        program.contains("(CropAreaArray)") && !program.contains("(ArtboardArray)")
    };
    assert!(is_14(&std::fs::read(&path).unwrap()));
    s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 30, "height": 30})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert!(is_14(&std::fs::read(&path).unwrap()));
    let mut opened = Session::new();
    opened.execute("document.open", &json!({"path": path})).unwrap();
    let names: Vec<&str> = opened.doc().unwrap().doc.artboards.iter().map(|a| a.name.as_str()).collect();
    assert_eq!(names, ["A", "B", "C"]);
    // Without PDF content the copy is there too; the default keeps the newest form.
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "14", "pdfCompatible": false})).unwrap();
    assert!(is_14(&base64(&r)));
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "pdf"})).unwrap();
    assert!(!is_14(&base64(&r)));
}

/// `aiVersion: "15"` and `16` write the editing copy in the form of that version, which holds the
/// artboards' names; a save that names no version writes the last one again.
#[test]
fn versions_15_and_16_keep_the_artboard_names() {
    let dir = Folder::new("ai15");
    let mut s = three_boards();
    let version_of = |bytes: &[u8]| {
        let (copy, program) = editing_copy(bytes);
        let names: Vec<&str> = copy.artboards.iter().map(|a| a.name.as_str()).collect();
        assert_eq!(names, ["A", "B", "C"]);
        program.lines().find_map(|l| l.strip_prefix("%%AI8_CreatorVersion: ")).unwrap().to_string()
    };
    let path = dir.file("Poster.ai");
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "15"})).unwrap();
    assert!(!warnings(&r).iter().any(|w| w.contains("artboard names")), "{r}");
    assert_eq!(version_of(&std::fs::read(&path).unwrap()), "15.0.0");
    s.execute("shape.rectangle", &json!({"x": 10, "y": 50, "width": 30, "height": 30})).unwrap();
    s.execute("document.save", &json!({})).unwrap();
    assert_eq!(version_of(&std::fs::read(&path).unwrap()), "15.0.0");
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": 16})).unwrap();
    assert_eq!(version_of(&base64(&r)), "16.0.0");
}

/// An older version is the form of the editing copy: options that leave the copy out are refused,
/// and so are templates and versions that aren't written. The errors name the version asked for.
#[test]
fn older_versions_need_the_editing_copy() {
    let mut s = three_boards();
    for (p, why) in [
        (json!({"aiVersion": "14", "editingData": false}), "aiVersion 14 is the form of the editing data: editingData can't be false"),
        (json!({"aiVersion": "15", "useArtboards": false}), "aiVersion 15 needs the artboards"),
        (json!({"aiVersion": "16", "range": "2"}), "aiVersion 16 needs every artboard"),
    ] {
        let mut params = json!({"format": "ai"});
        params.as_object_mut().unwrap().extend(p.as_object().unwrap().clone());
        let e = s.execute("document.export", &params).unwrap_err().to_string();
        assert!(e.contains(why), "{params}: {e}");
    }
    let e = s.execute("file.saveAsTemplate", &json!({"format": "ait", "aiVersion": "15"})).unwrap_err().to_string();
    assert!(e.contains("aiVersion 15 writes .ai files"), "{e}");
    let e = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "13"})).unwrap_err().to_string();
    assert!(e.contains("\"16\", \"15\" or \"14\"") && e.contains("\"7\""), "{e}");
}

/// Artboards that version 14 can't hold are refused with the save's options, before its job starts.
#[test]
fn version_14_artboards_are_checked_before_the_save_starts() {
    use crate::cmd::fileio::{SaveMode, save_plan};
    let mut s = three_boards();
    let params = json!({"path": "/tmp/boards.ai", "format": "ai", "options": {"aiVersion": "14"}});
    save_plan(&s, SaveMode::Copy, &params).unwrap().validate(&s).unwrap();
    s.execute("artboard.new", &json!({"x": 16_000, "y": 0, "width": 1000, "height": 100})).unwrap();
    let e = save_plan(&s, SaveMode::Copy, &params).unwrap().validate(&s).unwrap_err().to_string();
    assert!(e.contains("16,381 pt"), "{e}");
}

#[test]
fn errors_name_the_legacy_ai_not_the_pdf_compatible_one() {
    let mut s = three_boards();
    for (cmd, p) in [
        ("file.saveCopy", json!({"format": "ai", "aiVersion": "7", "artboard": "2"})),
        ("document.export", json!({"format": "ai", "aiVersion": "7", "range": 2})),
    ] {
        let e = s.execute(cmd, &p).unwrap_err().to_string();
        assert!(e.contains("legacy .ai (version 7) options: invalid type") && !e.contains("PDF-compatible"), "{cmd}: {e}");
    }
    // Version 7 writes a legacy .ai whatever pdfCompatible says, and its errors and notes name it.
    let e = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "pdfCompatible": false, "artboard": "2"})).unwrap_err().to_string();
    assert!(e.contains("legacy .ai (version 7) options: invalid type"), "{e}");
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "artboard": 1, "version": 3})).unwrap();
    assert!(r["warnings"].to_string().contains("`version` was not used: legacy .ai (version 7) files don't read it"), "{r}");
    // Several artboards are several files, which one encoded file can't hold.
    let d = &s.doc().unwrap().doc;
    let e = crate::cmd::fileio::encode_with_warnings(d, "ai", &json!({"aiVersion": "7"})).unwrap_err().to_string();
    assert!(e.contains("legacy .ai (version 7) writes one file per artboard here") && !e.contains("PDF-compatible"), "{e}");
    assert!(crate::cmd::fileio::encode_with_warnings(d, "ai", &json!({"aiVersion": "7", "artboard": 2})).is_ok());
    // The PDF-compatible file keeps its name.
    let e = s.execute("document.export", &json!({"format": "ai", "includeLinked": "yes"})).unwrap_err().to_string();
    assert!(e.contains("PDF-compatible .ai options: invalid type") && !e.contains("legacy"), "{e}");
}

#[test]
fn transparency_and_appearances_are_written_as_plain_art_and_type_as_text() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 50, "height": 50})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 120, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("text.create", &json!({"x": 100, "y": 80, "text": "Hi", "size": 24})).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    let w = warnings(&r);
    assert!(w.iter().any(|w| w.contains("written opaque")), "{w:?}");
    assert!(!w.iter().any(|w| w.contains("type") && w.contains("outlines")), "{w:?}");
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let text = String::from_utf8(bytes.clone()).unwrap();
    // No transparency operators: version 7 has none.
    assert!(!text.contains(" Xy\n"), "{text}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(d.layers.len(), 1);
    assert!(d.layers.iter().all(|l| l.children().is_some_and(|c| !c.is_empty())));
    let mut opaque = true;
    d.walk(|n| opaque &= n.opacity == 1.0);
    assert!(opaque);
    assert_eq!(texts(d), ["Hi"]);
}

/// The plain text of every text object of `d`.
fn texts(d: &vectorcraft_doc::Document) -> Vec<String> {
    let mut out = vec![];
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Text(t) = &n.kind {
            out.push(t.plain_text());
        }
    });
    out
}

#[test]
fn type_can_be_written_as_outlines() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("text.create", &json!({"x": 20, "y": 50, "text": "Café", "size": 24})).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "outlineText": true})).unwrap();
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(texts(d).is_empty());
    let mut paths = 0;
    d.walk(|n| paths += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Compound { .. } | vectorcraft_doc::NodeKind::Path { .. })));
    assert!(paths > 0);
    assert!(s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "outlineText": "yes"})).is_err());
    let v = s.execute("file.formatOptions", &json!({"format": "ai"})).unwrap();
    assert_eq!(v["options"]["outlineText"]["value"], false, "{v}");
}

#[test]
fn hidden_objects_go_to_a_hidden_layer_or_are_left_out_or_shown() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 60, "y": 10, "width": 30, "height": 30})).unwrap();
    s.execute("object.hide", &json!({})).unwrap();
    let saved = |s: &mut Session, hidden: Value| {
        let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "hiddenObjects": hidden})).unwrap();
        s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
        let d = s.doc().unwrap().doc.clone();
        s.execute("file.close", &json!({})).unwrap();
        (d, warnings(&r))
    };
    let (d, w) = saved(&mut s, Value::Null);
    assert_eq!(layer_names(&d), ["Layer 1", "Layer 1 (hidden)"], "{w:?}");
    assert!(d.layers[0].visible && !d.layers[1].visible);
    assert!(w.iter().any(|w| w.contains("hidden layer")), "{w:?}");
    let (d, _) = saved(&mut s, json!("omit"));
    assert_eq!(layer_names(&d), ["Layer 1"]);
    assert_eq!(d.layers[0].children().map(Vec::len), Some(1));
    let (d, _) = saved(&mut s, json!("visible"));
    assert_eq!(layer_names(&d), ["Layer 1"]);
    assert_eq!(d.layers[0].children().map(|c| c.iter().filter(|n| n.visible).count()), Some(2));
    assert!(s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "hiddenObjects": "behind"})).is_err());
    let v = s.execute("file.formatOptions", &json!({"format": "ai"})).unwrap();
    assert_eq!(v["options"]["hiddenObjects"]["value"], "layer", "{v}");
}

/// The hidden object in a group with a Pathfinder effect goes where `hiddenObjects` puts it, though the
/// save expands the effect.
#[test]
fn save_as_keeps_hidden_pathfinder_members() {
    use std::sync::Arc;

    use craft_geom::{Rect, shapes};
    use vectorcraft_color::{Color, Paint};
    use vectorcraft_doc::{Appearance, Effect, Node};

    let dir = Folder::new("ai7-hidden-pathfinder");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let shown = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(10.0, 10.0, 40.0, 40.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let other = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(20.0, 10.0, 50.0, 40.0)),
        Appearance::basic(Paint::solid(Color::rgb(1.0, 0.0, 0.0)), Paint::None, 0.0),
    );
    let mut off = Node::path(
        doc.alloc_id(),
        shapes::rectangle(Rect::new(60.0, 10.0, 90.0, 40.0)),
        Appearance::basic(Paint::solid(Color::rgb(0.0, 0.0, 1.0)), Paint::None, 0.0),
    );
    off.visible = false;
    let mut group = Node::group(doc.alloc_id(), vec![Arc::new(shown), Arc::new(other), Arc::new(off)]);
    group.appearance.effects.push(Effect { id: "pathfinder.add".into(), params: json!({}), visible: true });
    doc.insert(doc.default_layer(), 0, group).unwrap();

    for hidden in ["layer", "visible", "omit"] {
        let path = dir.file(&format!("{hidden}.ai"));
        let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7", "hiddenObjects": hidden})).unwrap();
        let back = vectorcraft_eps::import(&std::fs::read(&path).unwrap()).unwrap().document;
        let mut found = 0;
        back.walk(|n| {
            if n.path_data().is_some()
                && n.appearance.items.iter().any(|i| i.is_fill() && !i.paint().is_none())
                && n.geometric_bounds().is_some_and(|b| b.x0 > 50.0)
            {
                found += 1;
            }
        });
        assert_eq!(found, usize::from(hidden != "omit"), "{hidden}");
        assert_eq!(warnings(&r).iter().any(|w| w == vectorcraft_eps::HIDDEN), hidden == "omit", "{r}");
    }
}

#[test]
fn art_under_transparent_art_stays_in_its_own_layer() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 100})).unwrap();
    s.execute("layer.new", &json!({"name": "Shade"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap();
    s.execute("transparency.set", &json!({"opacity": 50, "blend": "multiply"})).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(layer_names(d), ["Layer 1", "Shade"]);
    // test-lint: allow all-unguarded the names of the two layers are asserted above
    assert!(d.layers.iter().all(|l| l.children().is_some_and(|c| c.len() == 1)), "{:?}", d.layers);
}

/// #2687's file: a circle filled with a radial gradient from white to #1b2a6b, and a square filled
/// with a linear one.
const RADIAL_AND_LINEAR: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="400" height="200" viewBox="0 0 400 200">
  <defs>
    <radialGradient id="r" cx="0.5" cy="0.5" r="0.5"><stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#1b2a6b"/></radialGradient>
    <linearGradient id="l" x1="0" y1="0" x2="1" y2="0"><stop offset="0" stop-color="#ffffff"/><stop offset="1" stop-color="#1b2a6b"/></linearGradient>
  </defs>
  <circle cx="100" cy="100" r="80" fill="url(#r)"/>
  <rect x="220" y="20" width="160" height="160" fill="url(#l)"/>
</svg>"##;

/// A radial gradient is written with its highlight, `0 0 0 0 Bh` at the center (§3.5.5, §3.5.6).
/// #2687's file had none. The linear one has none. Both open again with their type, stops and
/// place.
#[test]
fn a_radial_gradient_is_written_with_its_highlight() {
    let mut s = Session::new();
    let svg = vectorcraft_format::base64_encode(RADIAL_AND_LINEAR.as_bytes());
    s.execute("document.open", &json!({"name": "t_radial.svg", "dataBase64": svg})).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    let text = String::from_utf8(vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    assert!(text.contains("\n%AI5_BeginGradient: (Gradient)\n(Gradient) 1 2 Bd\n[\n"), "{text}");
    assert!(text.contains("\nBb\n0 0 0 0 Bh\n1 (Gradient) 100 100 0 80 1 0 0 1 0 0 Bg\nf\n0 BB\n"), "{text}");
    assert!(text.contains("\nBb\n1 (Gradient 2) 220 180 0 160 1 0 0 1 0 0 Bg\nf\n0 BB\n"), "{text}");
    assert_eq!(text.matches(" Bh\n").count(), 1, "{text}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut found = vec![];
    d.walk(|n| {
        if let vectorcraft_color::Paint::Gradient(g) = n.appearance.fill_paint() {
            found.push(*g);
        }
    });
    let [radial, linear] = found.as_slice() else { panic!("{found:#?}") };
    let navy = vectorcraft_color::Color::rgb(27.0 / 255.0, 42.0 / 255.0, 107.0 / 255.0);
    use vectorcraft_color::GradientKind::{Linear, Radial};
    for (g, kind, start, end) in [(radial, Radial, (100.0, 100.0), (180.0, 100.0)), (linear, Linear, (220.0, 20.0), (380.0, 20.0))] {
        assert_eq!(g.gradient.kind, kind);
        let [a, b] = g.gradient.stops.as_slice() else { panic!("{g:?}") };
        assert_eq!((a.offset, b.offset, a.color), (0.0, 1.0, vectorcraft_color::Color::rgb(1.0, 1.0, 1.0)), "{g:?}");
        assert!(b.color.to_rgb().iter().zip(navy.to_rgb()).all(|(x, y)| (x - y).abs() < 1e-3), "{g:?}");
        let geom = g.geom.unwrap();
        assert!((geom.start.x - start.0).abs() < 1e-3 && (geom.start.y - start.1).abs() < 1e-3, "{geom:?}");
        assert!((geom.end.x - end.0).abs() < 1e-3 && (geom.end.y - end.1).abs() < 1e-3 && geom.focal.is_none(), "{geom:?}");
    }
    // White at the center, #1b2a6b at the edge.
    for ((x, y), want) in [((100.0, 100.0), [255, 255, 255]), ((100.0, 21.0), [27, 42, 107])] {
        let got = colour_at(d, x, y);
        assert!(got.iter().zip(want).all(|(a, b)| a.abs_diff(b) <= 8), "{got:?} at {x}, {y}");
    }
}

/// #2687's radial gradient lists its stops from white at ramp point 0 to #1b2a6b at 100, as
/// §3.5.2's radial definition lists them (10, then 100); the linear one lists them from 100 to 0
/// (§1.4.3). The reference app read the radial gradient's two stops listed from 100 both at ramp
/// point 100 and drew the circle in #1b2a6b (reported on #2807).
#[test]
fn a_radial_gradient_lists_its_stops_from_the_first() {
    let mut s = Session::new();
    let svg = vectorcraft_format::base64_encode(RADIAL_AND_LINEAR.as_bytes());
    s.execute("document.open", &json!({"name": "t_radial.svg", "dataBase64": svg})).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    let text = String::from_utf8(vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    // Each `%_Bs` line of a definition as its RGB color (0-255) and ramp point.
    let listed = |head: &str| -> Vec<([u8; 3], String)> {
        let def = text.split(head).nth(1).and_then(|t| t.split("BD\n").next()).unwrap_or_else(|| panic!("no {head:?} in\n{text}"));
        def.lines()
            .map(|l| {
                let n: Vec<&str> = l.split_whitespace().collect();
                let [_, _, _, _, r, g, b, "2", "50", ramp, "%_Bs"] = n.as_slice() else { panic!("{l}") };
                let c = [r, g, b].map(|v| (v.parse::<f64>().unwrap() * 255.0).round() as u8);
                (c, (*ramp).to_string())
            })
            .collect()
    };
    let (white, navy) = ([255, 255, 255], [27, 42, 107]);
    assert_eq!(listed("(Gradient) 1 2 Bd\n[\n"), [(white, "0".to_string()), (navy, "100".to_string())], "{text}");
    assert_eq!(listed("(Gradient 2) 0 2 Bd\n[\n"), [(navy, "100".to_string()), (white, "0".to_string())], "{text}");
}

/// A `w`×`h` PNG of one colour (`rgba`), 72 ppi.
fn png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(w, h, image::Rgba(rgba))).into();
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
    out
}

/// A red square (10–50 × 10–50) half under a half-transparent black image (30–70 × 10–50), and
/// an opaque blue image (140–160 × 40–60).
fn shadow_over_square() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    for (bytes, at) in [(png(40, 40, [0, 0, 0, 128]), [50, 30]), (png(20, 20, [0, 0, 255, 255]), [150, 50])] {
        let p = json!({"name": "i.png", "dataBase64": vectorcraft_format::base64_encode(&bytes), "at": at});
        s.execute("file.place", &p).unwrap();
    }
    s
}

/// The colour `d` shows at (`x`, `y`), over white.
fn colour_at(d: &vectorcraft_doc::Document, x: f64, y: f64) -> [u8; 3] {
    let px = vectorcraft_render::Renderer::new().render_region(d, craft_geom::Rect::new(x, y, x + 1.0, y + 1.0), 1.0, true).pixels;
    [px[0], px[1], px[2]]
}

fn images(d: &vectorcraft_doc::Document) -> (usize, usize) {
    let (mut all, mut clipped) = (0, 0);
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Group { children, clip: true } = &n.kind {
            clipped += children.iter().filter(|c| matches!(c.kind, vectorcraft_doc::NodeKind::Image(_))).count();
        }
        all += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
    });
    (all, clipped)
}

#[test]
fn a_transparent_image_is_flattened_with_the_art_under_it_which_stays() {
    let mut s = shadow_over_square();
    let before = [colour_at(&s.doc().unwrap().doc, 40.0, 30.0), colour_at(&s.doc().unwrap().doc, 60.0, 30.0)];
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("flattened with the art under them")), "{r}");
    assert!(!warnings(&r).iter().any(|w| w.contains("transparent image pixels are written over white")), "{r}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    // The square is still there, under an opaque image clipped to the transparent one's place;
    // the opaque image stays as it was.
    let mut squares = 0;
    d.walk(|n| squares += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { clipping: false, .. })));
    assert_eq!(squares, 1);
    assert_eq!(images(d), (2, 1));
    let after = [colour_at(d, 40.0, 30.0), colour_at(d, 60.0, 30.0)];
    for (a, b) in before.iter().zip(&after) {
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "{before:?} {after:?}");
    }
    assert_eq!(colour_at(d, 20.0, 30.0), [255, 0, 0], "the square outside the image");
    assert_eq!(colour_at(d, 80.0, 30.0), [255, 255, 255], "nothing beyond the image");
    // Run as a PostScript program (the file's prolog draws it), it prints the same: two images
    // and the square, on a page that is the art's box (10 pt in from the artboard's top left).
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"], "editingData": false})).unwrap();
    let page = &s.doc().unwrap().doc;
    assert_eq!(images(page).0, 2);
    let printed = [colour_at(page, 30.0, 20.0), colour_at(page, 50.0, 20.0)];
    for (a, b) in before.iter().zip(&printed) {
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "{before:?} {printed:?}");
    }
    assert_eq!(colour_at(page, 10.0, 20.0), [255, 0, 0], "the square outside the image");
}

/// A transparent image longer than the renderer draws at its own resolution (32,768 pixels a
/// side) is flattened whole, at a lower resolution.
#[test]
fn a_long_transparent_image_is_flattened_whole() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 4600})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 4600})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    let p = json!({"name": "i.png", "dataBase64": vectorcraft_format::base64_encode(&png(2000, 1600, [0, 0, 0, 128])), "at": [50, 50]});
    s.execute("file.place", &p).unwrap();
    // 10 × 4500 pt: about 600 ppi, so 37,500 pixels long.
    s.execute("object.setBounds", &json!({"x": 10, "y": 10, "width": 10, "height": 4500, "reference": 0})).unwrap();
    let before = [colour_at(&s.doc().unwrap().doc, 15.0, 100.0), colour_at(&s.doc().unwrap().doc, 15.0, 4400.0)];
    assert!(before.iter().all(|c| c[0] < 200), "the image darkens the red: {before:?}");
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("flattened with the art under them")), "{r}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let after = [colour_at(d, 15.0, 100.0), colour_at(d, 15.0, 4400.0)];
    for (a, b) in before.iter().zip(&after) {
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "{before:?} {after:?}");
    }
}

/// A `size`×`size` PNG of a black disk of radius `r` pixels with an anti-aliased edge, clear
/// around it, 72 ppi.
fn disk(size: u32, r: f64) -> Vec<u8> {
    let c = f64::from(size) / 2.0;
    let img = image::RgbaImage::from_fn(size, size, |x, y| {
        let d = (f64::from(x) + 0.5 - c).hypot(f64::from(y) + 0.5 - c);
        image::Rgba([0, 0, 0, ((r + 0.5 - d).clamp(0.0, 1.0) * 255.0).round() as u8])
    });
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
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
    out
}

/// #5264: the clip around a flattened image follows its edge smoothly: a disk's clip is a ring of
/// sloped segments close to the disk's edge, not a staircase of horizontal and vertical steps.
#[test]
fn a_flattened_images_clip_follows_its_edge_smoothly() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 180, "height": 80})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let p = json!({"name": "disk.png", "dataBase64": vectorcraft_format::base64_encode(&disk(64, 25.0)), "at": [100, 50]});
    s.execute("file.place", &p).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    let mut clips = vec![];
    d.walk(|n| {
        if let (vectorcraft_doc::NodeKind::Path { clipping: true, .. }, Some(pd)) = (&n.kind, n.path_data()) {
            clips.push(pd.clone());
        }
    });
    assert_eq!(clips.len(), 1, "{clips:?}");
    let sub = &clips[0].subpaths;
    assert_eq!(sub.len(), 1);
    let pts: Vec<_> = sub[0].anchors.iter().map(|a| a.p).collect();
    assert!(pts.len() >= 16, "{pts:?}");
    // Its centre: the file's page may sit elsewhere than the artboard.
    let n = pts.len() as f64;
    let (cx, cy) = (pts.iter().map(|p| p.x).sum::<f64>() / n, pts.iter().map(|p| p.y).sum::<f64>() / n);
    for p in &pts {
        let r = (p.x - cx).hypot(p.y - cy);
        assert!((24.5..=27.5).contains(&r), "an anchor {r} pt from the centre: {pts:?}");
    }
    let sloped = pts.iter().zip(pts.iter().cycle().skip(1)).filter(|(a, b)| (a.x - b.x).abs() > 0.1 && (a.y - b.y).abs() > 0.1).count();
    assert!(sloped * 2 >= pts.len(), "{sloped} of {} segments are sloped: {pts:?}", pts.len());
}

/// How many of reply `r`'s warnings say that an image couldn't be decoded, as raster exports do.
fn undecoded_notes(r: &Value) -> usize {
    warnings(r).iter().filter(|w| *w == "an image couldn't be decoded and is missing from the picture").count()
}

#[test]
fn a_flattened_image_that_cant_be_decoded_is_noted_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("artboard.new", &json!({"x": 0, "y": 0, "width": 200, "height": 100, "name": "B"})).unwrap();
    let cut = place_undecodable_png(&mut s);
    s.execute("transparency.set", &json!({"ids": [cut.0], "opacity": 50})).unwrap();
    // Both artboards flatten it.
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
    assert!(warnings(&r).iter().any(|w| w.contains("flattened with the art under them")), "{r}");
    assert_eq!(undecoded_notes(&r), 1, "{r}");
}

/// Images that can't be decoded and are written as they are get the same note as one that is
/// flattened. All of them give one note, and the note names no image's key.
#[test]
fn images_written_or_flattened_that_cant_be_decoded_are_noted_once() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    place_undecodable_png(&mut s);
    place_undecodable_png_sized(&mut s, 48, 24);
    let keys: Vec<String> = s.doc().unwrap().doc.images.keys().cloned().collect();
    assert_eq!(keys.len(), 2);
    let decode_notes = |r: &Value| warnings(r).iter().filter(|w| w.contains("decoded")).count();
    let named = |r: &Value| warnings(r).iter().any(|w| keys.iter().any(|k| w.contains(k.as_str())));
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    assert_eq!((undecoded_notes(&r), decode_notes(&r), named(&r)), (1, 1, false), "{r}");
    // A third image, at 50% opacity, is flattened. The engine's note and the writer's note come out
    // as one warning.
    let cut = place_undecodable_png_sized(&mut s, 32, 16);
    s.execute("transparency.set", &json!({"ids": [cut.0], "opacity": 50})).unwrap();
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("flattened with the art under them")), "{r}");
    assert_eq!((undecoded_notes(&r), decode_notes(&r), named(&r)), (1, 1, false), "{r}");
}

#[test]
fn an_image_that_cant_be_decoded_with_an_expanded_effect_is_noted() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    let cut = place_undecodable_png(&mut s);
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}, "ids": [cut.0]})).unwrap();
    // Left out rather than flattened: only expanding the blur draws it.
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "omit"})).unwrap();
    assert_eq!(undecoded_notes(&r), 1, "{r}");
}

#[test]
fn a_stroke_too_complex_to_expand_is_noted() {
    use crate::cmd::effectcmd::{STROKES_LEFT, tests::path_with_a_missing_brush};

    let (mut s, id) = path_with_a_missing_brush();
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "cropMarks", "params": {}})).unwrap();

    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();

    assert!(warnings(&r).iter().any(|w| w == STROKES_LEFT), "{r}");
}

#[test]
fn images_that_decode_give_no_decode_note() {
    let mut s = shadow_over_square();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "params": {"radius": 3}})).unwrap(); // the blue image
    for mode in ["flatten", "omit"] {
        let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": mode})).unwrap();
        assert!(warnings(&r).iter().any(|w| w.contains("transparent images")), "{r}");
        assert_eq!(undecoded_notes(&r), 0, "{r}");
    }
}

#[test]
fn transparent_images_can_be_left_out_and_opacity_makes_one_transparent() {
    let mut s = shadow_over_square();
    s.execute("transparency.set", &json!({"opacity": 50})).unwrap(); // the blue image
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "omit"})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("left out")), "{r}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let d = &s.doc().unwrap().doc;
    assert_eq!(images(d), (0, 0));
    assert_eq!(colour_at(d, 40.0, 30.0), [255, 0, 0]);
    assert!(s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "blur"})).is_err());
    let v = s.execute("file.formatOptions", &json!({"format": "ai"})).unwrap();
    assert_eq!(v["options"]["transparentImages"]["value"], "flatten", "{v}");
}

/// A red square (10–50 × 10–50) half under a 4 × 2 black-and-white image (30–70 × 10–30) that the
/// spot color `Ink` colorizes. Returns the session and the image's pixels.
fn colorized_bitmap_over_square() -> (Session, Vec<u8>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 100, "m": 0, "y": 0, "k": 0}, "spot": true})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 40, "height": 40})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let gray = vec![0, 255, 0, 255, 255, 0, 255, 0];
    let mut bytes = vec![];
    {
        let __dyn: image::DynamicImage = (image::GrayImage::from_raw(4, 2, gray.clone()).unwrap()).into();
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
            .map(|__b| bytes.extend_from_slice(&__b))
    }
    .unwrap();
    let p = json!({"name": "b.png", "dataBase64": vectorcraft_format::base64_encode(&bytes), "rect": [30, 10, 40, 20]});
    s.execute("file.place", &p).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    (s, gray)
}

/// An image's pixels' coverage and its colorize paint.
type Colorized = (Option<(u32, u32, Vec<u8>)>, Option<vectorcraft_color::Paint>);

/// The colorized image of each image node of `d`, with its pixels' coverage.
fn colorized(d: &vectorcraft_doc::Document) -> Vec<Colorized> {
    let mut out = vec![];
    d.walk(|n| {
        if let vectorcraft_doc::NodeKind::Image(im) = &n.kind {
            out.push((d.image_blob(im).and_then(vectorcraft_doc::ImageBlob::coverage), n.extras().colorize.as_deref().cloned()));
        }
    });
    out
}

/// A colorized image of black and white pixels is neither flattened nor left out: it is written as
/// a 1-bit image mask in its color, with either setting of `transparentImages`, and opens again
/// colorized with that color, its white pixels clear over the square, and the square as it was.
#[test]
fn a_colorized_black_and_white_image_is_written_as_an_image_mask() {
    let (mut s, gray) = colorized_bitmap_over_square();
    let before = colorized(&s.doc().unwrap().doc);
    let want: Vec<u8> = gray.iter().map(|v| 255 - v).collect();
    assert!(matches!(before.as_slice(), [(Some((4, 2, c)), Some(_))] if *c == want), "{before:?}");
    for mode in ["flatten", "omit"] {
        let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": mode})).unwrap();
        assert!(!warnings(&r).iter().any(|w| w.contains("transparent images") || w.contains("flattened")), "{mode}: {r}");
        let mut t = Session::new();
        t.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
        let d = &t.doc().unwrap().doc;
        let after = colorized(d);
        assert_eq!(after.len(), 1, "{mode}: {after:?}");
        assert_eq!(after[0].0, before[0].0, "{mode}");
        let (Some(a), Some(b)) = (&after[0].1, &before[0].1) else { panic!("{mode}: {after:?}") };
        let rgb = |p: &vectorcraft_color::Paint| p.color().map(|c| c.to_rgb()).unwrap();
        assert!(rgb(a).iter().zip(rgb(b)).all(|(x, y)| (x - y).abs() < 0.01), "{mode}: {a:?} {b:?}");
        assert_eq!(images(d), (1, 0), "{mode}");
        // The first row draws as before: black (the color) and white (clear) over the square, then
        // black and white (clear) over the page.
        let src = &s.doc().unwrap().doc;
        for x in [35.0, 45.0, 55.0, 65.0] {
            let (now, was) = (colour_at(d, x, 15.0), colour_at(src, x, 15.0));
            assert!(now.iter().zip(was).all(|(a, b)| a.abs_diff(b) <= 3), "{mode} at {x}: {now:?} {was:?}");
        }
        assert_ne!(colour_at(src, 35.0, 15.0), colour_at(src, 45.0, 15.0), "{mode}");
        assert_ne!(colour_at(src, 55.0, 15.0), colour_at(src, 65.0, 15.0), "{mode}");
    }
}

/// A colorized image of black and clear pixels is written as an image mask too, its clear pixels
/// clear, instead of being flattened or left out for its see-through pixels.
#[test]
fn a_colorized_image_of_black_and_clear_pixels_is_written_as_an_image_mask() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 100})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": {"c": 100, "m": 0, "y": 0, "k": 0}, "spot": true})).unwrap();
    let mut bytes = vec![];
    {
        let __dyn: image::DynamicImage = (image::GrayAlphaImage::from_raw(2, 1, vec![0, 255, 0, 0]).unwrap()).into();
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
            .map(|__b| bytes.extend_from_slice(&__b))
    }
    .unwrap();
    let p = json!({"name": "c.png", "dataBase64": vectorcraft_format::base64_encode(&bytes), "rect": [30, 10, 20, 10]});
    s.execute("file.place", &p).unwrap();
    s.execute("paint.setFill", &json!({"swatch": "Ink"})).unwrap();
    let before = colorized(&s.doc().unwrap().doc);
    assert!(matches!(before.as_slice(), [(Some((2, 1, c)), Some(_))] if *c == [255, 0]), "{before:?}");
    for mode in ["flatten", "omit"] {
        let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": mode})).unwrap();
        assert!(!warnings(&r).iter().any(|w| w.contains("transparent images") || w.contains("flattened")), "{mode}: {r}");
        let mut t = Session::new();
        t.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
        let after = colorized(&t.doc().unwrap().doc);
        assert_eq!(after.len(), 1, "{mode}: {after:?}");
        assert_eq!(after[0].0, before[0].0, "{mode}");
        assert!(after[0].1.is_some(), "{mode}: {after:?}");
    }
}

/// #2692's file, an image clipped to a circle inside a circle's stroke, and #2830's, an image with
/// see-through pixels (which the save flattens into an image inside a clipping group), each with
/// an orange square on the next layer.
const CLIPPED_IMAGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200" viewBox="0 0 400 200">
  <defs><clipPath id="c1"><circle cx="100" cy="100" r="70"/></clipPath></defs>
  <g id="clipped-image">
    <circle cx="100" cy="100" r="78" fill="none" stroke="#777777" stroke-width="4"/>
    <g clip-path="url(#c1)"><image x="20" y="20" width="160" height="160" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAIAAACQkWg2AAAAGklEQVR42mPMy8tjIAWwcHBwjGoY1TBMNQAAdtYC8NwTJdoAAAAASUVORK5CYII="/></g>
  </g>
  <g id="above"><rect x="220" y="20" width="160" height="160" fill="#f7941d"/></g>
</svg>"##;
const SEE_THROUGH_IMAGE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="400" height="200" viewBox="0 0 400 200">
  <g id="alpha-image">
    <image x="20" y="20" width="160" height="160" xlink:href="data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAABAAAAAQCAYAAAAf8/9hAAAAeElEQVR42mNgoBAwoguUlZX9x6ehq6uLEacBdXV1/4mxtampiRHDgLa2tv+kOL2qqooRbkBfX99/cvxfVFTEyMLAwMDAwcFBdiCOGjAYDIAnpHPnzpGUFoyMjBgxkvK1a9eIMkRLS4sRZ2a6d+8eXkOUlJQYGagJAOoJHMzSF7FXAAAAAElFTkSuQmCC"/>
  </g>
  <g id="above"><rect x="220" y="20" width="160" height="160" fill="#f7941d"/></g>
</svg>"##;

/// #2692 and #2830: the image inside a clipping group, clipped in the file or flattened by the
/// save, is written as the version 7 specification shows one (§8.1, §8.4): the matrix with a space
/// inside each bracket and the samples on comment lines of 60 hex digits, between `W n` and `Q`.
/// A line `F`, which the specification's examples do not show, follows `%AI5_EndRaster`. The next
/// layer follows with the square's exact lines, and the file opens again with both layers, the
/// clipping group, the image, the square and, besides the clipping path, only the paths the SVG
/// holds.
#[test]
fn a_clipped_or_flattened_image_is_written_as_the_specification_shows_it() {
    for (svg, layer, paths) in [(CLIPPED_IMAGE, "clipped-image", 2), (SEE_THROUGH_IMAGE, "alpha-image", 1)] {
        let mut s = Session::new();
        s.execute("document.open", &json!({"name": "t.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
        let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7"})).unwrap();
        let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        let xi: Vec<usize> = (0..lines.len()).filter(|i| lines[*i].ends_with(" XI")).collect();
        assert_eq!(xi.len(), 1, "{text}");
        let at = xi[0];
        assert_eq!(lines[at - 2..at], ["%AI5_File:", "%AI5_BeginRaster"], "{layer}");
        assert!(lines[at].starts_with("[ ") && lines[at].contains(" ] 0 0 "), "{}", lines[at]);
        let end = at + lines[at..].iter().position(|l| *l == "%AI5_EndRaster").unwrap();
        let (last, full) = lines[at + 1..end].split_last().unwrap();
        assert!(!full.is_empty(), "{layer}");
        assert!(full.iter().all(|l| l.len() == 61) && (2..=61).contains(&last.len()), "{layer}");
        assert_eq!(lines[end + 1], "F", "{layer}");
        assert!(text.contains("\nW\nn\n%AI5_File:\n") && text.contains("\n%AI5_EndRaster\nF\nQ\nLB\n%AI5_EndLayer--\n"), "{text}");
        let square = "%AI5_BeginLayer\n1 1 1 1 0 0 1 255 79 79 Lb\n(above) Ln\n0 A\n0.9686 0.5804 0.1137 Xa\n0 O\n0 XR\n\
                      220 180 m\n380 180 L\n380 20 L\n220 20 L\n220 180 L\nf\nLB\n%AI5_EndLayer--\n%%PageTrailer\n";
        assert!(text.contains(square), "{text}");
        s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
        let d = &s.doc().unwrap().doc;
        assert_eq!(layer_names(d), [layer, "above"]);
        assert_eq!(images(d), (1, 1), "{layer}");
        let mut drawn = 0;
        d.walk(|n| drawn += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Path { clipping: false, .. })));
        assert_eq!(drawn, paths, "{layer}");
        assert_eq!(colour_at(d, 300.0, 100.0), [247, 148, 29], "{layer}");
        assert_ne!(colour_at(d, 100.0, 100.0), [255, 255, 255], "{layer}");
    }
}

#[test]
fn a_range_saves_those_artboards_and_save_writes_them_again() {
    let dir = Folder::new("ai7-range");
    let mut s = three_boards();
    let path = dir.file("Poster.ai");
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7", "range": "1, 3"})).unwrap();
    let files: Vec<&str> = r["files"].as_array().unwrap().iter().map(|f| f.as_str().unwrap()).collect();
    assert_eq!(files, [dir.file("Poster-A.ai"), dir.file("Poster-C.ai")], "{r}");
    // One artboard: the file itself. An empty range: every artboard.
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7", "range": "2"})).unwrap();
    assert!(r["files"].is_null(), "{r}");
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7", "range": ""})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(3), "{r}");
    // Save keeps the range it was saved with.
    s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7", "range": "1-2"})).unwrap();
    let r = s.execute("document.save", &json!({})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
}

/// The message of a refused command's error.
fn refusal(s: &mut Session, cmd: &str, p: &Value) -> String {
    match s.execute(cmd, p) {
        Err(EngineError::BadParams { cmd: c, msg }) if c == cmd => msg,
        other => panic!("{cmd} {p}: {:?}", other.map(|r| r["files"].as_array().map(Vec::len))),
    }
}

#[test]
fn an_artboard_the_document_does_not_have_is_refused_as_an_export_refuses_it() {
    let dir = Folder::new("ai7-no-artboard");
    let mut s = three_boards();
    let path = dir.file("Poster.ai");
    for pick in [json!({"artboards": [5]}), json!({"artboards": [0, 3]}), json!({"artboard": 3}), json!({"range": "4"})] {
        let mut p = json!({"format": "ai", "aiVersion": "7"});
        p.as_object_mut().unwrap().extend(pick.as_object().unwrap().clone());
        let export = refusal(&mut s, "document.export", &p);
        assert!(export.starts_with("no artboard") || export.starts_with("range `4`"), "{p}: {export}");
        assert_eq!(refusal(&mut s, "file.saveCopy", &p), export, "{p}");
        p["path"] = json!(path);
        assert_eq!(refusal(&mut s, "file.saveAs", &p), export, "{p}");
        assert_eq!(refusal(&mut s, "document.save", &p), export, "{p}");
    }
    // A `range` that isn't text is refused as an export refuses it.
    let p = json!({"format": "ai", "aiVersion": "7", "range": 42});
    assert_eq!(refusal(&mut s, "file.saveCopy", &p), refusal(&mut s, "document.export", &p));
    assert_eq!(std::fs::read_dir(&dir.0).unwrap().count(), 0, "nothing is written");
    // An artboard the document has is saved with the artboards of the range: every one.
    let r = s.execute("file.saveAs", &json!({"path": path, "format": "ai", "aiVersion": "7", "artboards": [2]})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(3), "{r}");
    // Once that artboard is deleted, Save is not refused for it.
    s.execute("artboard.delete", &json!({"index": 2})).unwrap();
    let r = s.execute("document.save", &json!({})).unwrap();
    assert_eq!(r["files"].as_array().map(Vec::len), Some(2), "{r}");
}

/// A 32×32 PNG checkerboard of 16-pixel squares: `a` top left and bottom right, `b` elsewhere.
fn checker(a: [u8; 4], b: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_fn(32, 32, |x, y| image::Rgba(if (x < 16) == (y < 16) { a } else { b }));
    let mut out = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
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
    out
}

/// A blue square (40–168) under a square at `opacity` filled with a pattern whose 32 pt tile is the
/// image `tile`, grouped.
fn pattern_over_blue(tile: &[u8], opacity: f32) -> Session {
    let href = format!("data:image/png;base64,{}", vectorcraft_format::base64_encode(tile));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200" viewBox="0 0 200 200"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="32" height="32"><image width="32" height="32" xlink:href="{href}"/></pattern></defs><g><rect x="40" y="40" width="128" height="128" fill="#0000ff"/><rect x="40" y="40" width="128" height="128" fill="url(#p)" opacity="{opacity}"/></g></svg>"##
    );
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "p.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    s
}

/// A pattern of opaque grayscale pixels whose black squares draw red and white squares leave the blue background visible.
fn colorized_pattern_over_blue() -> Session {
    fn colorize_image(n: &mut vectorcraft_doc::Node) -> bool {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)) {
            n.extras_mut().colorize = Some(Box::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb8(255, 0, 0))));
            return true;
        }
        n.children_mut().is_some_and(|children| children.iter_mut().any(|child| colorize_image(std::sync::Arc::make_mut(child))))
    }

    let tile = image::GrayImage::from_fn(32, 32, |x, y| image::Luma([if (x < 16) == (y < 16) { 0 } else { 255 }]));
    let mut bytes = vec![];
    {
        let __dyn: image::DynamicImage = tile.into();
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
            .map(|__b| bytes.extend_from_slice(&__b))
    }
    .unwrap();
    let mut s = pattern_over_blue(&bytes, 1.0);
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    assert!(d.patterns[0].art.iter_mut().any(|art| colorize_image(std::sync::Arc::make_mut(art))));
    s
}

#[test]
fn a_colorized_grayscale_image_pattern_fill_is_expanded() {
    let mut s = colorized_pattern_over_blue();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let keys = crate::cmd::flatten::see_through_images(d);
    assert!(keys.is_empty());
    let layer = d.layers[0].id;
    assert_eq!(crate::cmd::expand::expand_transparent_image_patterns(d, layer, &keys, &|_, _| true).unwrap(), 1);
    let mut patterns = 0;
    let mut tile_images = 0;
    d.walk(|n| {
        patterns += n
            .appearance
            .items
            .iter()
            .filter(
                |i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(f) if matches!(f.paint, vectorcraft_color::Paint::Pattern { .. })),
            )
            .count();
        tile_images += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
    });
    assert_eq!(patterns, 0);
    assert!(tile_images > 0);
}

#[test]
fn colorized_grayscale_image_pattern_keeps_its_colors_in_legacy_ai() {
    let mut s = colorized_pattern_over_blue();
    let points = [(72.0, 72.0), (88.0, 72.0), (136.0, 152.0), (152.0, 152.0)];
    let before: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
    assert_eq!(before[0], [255, 0, 0], "{before:?}");
    assert_eq!(before[1], [0, 0, 255], "{before:?}");
    let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "flatten"})).unwrap();
    let saved_warnings = warnings(&r);
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let after: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
    for (a, b) in before.iter().zip(&after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "before {before:?} after {after:?}");
    }
    // The tile's pixels are black or white: its images are written as image masks, not flattened.
    assert!(!saved_warnings.iter().any(|w| w.contains("flattened with the art under them")), "{saved_warnings:?}");
}

/// #3666: a pattern fill whose tile is an image, under opacity, is flattened with the art under it
/// like a transparent image, instead of being written opaque over white.
#[test]
fn a_transparent_image_pattern_is_flattened_with_the_art_under_it() {
    for (tile, what) in
        [(checker([0, 200, 0, 255], [255, 230, 0, 255]), "opaque tile"), (checker([0, 200, 0, 255], [255, 255, 255, 0]), "see-through tile")]
    {
        let mut s = pattern_over_blue(&tile, 0.6);
        let points = [(72.0, 72.0), (88.0, 72.0), (136.0, 152.0), (152.0, 152.0)];
        let before: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
        let p = json!({"format": "ai", "aiVersion": "7", "transparentImages": "flatten", "hiddenObjects": "layer"});
        let r = s.execute("file.saveCopy", &p).unwrap();
        assert!(warnings(&r).iter().any(|w| w.contains("flattened with the art under them")), "{what}: {:?}", warnings(&r));
        let r = s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
        assert!(!r.to_string().contains("left out"), "{what}: {:?}", warnings(&r));
        let d = &s.doc().unwrap().doc;
        let after: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(d, x, y)).collect();
        for (a, b) in before.iter().zip(&after) {
            assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "{what}: before {before:?} after {after:?}");
        }
    }
}

/// #3666: an opaque pattern fill whose tile is an opaque image is still written as its tiles by the
/// writer, not flattened.
#[test]
fn an_opaque_image_pattern_is_written_as_its_tiles() {
    let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 230, 0, 255]), 1.0);
    let points = [(72.0, 72.0), (88.0, 72.0), (136.0, 152.0), (152.0, 152.0)];
    let before: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
    let p = json!({"format": "ai", "aiVersion": "7", "transparentImages": "flatten", "hiddenObjects": "layer"});
    let r = s.execute("file.saveCopy", &p).unwrap();
    let w = warnings(&r);
    assert!(w.iter().any(|w| w.contains("pattern fills are written as their tiles")), "{w:?}");
    assert!(!w.iter().any(|w| w.contains("flattened with the art under them")), "{w:?}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let after: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
    for (a, b) in before.iter().zip(&after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "before {before:?} after {after:?}");
    }
}

/// A square (40–168) with two pattern fills of 32 pt image tiles: a red and blue checkerboard,
/// with a green checkerboard with see-through squares over it.
fn two_pattern_fills() -> Session {
    let see_through = vectorcraft_format::base64_encode(&checker([0, 200, 0, 255], [255, 255, 255, 0]));
    let opaque = vectorcraft_format::base64_encode(&checker([200, 0, 0, 255], [0, 0, 200, 255]));
    let svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="200" height="200" viewBox="0 0 200 200"><defs><pattern id="p" patternUnits="userSpaceOnUse" width="32" height="32"><image width="32" height="32" xlink:href="data:image/png;base64,{see_through}"/></pattern><pattern id="q" patternUnits="userSpaceOnUse" width="32" height="32"><image width="32" height="32" xlink:href="data:image/png;base64,{opaque}"/></pattern></defs><rect x="40" y="40" width="128" height="128" fill="url(#q)"/><rect x="40" y="40" width="128" height="128" fill="url(#p)"/></svg>"##
    );
    let mut s = Session::new();
    s.execute("document.open", &json!({"name": "p.svg", "dataBase64": vectorcraft_format::base64_encode(svg.as_bytes())})).unwrap();
    // Move the opaque pattern fill under the see-through one, on the second rectangle.
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let ids: Vec<NodeId> = d.layers[0].children().unwrap().iter().map(|n| n.id).collect();
    let under = d.node(ids[0]).unwrap().appearance.items.clone();
    assert!(!under.is_empty());
    let n = d.node_mut(ids[1]).unwrap();
    let mut items = under;
    items.append(&mut n.appearance.items);
    n.appearance.items = items;
    let _ = d.remove(ids[0]);
    s
}

/// #3666: on a shape with two pattern fills, only the one that paints a transparent image is
/// flattened; the opaque image pattern under it is still written as its tiles.
#[test]
fn only_the_transparent_image_pattern_fill_of_a_shape_is_flattened() {
    let mut s = two_pattern_fills();
    let points = [(72.0, 72.0), (88.0, 72.0), (136.0, 152.0), (152.0, 152.0)];
    let before: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
    assert_eq!(before[1], [0, 0, 200], "{before:?}");
    let p = json!({"format": "ai", "aiVersion": "7", "transparentImages": "flatten", "hiddenObjects": "layer"});
    let r = s.execute("file.saveCopy", &p).unwrap();
    let w = warnings(&r);
    assert!(w.iter().any(|w| w.contains("flattened with the art under them")), "{w:?}");
    assert!(w.iter().any(|w| w.contains("pattern fills are written as their tiles")), "{w:?}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    let after: Vec<[u8; 3]> = points.iter().map(|&(x, y)| colour_at(&s.doc().unwrap().doc, x, y)).collect();
    for (a, b) in before.iter().zip(&after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(*b) <= 3), "before {before:?} after {after:?}");
    }
}

/// #3666: with `omit`, a pattern fill whose tile image is see-through is not expanded, so its tiles
/// aren't left out: the writer still draws them.
#[test]
fn omit_keeps_a_transparent_image_pattern() {
    let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
    let p = json!({"format": "ai", "aiVersion": "7", "transparentImages": "omit", "hiddenObjects": "layer"});
    let r = s.execute("file.saveCopy", &p).unwrap();
    let w = warnings(&r);
    assert!(w.iter().any(|w| w.contains("pattern fills are written as their tiles")), "{w:?}");
    assert!(!w.iter().any(|w| w.contains("are left out")), "{w:?}");
    s.execute("document.open", &json!({"name": "t.ai", "dataBase64": r["dataBase64"]})).unwrap();
    assert!(images(&s.doc().unwrap().doc).0 > 0);
}

/// #3666: expanding the transparent image patterns of a shape with two pattern fills expands only
/// the fill that paints a transparent image; the opaque image pattern stays a pattern fill.
#[test]
fn only_the_transparent_pattern_fill_of_a_leaf_is_expanded() {
    let mut s = two_pattern_fills();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let keys = crate::cmd::flatten::see_through_images(d);
    let layer = d.layers[0].id;
    assert_eq!(crate::cmd::expand::expand_transparent_image_patterns(d, layer, &keys, &|_, _| true).unwrap(), 1);
    let mut patterns = vec![];
    let mut images = 0;
    d.walk(|n| {
        for i in &n.appearance.items {
            if let vectorcraft_doc::appearance::AppearanceItem::Fill(f) = i
                && let vectorcraft_color::Paint::Pattern { pattern, .. } = &f.paint
            {
                patterns.push(pattern.clone());
            }
        }
        images += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Image(_)));
    });
    assert_eq!(patterns.len(), 1, "{patterns:?}");
    assert!(images > 0);
}

/// A pattern fill whose expanded art would hold more objects than the budget stays a pattern fill:
/// the 32 pt tiles over the 128 pt square are 25 copies of the tile art's 3 objects, which are not
/// made with a smaller budget, and the clip group around them counts too.
#[test]
fn a_transparent_image_pattern_past_the_budget_stays() {
    let expand = |budget: usize| {
        let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
        assert_eq!(s.doc().unwrap().doc.patterns[0].art.iter().map(|a| a.count_with_masks()).sum::<usize>(), 3);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let keys = crate::cmd::flatten::see_through_images(d);
        let layer = d.layers[0].id;
        let before = d.layers[0].count_with_masks();
        let n = crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &keys, &|_, _| true, budget).unwrap();
        // The objects the expansion made, with the square it replaced.
        (n, images(d).0, d.layers[0].count_with_masks() + 1 - before)
    };
    let (n, tiles, made) = expand(usize::MAX);
    assert_eq!((n, tiles), (1, 25));
    assert!(made > 75, "{made}");
    assert_eq!(expand(made), (1, 25, made));
    assert_eq!(expand(made - 1).0, 0);
    assert_eq!(expand(74).0, 0);
}

/// On a shape with two transparent image pattern fills, both expand with a budget their tiles and
/// the group around them fit, and one expands with one object less.
#[test]
fn two_transparent_image_pattern_fills_expand_within_the_budget() {
    let expand = |budget: usize| {
        let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let mut square = None;
        d.walk(|n| {
            if n.appearance.items.iter().any(
                |i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(f) if matches!(f.paint, vectorcraft_color::Paint::Pattern { .. })),
            ) {
                square = Some(n.id);
            }
        });
        let n = d.node_mut(square.unwrap()).unwrap();
        assert_eq!(n.appearance.items.len(), 1);
        let fill = n.appearance.items[0].clone();
        n.appearance.items.push(fill);
        let keys = crate::cmd::flatten::see_through_images(d);
        let layer = d.layers[0].id;
        let before = d.layers[0].count_with_masks();
        let n = crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &keys, &|_, _| true, budget).unwrap();
        (n, images(d).0, d.layers[0].count_with_masks() + 1 - before)
    };
    let (n, tiles, made) = expand(usize::MAX);
    assert_eq!((n, tiles), (1, 50));
    assert_eq!(expand(made), (1, 50, made));
    assert_eq!(expand(made - 1).1, 25);
}

#[test]
fn pdf13_flattens_see_through_pattern_tile_images() {
    let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
    let before = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    let r = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let page = vectorcraft_pdf::import(&bytes).unwrap();
    let after = [colour_at(&page, 72.0, 72.0), colour_at(&page, 88.0, 72.0)];
    for (a, b) in before.iter().zip(after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?} after {after:?}");
    }
}

#[test]
fn pdf13_flattens_colorized_pattern_tile_images() {
    let mut s = colorized_pattern_over_blue();
    let before = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    let r = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let page = vectorcraft_pdf::import(&bytes).unwrap();
    let after = [colour_at(&page, 72.0, 72.0), colour_at(&page, 88.0, 72.0)];
    for (a, b) in before.iter().zip(after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?} after {after:?}");
    }
}

#[test]
fn eps_level3_writes_see_through_pattern_tile_images() {
    let mut s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 255, 255, 0]), 1.0);
    let before = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    let r = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": true, "level": 3})).unwrap();
    s.execute("document.open", &json!({"name": "p.eps", "dataBase64": r["dataBase64"], "editingData": false})).unwrap();
    let page = &s.doc().unwrap().doc;
    let after = [colour_at(page, 72.0, 72.0), colour_at(page, 88.0, 72.0)];
    for (a, b) in before.iter().zip(after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?} after {after:?}");
    }
}

#[test]
fn eps_writes_colorized_pattern_tile_images_in_their_colors() {
    let mut s = colorized_pattern_over_blue();
    let before = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    let r = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": true, "level": 3})).unwrap();
    s.execute("document.open", &json!({"name": "p.eps", "dataBase64": r["dataBase64"], "editingData": false})).unwrap();
    let after = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    for (a, b) in before.iter().zip(after) {
        // test-lint: allow all-unguarded `colour_at` gives a `[u8; 3]`, never empty
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?} after {after:?}");
    }
}

#[test]
fn flattening_that_keeps_colorize_leaves_colorized_pattern_tile_images_alone() {
    let s = colorized_pattern_over_blue();
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some());
    let o = crate::cmd::FlattenOptions { keeps_colorize: true, ..Default::default() };
    assert!(crate::cmd::flatten::flatten_document(d, &o).unwrap().is_none(), "the pattern isn't expanded for a colorize paint alone");
}

/// A colorized grayscale tile image that fades out stays in its pattern too: EPS writes it in its
/// ink. Without the color it is expanded.
#[test]
fn flattening_over_white_leaves_fading_colorized_pattern_tile_images_alone() {
    let layout = craft_image_codecs::ChannelLayout::GrayA;
    let half = craft_image_codecs::Image::from_raw(32, 32, layout, craft_image_codecs::SampleType::U8, [0, 128].repeat(32 * 32)).unwrap();
    let half = craft_image_codecs::encode(&half, craft_image_codecs::Format::Png, &Default::default()).unwrap();
    for (mut s, expands) in [(colorized_pattern_over_blue(), false), (pattern_over_blue(&half, 1.0), true)] {
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        d.images.values_mut().for_each(|b| *b = vectorcraft_doc::ImageBlob::png(half.clone()));
        let over_white = Some(crate::cmd::flatten::OverWhite::of(d, true).unwrap());
        let o = crate::cmd::FlattenOptions { keeps_colorize: true, over_white, ..Default::default() };
        assert_eq!(crate::cmd::flatten::has_transparent_tile_images(d, &o), expands);
    }
}

/// EPS export expands pattern tile images once: flattening the expanded
/// document leaves the patterns the expansion kept, past its object limit, as they are.
#[test]
fn flattening_an_expanded_document_does_not_expand_patterns_again() {
    let s = colorized_pattern_over_blue();
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_expanded(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
}

#[test]
fn eps_flattens_colorized_image_in_a_see_through_pattern_tile_group_and_warns() {
    let mut s = colorized_pattern_over_blue();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let id = d.alloc_id();
    let art = std::mem::take(&mut d.patterns[0].art);
    let mut group = vectorcraft_doc::Node::group(id, art);
    group.opacity = 0.5;
    d.patterns[0].art.push(std::sync::Arc::new(group));
    let before = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    let r = s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": true, "level": 3})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("transparency is flattened")), "{:?}", warnings(&r));
    s.execute("document.open", &json!({"name": "p.eps", "dataBase64": r["dataBase64"], "editingData": false})).unwrap();
    let after = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    for (a, b) in before.iter().zip(after) {
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?} after {after:?}");
    }
}

#[test]
fn postscript_print_warns_for_colorized_pattern_tile_image() {
    let mut s = colorized_pattern_over_blue();
    let r = s.execute("file.print", &json!({"format": "postscript"})).unwrap();
    assert!(warnings(&r).iter().any(|w| w.contains("transparency is flattened")), "{:?}", warnings(&r));
}

#[test]
fn eps_pattern_does_not_flatten_a_separate_see_through_image() {
    let mut output = vec![];
    for tile in [checker([0, 200, 0, 255], [255, 230, 0, 255]), checker([0, 200, 0, 255], [255, 255, 255, 0])] {
        let mut s = pattern_over_blue(&tile, 1.0);
        s.execute("shape.rectangle", &json!({"x": 8, "y": 8, "width": 24, "height": 24})).unwrap();
        s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
        let p = json!({"name": "i.png", "dataBase64": vectorcraft_format::base64_encode(&png(20, 20, [0, 0, 0, 128])), "at": [20, 20]});
        s.execute("file.place", &p).unwrap();
        let r =
            s.execute("document.exportEps", &json!({"previewFormat": "none", "useArtboards": true, "level": 3, "flattenerPreset": "high"})).unwrap();
        let image_warning = warnings(&r).iter().any(|w| w.contains("partly transparent"));
        s.execute("document.open", &json!({"name": "p.eps", "dataBase64": r["dataBase64"], "editingData": false})).unwrap();
        output.push((colour_at(&s.doc().unwrap().doc, 20.0, 20.0), image_warning));
    }
    assert_eq!(output[0], output[1], "EPS layer image changed when a see-through pattern tile was present: {output:?}");
}

#[test]
fn opaque_pattern_tile_images_do_not_change_during_export_flattening() {
    let s = pattern_over_blue(&checker([0, 200, 0, 255], [255, 230, 0, 255]), 1.0);
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
    let o = crate::cmd::FlattenOptions { no_transparency: Some(crate::cmd::flatten::see_through_images(d)), ..Default::default() };
    assert!(crate::cmd::flatten::flatten_document(d, &o).unwrap().is_none());
}

/// The id of the square [`pattern_over_blue`] fills with its pattern.
fn pattern_square(s: &Session) -> vectorcraft_doc::NodeId {
    let mut id = None;
    s.doc().unwrap().doc.walk(|n| {
        if n.appearance.items.iter().any(|i| matches!(i.paint(), vectorcraft_color::Paint::Pattern { .. })) {
            id = Some(n.id);
        }
    });
    id.unwrap()
}

/// PDF 1.3 draws `s` as the canvas draws it at two points of the pattern square.
fn assert_pdf13_draws_pattern_square_as_canvas(s: &mut Session) {
    let before = [colour_at(&s.doc().unwrap().doc, 72.0, 72.0), colour_at(&s.doc().unwrap().doc, 88.0, 72.0)];
    let r = s.execute("document.exportPdf", &json!({"compatibility": "1.3"})).unwrap();
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    let page = vectorcraft_pdf::import(&bytes).unwrap();
    let after = [colour_at(&page, 72.0, 72.0), colour_at(&page, 88.0, 72.0)];
    for (a, b) in before.iter().zip(after) {
        assert!(a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 4), "before {before:?} after {after:?}");
    }
}

#[test]
fn pdf13_flattens_colorized_pattern_tile_images_in_a_repeat() {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    s.execute("object.repeat.grid", &json!({"ids": [square.0]})).unwrap();
    assert!(s.doc().unwrap().doc.layers[0].count() > 3);
    let d = &s.doc().unwrap().doc;
    let mut repeats = 0;
    d.walk(|n| repeats += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Repeat(_))));
    assert_eq!(repeats, 1);
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_some());
    assert_pdf13_draws_pattern_square_as_canvas(&mut s);
}

/// A repeat whose art would take the expanded art past the budget stays live.
#[test]
fn a_repeat_past_the_budget_stays_live() {
    for (budget, live) in [(1, 1), (usize::MAX, 0)] {
        let mut s = colorized_pattern_over_blue();
        let square = pattern_square(&s);
        s.execute("object.repeat.grid", &json!({"ids": [square.0]})).unwrap();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = d.layers[0].id;
        crate::cmd::expand::expand_transparent_image_patterns_within(d, layer, &Default::default(), &|_, _| true, budget).unwrap();
        let mut repeats = 0;
        d.walk(|n| repeats += usize::from(matches!(n.kind, vectorcraft_doc::NodeKind::Repeat(_))));
        assert_eq!(repeats, live, "budget {budget}");
    }
}

/// [`colorized_pattern_over_blue`] with the square filled with a pattern named `outer` whose tile
/// art is a 32 pt square filled with the colorized image pattern.
fn nested_colorized_pattern_over_blue() -> Session {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 32, "height": 32})).unwrap();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let inner = d.patterns[0].name.clone();
    let rect = d.layers[0].children().unwrap().last().unwrap().id;
    let mut tile = d.remove(rect).unwrap();
    let paint = vectorcraft_color::Paint::Pattern { pattern: inner, xf: Default::default() };
    let tile_node = std::sync::Arc::make_mut(&mut tile);
    tile_node.appearance.items.retain(|i| matches!(i, vectorcraft_doc::appearance::AppearanceItem::Fill(_)));
    for i in &mut tile_node.appearance.items {
        if let vectorcraft_doc::appearance::AppearanceItem::Fill(f) = i {
            f.paint = paint.clone();
        }
    }
    let mut outer = d.patterns[0].clone();
    outer.name = "outer".into();
    outer.art = vec![tile];
    d.patterns.push(outer);
    for i in &mut d.node_mut(square).unwrap().appearance.items {
        if let vectorcraft_doc::appearance::AppearanceItem::Fill(f) = i {
            f.paint = vectorcraft_color::Paint::Pattern { pattern: "outer".into(), xf: Default::default() };
        }
    }
    s
}

#[test]
fn pdf13_flattens_colorized_image_in_a_pattern_nested_in_tile_art() {
    let mut s = nested_colorized_pattern_over_blue();
    assert_eq!(colour_at(&s.doc().unwrap().doc, 72.0, 72.0), [255, 0, 0]);
    assert!(crate::cmd::flatten::flatten_document(&s.doc().unwrap().doc, &crate::cmd::FlattenOptions::default()).unwrap().is_some());
    assert_pdf13_draws_pattern_square_as_canvas(&mut s);
}

#[test]
fn flattening_skips_a_pattern_nested_in_hidden_tile_art() {
    let mut s = nested_colorized_pattern_over_blue();
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let outer = d.pattern_mut("outer").unwrap();
    std::sync::Arc::make_mut(&mut outer.art[0]).visible = false;
    let d = &s.doc().unwrap().doc;
    assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none());
}

#[test]
fn pdf13_leaves_a_hidden_shape_with_a_colorized_pattern_tile_image_hidden() {
    let mut s = colorized_pattern_over_blue();
    let square = pattern_square(&s);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(square).unwrap().visible = false;
    assert_pdf13_draws_pattern_square_as_canvas(&mut s);
}

#[test]
fn flattening_skips_pattern_tile_images_on_hidden_and_template_layers() {
    for template in [false, true] {
        let mut s = colorized_pattern_over_blue();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let layer = std::sync::Arc::make_mut(&mut d.layers[0]);
        match &mut layer.kind {
            vectorcraft_doc::NodeKind::Layer { template: t, .. } if template => *t = true,
            _ => layer.visible = false,
        }
        let d = &s.doc().unwrap().doc;
        assert!(crate::cmd::flatten::flatten_document(d, &crate::cmd::FlattenOptions::default()).unwrap().is_none(), "template {template}");
    }
}

/// Enabled opacity masks need flattening or omission even when their source tint is opaque.
#[test]
fn opaque_colorized_images_with_opacity_masks_follow_the_transparency_policy() {
    // GUARDS: opaque colorized images with node masks bypassed flatten and omit.
    use vectorcraft_doc::{Appearance, Node, OpacityMask};
    for (enabled, ancestor) in [(true, false), (false, false), (true, true), (false, true)] {
        let (mut s, _) = colorized_bitmap_over_square();
        let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        let id = d.layers[0].children().unwrap().last().unwrap().id;
        let mask_art = Node::path(
            d.alloc_id(),
            craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 10.0, 70.0, 30.0)),
            Appearance::basic(vectorcraft_color::Paint::solid(vectorcraft_color::Color::gray(0.5)), vectorcraft_color::Paint::None, 0.0),
        );
        let mut mask = OpacityMask::new(mask_art, true);
        mask.disabled = !enabled;
        let n = d.node_mut(id).unwrap();
        n.extras_mut().colorize = Some(Box::new(vectorcraft_color::Paint::solid(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0))));
        n.extras_mut().colorize_opaque = true;
        n.extras_mut().mask = Some(Box::new(mask));
        if ancestor {
            let mask = d.node_mut(id).unwrap().extras_mut().mask.take();
            let image = d.remove(id).unwrap();
            let mut group = Node::group(d.alloc_id(), vec![image]);
            group.extras_mut().mask = mask;
            d.insert(Some(d.layers[0].id), usize::MAX, group).unwrap();
        }
        let before = colour_at(d, 35.0, 15.0);
        for mode in ["flatten", "omit"] {
            // Omission concerns an image's own transparency; flattening also honors ancestors.
            if ancestor && mode == "omit" {
                continue;
            }
            let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": mode})).unwrap();
            if mode == "flatten" {
                let flattened = warnings(&r).iter().any(|w| w.contains("flattened with the art under them"));
                assert_eq!(flattened, enabled, "disabled masks must preserve direct export: {r}");
            }
            let mut opened = Session::new();
            opened.execute("document.open", &json!({"name": "masked.ai", "dataBase64": r["dataBase64"]})).unwrap();
            let d = &opened.doc().unwrap().doc;
            if enabled && mode == "omit" {
                assert_eq!(images(d).0, 0, "the masked image is omitted");
                assert_eq!(colour_at(d, 35.0, 15.0), [255, 0, 0]);
            } else {
                assert!(images(d).0 > 0, "the image remains: {r}");
                let after = colour_at(d, 35.0, 15.0);
                for (a, b) in after.into_iter().zip(before) {
                    assert!(a.abs_diff(b) <= 5, "{enabled} {mode}: {before:?} to {after:?}");
                }
            }
        }
        if enabled && !ancestor {
            let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let vectorcraft_doc::NodeKind::Image(im) = &d.node(id).unwrap().kind else { panic!("image") };
            let key = im.key.clone();
            d.images.insert(key, vectorcraft_doc::ImageBlob::png(vec![1, 2, 3]));
            let r = s.execute("file.saveCopy", &json!({"format": "ai", "aiVersion": "7", "transparentImages": "flatten"})).unwrap();
            assert_eq!(undecoded_notes(&r), 1, "the unreadable masked image is reported: {r}");
            let mut opened = Session::new();
            opened.execute("document.open", &json!({"name": "broken.ai", "dataBase64": r["dataBase64"]})).unwrap();
            assert_eq!(images(&opened.doc().unwrap().doc).0, 0, "the unreadable image is absent");
        }
    }
}
