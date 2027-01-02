//! Document Tools' commands: the timestamped copy's name and place with the document left as it
//! was, symbols made of layers, a folder of images traced, and bad params refused.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, NodeKind, OpacityMask};

use crate::Session;

include!("../../../../../engine/src/tests/support/cmd/addons/document/tests.rs");

/// 2026-10-05 14:03:00 UTC.
const TIME: i64 = 1_791_208_980;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 50})).unwrap();
    s
}

fn stamp(s: &mut Session, p: Value) -> crate::Result<Value> {
    s.execute("addon.document.saveTimestampedCopy", &p)
}

#[test]
fn a_timestamped_copy_goes_next_to_the_document_which_stays_as_it_was() {
    let dir = folder("next-to");
    let mut s = session();
    let own = dir.join("poster.vectorcraft");
    s.execute("document.save", &json!({"path": own})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    let (steps, title) = (s.doc().unwrap().history.undo.len(), s.doc().unwrap().doc.title.clone());
    let r = stamp(&mut s, json!({"time": TIME})).unwrap();
    let copy = dir.join("poster_2026-10-05_14-03.vectorcraft");
    assert_eq!(Path::new(r["path"].as_str().unwrap()), copy);
    assert!(copy.is_file());
    let st = s.doc().unwrap();
    assert_eq!(st.path.as_deref().map(Path::new), Some(own.as_path()), "the document keeps its path");
    assert_eq!((st.history.undo.len(), &st.doc.title, st.is_dirty()), (steps, &title, true), "no step; still modified");
    // The copy holds the document as it is now: the ellipse too.
    let mut other = Session::new();
    other.execute("document.open", &json!({"path": copy})).unwrap();
    assert_eq!(other.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
    // The same minute again: numbered.
    let r = stamp(&mut s, json!({"time": TIME})).unwrap();
    assert!(r["path"].as_str().unwrap().ends_with("poster_2026-10-05_14-03-2.vectorcraft"), "{r}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_unsaved_document_needs_a_folder_and_other_formats_take_their_extension() {
    let dir = folder("unsaved");
    let mut s = session();
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).title = "project.v2".into();
    let before = s.doc().unwrap().doc.clone();
    assert!(stamp(&mut s, json!({"time": TIME})).is_err(), "no folder to put it in");
    let r = stamp(&mut s, json!({"time": TIME, "folder": dir, "format": "svg"})).unwrap();
    let name = Path::new(r["path"].as_str().unwrap()).file_name().unwrap().to_string_lossy().into_owned();
    assert_eq!(name, "project.v2_2026-10-05_14-03.svg");
    assert!(dir.join(&name).is_file());
    let st = s.doc().unwrap();
    assert!(st.path.is_none() && *st.doc == *before, "the document is unchanged");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bad_params_are_refused_and_writes_stay_inside_the_automation_roots() {
    let dir = folder("bad");
    let mut s = session();
    for p in [
        json!({"folder": dir, "format": "png"}),
        json!({"folder": dir, "format": "dxf"}),
        json!({"folder": dir, "time": "now"}),
        json!({"folder": dir, "time": 1.5}),
        json!({"folder": dir, "time": TIME, "format": 5}),
        json!({"folder": 5, "time": TIME}),
        json!({"folder": dir.join("missing").join("deeper"), "time": TIME}),
    ] {
        assert!(stamp(&mut s, p.clone()).is_err(), "{p}");
    }
    assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 0, "nothing written");
    let allowed = dir.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[&dir], &[&allowed]).unwrap();
    let outside = crate::file_access::confine(roots.as_ref(), || stamp(&mut s, json!({"folder": dir, "time": TIME})));
    assert!(outside.is_err(), "outside the write root");
    let inside = crate::file_access::confine(roots.as_ref(), || stamp(&mut s, json!({"folder": allowed, "time": TIME})));
    assert!(inside.is_ok(), "{inside:?}");
    assert!(!enabled_without_document(), "off with no document");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A confined caller gets the same refusal for a folder outside the write roots whether or not the names
/// of the copies are taken there.
#[test]
fn a_refused_folder_does_not_show_which_names_are_taken() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-taken");
    let (allowed, outside) = (dir.join("allowed"), dir.join("outside"));
    std::fs::create_dir_all(&allowed).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    let mut s = session();
    let roots = crate::file_access::AutomationRoots::new(&[], &[&allowed]).unwrap();
    for (id, p) in [
        ("addon.document.saveTimestampedCopy", json!({"folder": outside, "time": TIME, "format": "svg"})),
        ("addon.document.exportAllOpen", json!({"folder": outside, "format": "svg"})),
    ] {
        // The export tells what failed for each document, and the copy is an error.
        let refused = |s: &mut Session| match crate::file_access::confine(roots.as_ref(), || s.execute(id, &p)) {
            Ok(r) => {
                assert_eq!((&r["files"], r["failed"].as_array().unwrap().len()), (&json!([]), 1), "{r}");
                r["failed"][0]["error"].as_str().unwrap().to_owned()
            }
            Err(e) => e.to_string(),
        };
        let free = refused(&mut s);
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0, "{id}: refused");
        s.execute(id, &p).unwrap();
        assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 1, "{id}: the name is taken");
        assert_eq!(refused(&mut s), free, "{id}");
        for copy in std::fs::read_dir(&outside).unwrap() {
            std::fs::remove_file(copy.unwrap().path()).unwrap();
        }
    }
}

/// A link in a write root that leads out of it keeps its name: the copy takes the next number.
#[cfg(unix)]
#[test]
fn a_link_out_of_the_write_root_takes_a_name() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-link");
    let allowed = dir.join("allowed");
    std::fs::create_dir_all(&allowed).unwrap();
    let elsewhere = dir.join("elsewhere.svg");
    std::fs::write(&elsewhere, "kept").unwrap();
    let mut s = session();
    let p = json!({"folder": allowed, "time": TIME, "format": "svg"});
    let first = stamp(&mut s, p.clone()).unwrap()["path"].as_str().unwrap().to_owned();
    std::fs::remove_file(&first).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &first).unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[], &[&allowed]).unwrap();
    let next = crate::file_access::confine(roots.as_ref(), || stamp(&mut s, p)).unwrap();
    assert_eq!(next["path"].as_str().unwrap(), first.replace(".svg", "-2.svg"));
    assert_eq!(std::fs::read_to_string(&elsewhere).unwrap(), "kept");
}

/// A link to a missing file keeps its name too: the copy takes the next number.
#[cfg(unix)]
#[test]
fn a_link_that_leads_nowhere_takes_a_name() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-dangling");
    let (out, missing) = (dir.join("out"), dir.join("missing.svg"));
    std::fs::create_dir_all(&out).unwrap();
    let mut s = session();
    let p = json!({"folder": out, "time": TIME, "format": "svg"});
    let first = stamp(&mut s, p.clone()).unwrap()["path"].as_str().unwrap().to_owned();
    std::fs::remove_file(&first).unwrap();
    std::os::unix::fs::symlink(&missing, &first).unwrap();
    let next = stamp(&mut s, p).unwrap();
    assert_eq!(next["path"].as_str().unwrap(), first.replace(".svg", "-2.svg"));
    assert_eq!(std::fs::read_link(&first).unwrap(), missing);
    assert!(!missing.exists());
}

/// A document saved with a file per artboard copies the same way. While one of those names is taken the
/// copy takes the next number for all of its files, and the artboard files that are there stay.
#[test]
fn a_timestamped_copy_replaces_no_artboard_file() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-board-files");
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let mut s = boards();
    s.execute("document.save", &json!({"path": dir.join("poster.vectorcraft"), "separateArtboards": true})).unwrap();
    let p = json!({"folder": out, "time": TIME});
    let first = stamp(&mut s, p.clone()).unwrap();
    let main = first["path"].as_str().unwrap();
    let boards: Vec<&str> = first["files"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|f| *f != main).collect();
    assert_eq!(boards.len(), 3, "{first}");
    std::fs::remove_file(main).unwrap();
    for file in &boards {
        std::fs::write(file, "kept").unwrap();
    }
    let second = stamp(&mut s, p).unwrap();
    assert_eq!(second["path"].as_str().unwrap(), main.replace(".vectorcraft", "-2.vectorcraft"));
    assert_eq!(second["files"].as_array().unwrap().len(), 4, "{second}");
    for file in boards {
        assert_eq!(std::fs::read_to_string(file).unwrap(), "kept", "{file}");
    }
    assert!(!Path::new(main).exists(), "nothing is written under the first number");
}

/// An image that an SVG copy links to is named after its content: the one that is there takes no number
/// from the next copy, which links to it too.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn a_linked_image_that_is_there_takes_no_name() {
    let dir = vectorcraft_testkit::TempDir::new("document-tools-linked");
    let out = dir.join("out");
    std::fs::create_dir_all(&out).unwrap();
    let image = dir.join("a.png");
    png(&image, true);
    let mut s = session();
    let data = vectorcraft_format::base64_encode(&std::fs::read(&image).unwrap());
    s.execute("file.place", &json!({"name": "a.png", "dataBase64": data})).unwrap();
    s.execute("document.save", &json!({"path": dir.join("poster.svg"), "format": "svg", "options": {"images": "link"}})).unwrap();
    let p = json!({"folder": out, "time": TIME});
    let first = stamp(&mut s, p.clone()).unwrap();
    assert_eq!(first["linked"].as_array().unwrap().len(), 1, "{first}");
    std::fs::remove_file(first["path"].as_str().unwrap()).unwrap();
    let second = stamp(&mut s, p).unwrap();
    assert_eq!((&second["path"], &second["linked"]), (&first["path"], &first["linked"]));
    assert_eq!(std::fs::read_dir(&out).unwrap().count(), 2, "the copy and its image");
}

#[test]
fn a_file_held_by_a_script_for_writing_takes_a_name() {
    use vectorcraft_engine_base::file_access::{ScriptGate, ScriptScope, check_write_unguarded, with_script_gate};

    let dir = vectorcraft_testkit::TempDir::new("document-tools-held");
    let folder = dir.as_path();
    let mut s = session();
    let p = json!({"folder": folder, "time": TIME, "format": "svg"});
    let first = stamp(&mut s, p.clone()).unwrap()["path"].as_str().unwrap().to_owned();
    std::fs::write(&first, "kept").unwrap();
    let gate = ScriptGate {
        read: ScriptScope::default(),
        write: ScriptScope::of_folder(folder),
        documents: vec![],
        held: vec![Path::new(&first).canonicalize().unwrap()],
        linked: Default::default(),
        also: None,
    };
    let next = with_script_gate(gate, || {
        assert!(check_write_unguarded(&folder.to_string_lossy()).is_ok());
        assert!(check_write_unguarded(&first).is_err());
        stamp(&mut s, p).unwrap()
    });
    assert_eq!(next["path"].as_str().unwrap(), first.replace(".svg", "-2.svg"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), "kept");
}

#[test]
fn a_script_granted_only_the_first_copy_does_not_replace_it() {
    use vectorcraft_engine_base::file_access::{ScriptGate, ScriptScope, check_write_unguarded, with_script_gate};

    let dir = vectorcraft_testkit::TempDir::new("document-tools-file-grant");
    let folder = dir.as_path();
    let mut s = session();
    let p = json!({"folder": folder, "time": TIME, "format": "svg"});
    let first = stamp(&mut s, p.clone()).unwrap()["path"].as_str().unwrap().to_owned();
    std::fs::write(&first, b"kept").unwrap();
    let mut write = ScriptScope::default();
    write.add_file(Path::new(&first).canonicalize().unwrap());
    let gate = ScriptGate { read: ScriptScope::default(), write, documents: vec![], held: vec![], linked: Default::default(), also: None };
    let next = with_script_gate(gate, || {
        assert!(check_write_unguarded(&first).is_ok());
        assert!(check_write_unguarded(&folder.to_string_lossy()).is_err());
        stamp(&mut s, p)
    });
    if let Ok(next) = next {
        assert_ne!(next["path"].as_str().unwrap(), first);
    }
    assert_eq!(std::fs::read(&first).unwrap(), b"kept");
}

fn enabled_without_document() -> bool {
    Session::new().commands().into_iter().find(|c| c.id == "addon.document.saveTimestampedCopy").unwrap().enabled
}

fn layer_ids(s: &Session) -> Vec<u64> {
    s.doc().unwrap().doc.layers.iter().map(|l| l.id.0).collect()
}

fn symbol_names(s: &Session) -> Vec<String> {
    s.doc().unwrap().doc.symbols.iter().map(|x| x.name.clone()).collect()
}

/// A document of three layers: `Layer 1` with two rectangles, an empty one, and `Icons` with one
/// ellipse.
fn layered() -> Session {
    let mut s = session();
    s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 50, "height": 50})).unwrap();
    s.execute("layer.new", &json!({})).unwrap();
    s.execute("layer.new", &json!({"name": "Icons"})).unwrap();
    s.execute("shape.ellipse", &json!({"x": 0, "y": 100, "width": 40, "height": 20})).unwrap();
    s
}

#[test]
fn a_symbol_is_made_of_each_layer_and_empty_layers_are_reported() {
    let mut s = layered();
    let before = symbol_names(&s).len();
    let n = s.doc().unwrap().history.undo.len();
    let r = s.execute("addon.document.symbolsFromLayers", &json!({})).unwrap();
    assert_eq!(s.doc().unwrap().history.undo.len(), n + 1, "one undo step");
    let names: Vec<String> = serde_json::from_value(r["symbols"].clone()).unwrap();
    assert_eq!(names.len(), 2, "{r}");
    assert!(names.contains(&"Icons".to_string()));
    assert_eq!(symbol_names(&s).len(), before + 2);
    assert_eq!(r["skipped"].as_array().unwrap().len(), 1, "the empty layer: {r}");
    assert_eq!(r["skipped"][0]["reason"], json!("empty"));
    assert_eq!(r["ids"], json!([]), "without replace the art stays");
    assert_eq!(s.doc().unwrap().doc.layers[0].children().unwrap().len(), 2);
    // Again: the names are taken, so they get numbers.
    let r = s.execute("addon.document.symbolsFromLayers", &json!({})).unwrap();
    assert!(r["symbols"].as_array().unwrap().contains(&json!("Icons 2")), "{r}");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(symbol_names(&s).len(), before);
}

#[test]
fn replace_puts_an_instance_where_the_layers_art_was() {
    let mut s = layered();
    let first = layer_ids(&s)[0];
    let bounds = |s: &Session, id: NodeId| s.doc().unwrap().doc.bounds_of(&[id], false).unwrap();
    let layer = NodeId(first);
    let art = bounds(&s, layer);
    let r = s.execute("addon.document.symbolsFromLayers", &json!({"layers": [first], "replace": true})).unwrap();
    let ids = r["ids"].as_array().unwrap();
    assert_eq!(ids.len(), 1);
    let inst = NodeId(ids[0].as_u64().unwrap());
    let st = s.doc().unwrap();
    let kids = st.doc.layers[0].children().unwrap();
    assert_eq!(kids.len(), 1);
    assert!(matches!(&kids[0].kind, NodeKind::SymbolInstance { .. }));
    assert_eq!(st.selection.objects, [inst]);
    let now = bounds(&s, layer);
    assert!((now.x0 - art.x0).abs() < 1e-6 && (now.y1 - art.y1).abs() < 1e-6 && (now.width() - art.width()).abs() < 1e-6, "{art:?} {now:?}");
    assert_eq!(s.doc().unwrap().doc.layers.len(), 3, "the other layers untouched");
}

/// The symbols get a copy of an opacity mask for each object that shares it. Two layers that are each within the limit
/// on these copies are over it together. With `replace`, a locked layer does not count, and neither does one whose art has
/// no bounds.
#[test]
fn layers_that_share_a_large_opacity_mask_make_no_symbols() {
    let mut s = layered();
    let layers = layer_ids(&s);
    let (first, icons) = (NodeId(layers[0]), NodeId(layers[2]));
    s.edit("Shared Mask", |d, _| {
        let members = (0..999).map(|_| Arc::new(Node::group(d.alloc_id(), vec![]))).collect();
        let mask = OpacityMask::new(Node::group(d.alloc_id(), members), true);
        let square = Node::clone(&d.node(first).unwrap().children().unwrap()[0]);
        for layer in [first, icons] {
            for _ in 0..127 {
                let path = Node { id: d.alloc_id(), ..square.clone() }.with_mask(Some(Box::new(mask.clone())));
                d.insert(Some(layer), usize::MAX, path)?;
            }
        }
        for _ in 0..252 {
            let empty = Node::group(d.alloc_id(), vec![]).with_mask(Some(Box::new(mask.clone())));
            d.insert(Some(NodeId(layers[1])), usize::MAX, empty)?;
        }
        Ok(())
    })
    .unwrap();
    let (names, steps, before) = (symbol_names(&s), s.doc().unwrap().history.undo.len(), s.doc().unwrap().doc.clone());
    for replace in [false, true] {
        let error = s.execute("addon.document.symbolsFromLayers", &json!({"replace": replace})).unwrap_err().to_string();
        assert!(error.contains("would hold too many objects"), "{error}");
        assert_eq!(symbol_names(&s), names, "replace: {replace}");
        assert_eq!(s.doc().unwrap().history.undo.len(), steps, "replace: {replace}");
        assert!(Arc::ptr_eq(&s.doc().unwrap().doc, &before), "replace: {replace}");
    }

    s.edit("Lock", |d, _| {
        d.node_mut(icons).unwrap().locked = true;
        Ok(())
    })
    .unwrap();
    let r = s.execute("addon.document.symbolsFromLayers", &json!({"replace": true})).unwrap();
    assert_eq!(r["symbols"].as_array().unwrap().len(), 1, "{r}");
    let skipped: Vec<(u64, &str)> =
        r["skipped"].as_array().unwrap().iter().map(|x| (x["layer"].as_u64().unwrap(), x["reason"].as_str().unwrap())).collect();
    assert_eq!(skipped, [(layers[1], "empty"), (layers[2], "locked")]);
}

/// An instance in the place of a clipping layer's art would show what the clip hides: the art stays.
#[test]
fn a_clipping_layers_art_is_not_replaced_with_an_instance() {
    let mut s = layered();
    let layer = layer_ids(&s)[0];
    s.execute("layer.clippingMask.toggle", &json!({"id": layer})).unwrap();
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let error = s.execute("addon.document.symbolsFromLayers", &json!({"layers": [layer], "replace": true})).unwrap_err().to_string();
    assert!(error.contains("clipping path"), "{error}");
    assert!(before.0.layers[0].clips() && *s.doc().unwrap().doc == *before.0 && s.doc().unwrap().history.undo.len() == before.1);
}

#[test]
fn locked_layers_keep_their_art_and_bad_layers_are_refused() {
    let mut s = layered();
    let ids = layer_ids(&s);
    s.execute("layer.setProps", &json!({"id": ids[2], "locked": true})).unwrap();
    let r = s.execute("addon.document.symbolsFromLayers", &json!({"replace": true})).unwrap();
    let skipped: Vec<&str> = r["skipped"].as_array().unwrap().iter().map(|k| k["reason"].as_str().unwrap()).collect();
    assert_eq!(skipped, ["empty", "locked"]);
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
    let rect = s.doc().unwrap().doc.layers[0].children().unwrap()[0].id.0;
    for p in [json!({"layers": [rect]}), json!({"layers": [u64::MAX]}), json!({"layers": "all"}), json!({"layers": [-1]}), json!({"replace": "yes"})]
    {
        assert!(s.execute("addon.document.symbolsFromLayers", &p).is_err(), "{p}");
    }
    assert!(*s.doc().unwrap().doc == *before.0 && s.doc().unwrap().history.undo.len() == before.1);
    // Only an empty layer: nothing made, no step.
    let r = s.execute("addon.document.symbolsFromLayers", &json!({"layers": [ids[1]]})).unwrap();
    assert_eq!((r["symbols"].clone(), s.doc().unwrap().history.undo.len()), (json!([]), before.1));
}

#[test]
fn the_layers_highlighted_in_the_layers_panel_are_the_default() {
    let mut s = layered();
    let ids = layer_ids(&s);
    // One highlighted row is just the current layer: every layer.
    s.execute("layer.setCurrent", &json!({"id": ids[0]})).unwrap();
    let r = s.execute("addon.document.symbolsFromLayers", &json!({})).unwrap();
    assert_eq!(r["symbols"].as_array().unwrap().len(), 2);
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("layer.highlight", &json!({"ids": [ids[1], ids[2]]})).unwrap();
    let r = s.execute("addon.document.symbolsFromLayers", &json!({})).unwrap();
    assert_eq!((r["symbols"].clone(), r["skipped"].as_array().unwrap().len()), (json!(["Icons"]), 1));
}

/// The children of the layer `id`.
fn kids(s: &Session, id: u64) -> Vec<std::sync::Arc<vectorcraft_doc::Node>> {
    s.doc().unwrap().doc.node(NodeId(id)).unwrap().children().unwrap().to_vec()
}

#[test]
fn flood_fill_covers_the_active_artboard_on_a_new_layer_at_the_bottom() {
    let mut s = boards();
    let (current, steps) = (s.doc().unwrap().active_layer, s.doc().unwrap().history.undo.len());
    let before = s.doc().unwrap().doc.clone();
    let second = before.artboards[1].clone();
    s.doc_mut().unwrap().active_artboard = Some(second.id);
    let r = s.execute(FLOOD, &json!({})).unwrap();
    assert_eq!(r["created"], json!(true), "{r}");
    let st = s.doc().unwrap();
    let layer = &st.doc.layers[0];
    assert_eq!((layer.id.0, layer.name.as_deref()), (r["layer"].as_u64().unwrap(), Some("Flood Fill")), "a new layer below the others");
    assert_eq!(st.doc.layers.len(), 2);
    let rects = kids(&s, layer.id.0);
    assert_eq!(rects.len(), 1);
    let rect = &rects[0];
    assert_eq!(r["ids"], json!([rect.id.0]));
    assert_eq!(rect.geometric_bounds(), Some(second.rect), "exactly the active artboard");
    assert!(matches!(&rect.kind, NodeKind::Path { live: Some(live), .. } if matches!(**live, vectorcraft_doc::LiveShape::Rectangle { .. })));
    assert_eq!(rect.appearance.fill_paint(), s.paint.fill, "the current fill");
    assert_eq!(rect.appearance.stroke_paint(), vectorcraft_color::Paint::None, "no stroke");
    let st = s.doc().unwrap();
    assert_eq!((st.selection.objects.clone(), st.active_layer), (vec![rect.id], current), "the rectangle is selected; the current layer stays");
    assert_eq!(st.history.undo.len(), steps + 1, "one undo step");
    assert_eq!(st.history.undo.last().unwrap().label, "Flood Fill Artboards");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!(*s.doc().unwrap().doc, *before, "undo removes the layer and the rectangle");
}

#[test]
fn flood_fill_journal_replays_the_resolved_active_artboard() {
    for params in [Value::Null, json!({}), json!({"all": false})] {
        let mut s = boards();
        let second = s.doc().unwrap().doc.artboards[1].clone();
        s.doc_mut().unwrap().active_artboard = Some(second.id);
        s.execute(FLOOD, &params).unwrap();
        let (command, params) = s.journal.last().unwrap().clone();
        assert_eq!(params["activeArtboard"], json!(1));
        assert!(params.get("artboards").is_none());
        let mut replay = boards();
        let first = replay.doc().unwrap().doc.artboards[0].id;
        replay.doc_mut().unwrap().active_artboard = Some(first);
        let r = replay.replay(&command, &params).unwrap();
        let rects = kids(&replay, r["layer"].as_u64().unwrap());
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0].geometric_bounds(), Some(second.rect));
    }
}

#[test]
fn flood_fill_action_uses_the_active_artboard_when_played() {
    for params in [Value::Null, json!({}), json!({"all": false})] {
        let mut s = boards();
        let second = s.doc().unwrap().doc.artboards[1].id;
        s.doc_mut().unwrap().active_artboard = Some(second);
        let start = s.journal.len();
        s.execute(FLOOD, &params).unwrap();
        let action = s.journal_for_action(start);
        assert_eq!(action.len(), 1);
        let (command, params) = &action[0];
        assert!(params.get("artboards").is_none());
        assert!(params.get("activeArtboard").is_none());
        let mut playback = boards();
        let third = playback.doc().unwrap().doc.artboards[2].clone();
        playback.doc_mut().unwrap().active_artboard = Some(third.id);
        let r = playback.execute(command, params).unwrap();
        let rects = kids(&playback, r["layer"].as_u64().unwrap());
        assert_eq!(rects.len(), 1);
        assert_eq!(rects[0].geometric_bounds(), Some(third.rect));
    }
}

#[test]
fn flood_fill_explicit_targets_override_the_replay_artboard_and_stay_in_actions() {
    for params in [json!({"artboards": [2], "activeArtboard": null}), json!({"all": true, "activeArtboard": 99})] {
        let mut s = boards();
        let start = s.journal.len();
        let r = s.execute(FLOOD, &params).unwrap();
        let rects = kids(&s, r["layer"].as_u64().unwrap());
        let indices = if params.get("artboards").is_some() { vec![2] } else { vec![0, 1, 2] };
        let expected: Vec<_> = indices.iter().map(|i| s.doc().unwrap().doc.artboards[*i].rect).collect();
        assert_eq!(rects.iter().map(|n| n.geometric_bounds().unwrap()).collect::<Vec<_>>(), expected);
        let action = s.journal_for_action(start);
        assert_eq!(action[0].1.get("artboards"), params.get("artboards"));
        assert_eq!(action[0].1.get("all"), params.get("all"));
        assert!(action[0].1.get("activeArtboard").is_none());
    }
}

#[test]
fn flood_fill_reuses_its_layer_and_keeps_its_lock_and_visibility() {
    let mut s = boards();
    let layer = s.execute(FLOOD, &json!({})).unwrap()["layer"].as_u64().unwrap();
    let first = s.doc().unwrap().doc.layers.iter().find(|l| l.name.as_deref() == Some("Layer 1")).unwrap().id.0;
    let art = kids(&s, first)[0].id.0;
    s.execute("select.set", &json!({"ids": [art]})).unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "locked": true})).unwrap();
    let selected = s.doc().unwrap().selection.objects.clone();
    assert_eq!(selected.len(), 1);
    let r = s.execute(FLOOD, &json!({"all": true, "color": "#00ff00"})).unwrap();
    assert_eq!((r["created"].clone(), r["layer"].as_u64()), (json!(false), Some(layer)), "{r}");
    let st = s.doc().unwrap();
    let node = st.doc.node(NodeId(layer)).unwrap();
    assert!(node.locked && node.visible, "the layer stays locked");
    assert_eq!(st.doc.layers.len(), 2, "no second layer");
    assert_eq!(st.selection.objects, selected, "art on a locked layer is not selected");
    let rects = kids(&s, layer);
    let added: Vec<_> = rects[1..].iter().map(|n| n.geometric_bounds().unwrap()).collect();
    let artboards: Vec<_> = st.doc.artboards.iter().map(|a| a.rect).collect();
    assert_eq!(added, artboards, "one rectangle per artboard, on top of the layer's art");
    let green = vectorcraft_color::Paint::solid(vectorcraft_color::Color::from_hex("#00ff00").unwrap());
    assert!(rects[1..].iter().all(|n| n.appearance.fill_paint() == green));
    // Hidden: the layer stays hidden, and listed artboards are filled once each, in order.
    s.execute("layer.setProps", &json!({"id": layer, "locked": false, "visible": false})).unwrap();
    let r = s.execute(FLOOD, &json!({"artboards": [2, 0, 2]})).unwrap();
    let bounds = |id: &Value| s.doc().unwrap().doc.node(NodeId(id.as_u64().unwrap())).unwrap().geometric_bounds().unwrap();
    let new: Vec<_> = r["ids"].as_array().unwrap().iter().map(bounds).collect();
    assert_eq!(new, [artboards[0], artboards[2]]);
    assert!(!s.doc().unwrap().doc.node(NodeId(layer)).unwrap().visible);
    assert_eq!(s.doc().unwrap().selection.objects, selected, "art on a hidden layer is not selected");
    // A layer named by `layer`, found or made.
    let r = s.execute(FLOOD, &json!({"layer": "Layer 1", "color": {"c": 0, "m": 0, "y": 0, "k": 50}})).unwrap();
    assert_eq!((r["created"].clone(), r["layer"].as_u64()), (json!(false), Some(first)));
    let r = s.execute(FLOOD, &json!({"layer": "  Paper  "})).unwrap();
    assert_eq!((r["created"].clone(), s.doc().unwrap().doc.layers[0].name.as_deref()), (json!(true), Some("Paper")));
}

#[test]
fn flood_fill_preserves_selection_on_an_unlocked_template_layer() {
    let mut s = boards();
    let art = s.doc().unwrap().selection.objects[0];
    let layer = s.execute("layer.new", &json!({"name": "Paper"})).unwrap()["id"].as_u64().unwrap();
    s.execute("layer.setProps", &json!({"id": layer, "template": true, "locked": false})).unwrap();
    s.execute("select.set", &json!({"ids": [art.0]})).unwrap();
    let st = s.doc().unwrap();
    let selected = st.selection.clone();
    assert!(!selected.objects.is_empty());
    let r = s.execute(FLOOD, &json!({"layer": "Paper", "all": true})).unwrap();
    let st = s.doc().unwrap();
    let node = st.doc.node(NodeId(layer)).unwrap();
    assert!(node.is_template() && node.visible && !node.locked);
    assert_eq!(r["created"], json!(false));
    assert_eq!(r["layer"].as_u64(), Some(layer));
    assert_eq!(kids(&s, layer).len(), st.doc.artboards.len());
    assert_eq!(st.selection, selected);
}

#[test]
fn flood_fill_converts_explicit_rgb_to_cmyk_like_set_fill() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ff0000"})).unwrap();
    let expected = s.paint.fill.clone();
    assert!(matches!(expected.color(), Some(vectorcraft_color::Color::Cmyk { .. })));
    for color in [json!("#ff0000"), json!([1.0, 0.0, 0.0])] {
        let r = s.execute(FLOOD, &json!({"color": color})).unwrap();
        let id = NodeId(r["ids"][0].as_u64().unwrap());
        let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
        assert_eq!(fill, expected);
    }
}

#[test]
fn flood_fill_keep_model_keeps_explicit_rgb_in_a_cmyk_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"colorMode": "cmyk"})).unwrap();
    let r = s.execute(FLOOD, &json!({"color": "#ff0000", "keepModel": true})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
    assert!(matches!(fill.color(), Some(vectorcraft_color::Color::Rgb { .. })), "{fill:?}");
    let undo = s.doc().unwrap().history.undo.len();
    for bad in [json!("yes"), json!(null)] {
        let error = s.execute(FLOOD, &json!({"color": "#ff0000", "keepModel": bad})).unwrap_err().to_string();
        assert!(error.contains("keepModel"), "{error}");
        assert_eq!(s.doc().unwrap().history.undo.len(), undo);
    }
}

#[test]
fn flood_fill_in_a_batch_uses_the_fill_set_by_an_earlier_step() {
    for none in [false, true] {
        for preview in [false, true] {
            let mut s = boards();
            if none {
                s.execute("paint.setFill", &json!({"none": true})).unwrap();
            }
            let green = vectorcraft_color::Paint::solid(vectorcraft_color::Color::from_hex("#00ff00").unwrap());
            let params = json!({"commands": [
                {"command": "paint.setFill", "params": {"color": "#00ff00"}},
                {"command": FLOOD, "params": {}}
            ]});
            let r = if preview {
                s.begin_interaction("Flood Fill Artboards").unwrap();
                s.preview("command.batch", &params).unwrap();
                let r = s.preview("command.batch", &params).unwrap();
                s.commit_interaction().unwrap();
                r
            } else {
                s.execute("command.batch", &params).unwrap()
            };
            let id = NodeId(r["results"][1]["ids"][0].as_u64().unwrap());
            assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint(), green, "initial fill None: {none}, batch preview: {preview}");
        }
    }
}

#[test]
fn flood_fill_rejects_a_destination_layer_with_a_clipping_mask_without_an_edit() {
    let mut s = boards();
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.execute("layer.clippingMask.toggle", &json!({"id": layer.0})).unwrap();
    assert!(s.doc().unwrap().doc.node(layer).unwrap().clips());
    let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().selection.clone(), s.doc().unwrap().history.undo.len(), s.paint.clone());
    let error = s.execute(FLOOD, &json!({"layer": "  Layer 1  "})).unwrap_err().to_string();
    assert!(error.contains("destination layer holds a clipping mask"), "{error}");
    let st = s.doc().unwrap();
    assert_eq!(*st.doc, *before.0);
    assert_eq!(st.selection, before.1);
    assert_eq!(st.history.undo.len(), before.2);
    assert_eq!(s.paint, before.3);
}

#[test]
fn flood_fill_refuses_symbol_and_pattern_editing_without_an_edit() {
    for symbol in [true, false] {
        let mut s = boards();
        if symbol {
            s.execute("symbol.new", &json!({"name": "Flood Fill"})).unwrap();
            s.execute("symbol.edit", &json!({"name": "Flood Fill"})).unwrap();
        } else {
            s.execute("object.pattern.make", &json!({"name": "Tile"})).unwrap();
        }
        let st = s.doc().unwrap();
        let layer = if symbol { st.doc.symbol_edit.as_ref().unwrap().layer } else { st.doc.pattern_edit.as_ref().unwrap().layer };
        let name = st.doc.node(layer).unwrap().name.clone().unwrap();
        let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), s.paint.clone());
        for params in [json!({}), json!({"layer": name}), json!({"layer": "Paper"})] {
            let error = s.execute(FLOOD, &params).unwrap_err().to_string();
            assert!(error.contains(if symbol { "finish editing the symbol" } else { "finish editing the pattern" }), "{error}");
            let st = s.doc().unwrap();
            assert_eq!(*st.doc, *before.0);
            assert_eq!(st.selection, before.1);
            assert_eq!(st.history.undo.len(), before.2);
            assert_eq!(s.paint, before.3);
        }
    }
}

#[test]
fn flood_fill_is_disabled_while_editing_symbols_or_patterns() {
    let spec = crate::find_command(FLOOD).unwrap();
    for symbol in [true, false] {
        let mut s = boards();
        assert!(spec.info(&s).enabled);
        if symbol {
            s.execute("symbol.new", &json!({"name": "Flood Fill"})).unwrap();
            s.execute("symbol.edit", &json!({"name": "Flood Fill"})).unwrap();
        } else {
            s.execute("object.pattern.make", &json!({"name": "Tile"})).unwrap();
        }
        let info = spec.info(&s);
        assert!(!info.enabled);
        assert!(info.disabled_reason.unwrap().contains(if symbol { "finish editing the symbol" } else { "finish editing the pattern" }));
    }
}

#[test]
fn flood_fill_is_disabled_without_artboards() {
    let mut s = boards();
    let spec = crate::find_command(FLOOD).unwrap();
    assert!(spec.info(&s).enabled);
    std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).artboards.clear();
    let info = spec.info(&s);
    assert!(!info.enabled);
    assert_eq!(info.disabled_reason.as_deref(), Some("the document has no artboards"));
    let before = s.doc().unwrap().doc.clone();
    for params in [json!({}), json!({"all": true})] {
        assert!(s.execute(FLOOD, &params).unwrap_err().to_string().contains("the document has no artboards"));
        assert_eq!(*s.doc().unwrap().doc, *before);
    }
}

#[test]
fn flood_fill_requires_object_or_null_params_directly_and_in_a_batch() {
    for batch in [false, true] {
        let mut s = boards();
        for params in [json!([]), json!([{}]), json!(5), json!(true), json!("all")] {
            let st = s.doc().unwrap();
            let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), s.paint.clone());
            let result = if batch {
                s.execute("command.batch", &json!({"commands": [{"command": FLOOD, "params": params}]}))
            } else {
                s.execute(FLOOD, &params)
            };
            assert!(result.is_err(), "batch: {batch}, params: {params}");
            let st = s.doc().unwrap();
            assert_eq!(*st.doc, *before.0);
            assert_eq!(st.selection, before.1);
            assert_eq!(st.history.undo.len(), before.2);
            assert_eq!(s.paint, before.3);
        }
        let result = if batch {
            s.execute("command.batch", &json!({"commands": [{"command": FLOOD}]})).unwrap()["results"][0].clone()
        } else {
            s.execute(FLOOD, &Value::Null).unwrap()
        };
        assert_eq!(result["ids"].as_array().unwrap().len(), 1);
    }
}

#[test]
fn flood_fill_replay_rejects_non_object_params_without_an_edit() {
    let mut s = boards();
    let st = s.doc().unwrap();
    let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), s.paint.clone(), s.journal.clone());
    for params in [json!([]), json!([{}]), json!(5), json!(true), json!("all")] {
        let error = s.replay(FLOOD, &params).unwrap_err().to_string();
        assert!(error.contains("params must be an object or null"), "{params}: {error}");
        let st = s.doc().unwrap();
        assert_eq!(*st.doc, *before.0);
        assert_eq!(st.selection, before.1);
        assert_eq!(st.history.undo.len(), before.2);
        assert_eq!(s.paint, before.3);
        assert_eq!(s.journal, before.4);
    }
    assert_eq!(s.replay(FLOOD, &Value::Null).unwrap()["ids"].as_array().unwrap().len(), 1);
}

#[test]
fn flood_fill_refuses_bad_params_and_a_none_fill() {
    let mut s = boards();
    let long = "x".repeat(256);
    for p in [
        json!({"color": "#ff000080"}),
        json!({"color": "red-ish"}),
        json!({"color": null}),
        json!({"artboards": [3]}),
        json!({"artboards": []}),
        json!({"artboards": null}),
        json!({"artboards": [0.5]}),
        json!({"activeArtboard": null}),
        json!({"activeArtboard": "1"}),
        json!({"activeArtboard": true}),
        json!({"activeArtboard": -1}),
        json!({"activeArtboard": 0.5}),
        json!({"activeArtboard": 3}),
        json!({"activeArtboard": u64::MAX}),
        json!({"all": null}),
        json!({"all": "yes"}),
        json!({"all": true, "artboards": [0]}),
        json!({"layer": ""}),
        json!({"layer": "   "}),
        json!({"layer": 5}),
        json!({"layer": null}),
        json!({"layer": long}),
    ] {
        let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        assert!(s.execute(FLOOD, &p).is_err(), "{p}");
        assert!(*s.doc().unwrap().doc == *before.0 && s.doc().unwrap().history.undo.len() == before.1, "{p} changed nothing");
    }
    // Components too large for f32 become infinite once read.
    for color in [json!({"c": 1e308, "m": 0, "y": 0, "k": 0}), json!([1e39, 0, 0]), json!({"gray": 1e41}), json!({"l": 1e39, "a": 0, "b": 0})] {
        let p = json!({ "color": color });
        let before = (s.doc().unwrap().doc.clone(), s.doc().unwrap().history.undo.len());
        let e = s.execute(FLOOD, &p).unwrap_err().to_string();
        assert!(e.contains("bad color"), "{p}: {e}");
        assert!(*s.doc().unwrap().doc == *before.0 && s.doc().unwrap().history.undo.len() == before.1, "{p} changed nothing");
    }
    s.execute("paint.setFill", &json!({"none": true})).unwrap();
    let e = s.execute(FLOOD, &json!({})).unwrap_err().to_string();
    assert!(e.contains("the current fill is None"), "{e}");
    assert!(s.execute(FLOOD, &json!({"color": "#336699"})).is_ok(), "a given color needs no current fill");
}

/// With New Art Has Basic Appearance off, a preview in a color selects rectangles whose color the
/// new-art fill takes; a later preview without `color` still uses the fill the interaction began with.
#[test]
fn flood_fill_previews_without_color_use_the_fill_the_interaction_began_with() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    let red = s.paint.fill.clone();
    s.begin_interaction("Flood Fill Artboards").unwrap();
    s.preview(FLOOD, &json!({"color": "#0000ff"})).unwrap();
    assert_ne!(s.paint.fill, red, "the previewed rectangles gave their color to the new-art fill");
    let r = s.preview(FLOOD, &json!({})).unwrap();
    s.commit_interaction().unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
    assert_eq!(fill, red, "the fill the interaction began with, not the previewed color");
}

/// With New Art Has Basic Appearance off and nothing selected, rectangle previews that follow a fill
/// preview each draw with that preview's fill, not the fill the interaction began with.
#[test]
fn rectangle_previews_after_a_fill_preview_keep_its_fill() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    s.execute("select.none", &json!({})).unwrap();
    let red = s.paint.fill.clone();
    s.begin_interaction("Rectangle").unwrap();
    s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    let blue = s.paint.fill.clone();
    assert_ne!(blue, red);
    for n in 0..2 {
        let r = s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        let id = NodeId(r["id"].as_u64().unwrap());
        let fill = s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint();
        assert_eq!(fill, blue, "rectangle preview {n} draws with the previewed fill");
    }
    s.commit_interaction().unwrap();
}

/// A cancel or a commit after a fill preview, a rectangle preview and a failed rectangle preview
/// puts back the fill the interaction began with.
#[test]
fn cancel_or_commit_after_a_failed_rectangle_preview_restores_the_starting_fill() {
    for commit in [false, true] {
        let mut s = boards();
        s.prefs.new_art_basic = false;
        s.execute("select.none", &json!({})).unwrap();
        let before = s.paint.clone();
        s.begin_interaction("Rectangle").unwrap();
        s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        assert!(s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": "wide", "height": 20})).is_err());
        if commit {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(s.paint, before, "commit {commit}");
    }
}

/// A cancel or a commit puts back the fill the interaction began with when a deselect preview
/// started from the rectangle preview's paints and a failed rectangle preview followed it.
#[test]
fn cancel_or_commit_after_a_deselect_and_a_failed_rectangle_preview_restores_the_starting_fill() {
    for commit in [false, true] {
        let mut s = boards();
        s.prefs.new_art_basic = false;
        s.execute("select.none", &json!({})).unwrap();
        let before = s.paint.clone();
        s.begin_interaction("Rectangle").unwrap();
        s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
        s.preview("select.none", &json!({})).unwrap();
        assert!(s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": "wide", "height": 20})).is_err());
        if commit {
            s.commit_interaction().unwrap();
        } else {
            s.cancel_interaction().unwrap();
        }
        assert_eq!(s.paint, before, "commit {commit}");
    }
}

/// A failed fill preview after a fill preview and a rectangle preview leaves the starting fill for
/// the next rectangle preview.
#[test]
fn rectangle_preview_after_a_failed_fill_preview_uses_the_starting_fill() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    s.execute("select.none", &json!({})).unwrap();
    let red = s.paint.fill.clone();
    s.begin_interaction("Rectangle").unwrap();
    s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    assert!(s.preview("paint.setFill", &json!({"color": "not a color"})).is_err());
    let r = s.preview("shape.rectangle", &json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
    let id = NodeId(r["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint(), red);
    s.cancel_interaction().unwrap();
}

#[test]
fn paint_swap_previews_from_an_empty_selection_commit_one_swap() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
    let before = s.paint.clone();
    assert_ne!(before.fill, before.stroke);
    s.begin_interaction("Swap").unwrap();
    for _ in 0..2 {
        s.preview("paint.swap", &json!({})).unwrap();
        assert_eq!((&s.paint.fill, &s.paint.stroke), (&before.stroke, &before.fill));
    }
    s.commit_interaction().unwrap();
    assert_eq!((&s.paint.fill, &s.paint.stroke), (&before.stroke, &before.fill));
}

#[test]
fn paint_preview_replacement_from_an_empty_selection_uses_the_starting_defaults() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    s.execute("select.none", &json!({})).unwrap();
    let before = s.paint.clone();
    s.begin_interaction("Paint").unwrap();
    s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
    assert_ne!(s.paint.fill, before.fill);
    s.preview("paint.swap", &json!({})).unwrap();
    assert_eq!((&s.paint.fill, &s.paint.stroke), (&before.stroke, &before.fill));
    s.commit_interaction().unwrap();
    assert_eq!((&s.paint.fill, &s.paint.stroke), (&before.stroke, &before.fill));
}

#[test]
fn paint_previews_from_an_empty_selection_restore_defaults_on_cancel() {
    for (command, params) in
        [("paint.swap", json!({})), ("paint.setFill", json!({"color": "#0000ff"})), ("paint.setStroke", json!({"color": "#0000ff"}))]
    {
        let mut s = boards();
        s.prefs.new_art_basic = false;
        s.execute("select.none", &json!({})).unwrap();
        let before = s.paint.clone();
        s.begin_interaction("Paint").unwrap();
        s.preview(command, &params).unwrap();
        assert_ne!(s.paint, before, "{command}");
        s.cancel_interaction().unwrap();
        assert_eq!(s.paint, before, "{command}");
    }
}

#[test]
fn paint_preview_from_an_empty_selection_keeps_its_fill_for_the_next_step() {
    for cancel in [false, true] {
        let mut s = boards();
        s.prefs.new_art_basic = false;
        s.execute("select.none", &json!({})).unwrap();
        let red = s.paint.fill.clone();
        s.begin_interaction("Fill").unwrap();
        s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        let blue = s.paint.fill.clone();
        assert_ne!(blue, red);
        assert!(s.doc().unwrap().selection.is_empty());
        if cancel {
            s.cancel_interaction().unwrap();
            assert_eq!(s.paint.fill, red);
        } else {
            let result = s.preview("shape.rectangle", &json!({"x": 40, "y": 40, "width": 10, "height": 10})).unwrap();
            let id = NodeId(result["id"].as_u64().unwrap());
            assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint(), blue);
            assert_eq!(s.paint.fill, blue);
            s.commit_interaction().unwrap();
        }
    }
}

#[test]
fn flood_fill_cancel_with_a_selection_preserves_the_opening_paint_defaults() {
    for resume in [false, true] {
        for params in [json!({}), json!({"color": "#00ff00"}), json!({"color": "invalid"})] {
            let mut s = boards();
            s.prefs.new_art_basic = false;
            s.execute("paint.setFill", &json!({"color": "#0000ff", "defaultsOnly": true})).unwrap();
            let st = s.doc().unwrap();
            let before = (st.doc.clone(), st.selection.clone(), st.history.undo.len(), s.paint.clone());
            assert!(!before.1.is_empty());
            assert_ne!(st.doc.node(before.1.objects[0]).unwrap().appearance.fill_paint(), before.3.fill);
            s.begin_interaction("Flood Fill Artboards").unwrap();
            s.preview(FLOOD, &json!({"color": "#00ff00"})).unwrap();
            let result = s.preview(FLOOD, &params);
            assert_eq!(result.is_err(), params["color"] == "invalid");
            s.cancel_interaction().unwrap();
            let st = s.doc().unwrap();
            assert_eq!(*st.doc, *before.0);
            assert_eq!(st.selection, before.1);
            assert_eq!(st.history.undo.len(), before.2);
            assert_eq!(s.paint, before.3);
            if resume {
                s.begin_interaction("Flood Fill Artboards").unwrap();
                let r = s.preview(FLOOD, &json!({})).unwrap();
                s.commit_interaction().unwrap();
                let id = NodeId(r["ids"][0].as_u64().unwrap());
                assert_eq!(s.doc().unwrap().doc.node(id).unwrap().appearance.fill_paint(), before.3.fill);
            }
        }
    }
}

/// With New Art Has Basic Appearance off and nothing selected, a canceled preview in a color puts
/// back the new-art fill that its selected rectangles had given their color to.
#[test]
fn flood_fill_cancel_from_an_empty_selection_keeps_the_new_art_fill() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.doc().unwrap().selection.is_empty());
    let red = s.paint.fill.clone();
    s.begin_interaction("Flood Fill Artboards").unwrap();
    s.preview(FLOOD, &json!({"color": "#0000ff"})).unwrap();
    assert_ne!(s.paint.fill, red, "the previewed rectangles gave their color to the new-art fill");
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.fill, red, "the cancel puts the new-art fill back");
    assert!(s.doc().unwrap().selection.is_empty());
}

#[test]
fn flood_fill_cancel_after_a_rejected_preview_keeps_the_new_art_fill() {
    let mut s = boards();
    s.prefs.new_art_basic = false;
    s.execute("select.none", &json!({})).unwrap();
    assert!(s.doc().unwrap().selection.is_empty());
    let red = s.paint.fill.clone();
    s.begin_interaction("Flood Fill Artboards").unwrap();
    s.preview(FLOOD, &json!({"color": "#0000ff"})).unwrap();
    assert_ne!(s.paint.fill, red);
    assert!(s.preview(FLOOD, &json!({"color": [1e39, 0, 0]})).is_err());
    assert_eq!(s.paint.fill, red);
    s.cancel_interaction().unwrap();
    assert_eq!(s.paint.fill, red);
    assert!(s.doc().unwrap().selection.is_empty());
}

/// A commit after a fill preview with nothing selected and a failed flood fill preview puts back
/// the fill the interaction began with.
#[test]
fn flood_fill_commit_after_a_fill_preview_and_a_rejected_preview_restores_the_new_art_fill() {
    for stroke_first in [false, true] {
        let mut s = boards();
        s.prefs.new_art_basic = false;
        s.execute("select.none", &json!({})).unwrap();
        let red = s.paint.fill.clone();
        s.begin_interaction("Flood Fill Artboards").unwrap();
        if stroke_first {
            s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
        }
        s.preview("paint.setFill", &json!({"color": "#0000ff"})).unwrap();
        assert_ne!(s.paint.fill, red);
        if !stroke_first {
            s.execute("paint.setStroke", &json!({"color": "#00ff00"})).unwrap();
        }
        let stroke = s.paint.stroke.clone();
        assert!(s.preview(FLOOD, &json!({"color": [1e39, 0, 0]})).is_err());
        assert_eq!(s.paint.fill, red, "stroke first {stroke_first}");
        s.commit_interaction().unwrap();
        assert_eq!(s.paint.fill, red, "stroke first {stroke_first}");
        assert_eq!(s.paint.stroke, stroke, "a command run outside the previews keeps its change (stroke first {stroke_first})");
    }
}

/// #4920: Export All Open Documents writes an SVG of each open document; a folder that can't be
/// written lists every document in `failed`, and either way the active document stays active.
#[test]
fn export_all_open_documents_writes_each_and_reports_failures() {
    let dir = std::env::temp_dir().join(format!("vc-export-all-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "name": "one"})).unwrap();
    s.execute("file.new", &json!({"width": 100, "height": 100, "name": "two"})).unwrap();
    s.execute("document.activate", &json!({"index": 0})).unwrap();
    let r = s.execute("addon.document.exportAllOpen", &json!({"folder": dir, "format": "svg"})).unwrap();
    assert_eq!(r["files"].as_array().unwrap().len(), 2, "{r}");
    assert!(dir.join("one.svg").exists() && dir.join("two.svg").exists());
    assert_eq!(s.active_index(), Some(0));
    assert!(s.documents().iter().all(|d| d.path.is_none()), "the documents stay unsaved");
    let missing = dir.join("missing").join("deeper");
    let r = s.execute("addon.document.exportAllOpen", &json!({"folder": missing, "format": "svg"})).unwrap();
    assert_eq!((r["files"].as_array().unwrap().len(), r["failed"].as_array().unwrap().len()), (0, 2), "{r}");
    assert_eq!(s.active_index(), Some(0));
    let _ = std::fs::remove_dir_all(&dir);
}

/// The copies of a document without a file have valid file names whatever its title holds: the
/// characters Windows does not allow become `-`, a device name gets a `-` and a long title is cut.
#[test]
fn copies_of_an_unsaved_document_have_valid_file_names() {
    let long = format!("project.{}", "a".repeat(250));
    let cut = format!("project.{}", "a".repeat(192));
    for (at, (title, stem)) in [("project.v2?", "project.v2-"), ("nul", "nul-"), (long.as_str(), cut.as_str())].into_iter().enumerate() {
        let dir = folder(&format!("valid-names-{at}"));
        let mut s = session();
        std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).title = title.into();
        stamp(&mut s, json!({"time": TIME, "folder": dir, "format": "svg"})).unwrap();
        let r = s.execute("addon.document.exportAllOpen", &json!({"folder": dir, "format": "svg"})).unwrap();
        assert_eq!(r["failed"], json!([]), "{title}");
        let mut names: Vec<String> = std::fs::read_dir(&dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        names.sort();
        assert_eq!(names, [format!("{stem}.svg"), format!("{stem}_2026-10-05_14-03.svg")], "{title}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// An SVG document last saved with linked images exports as one SVG with its images embedded: no
/// image file is written beside the copies (#4920 review).
#[test]
fn export_all_open_documents_writes_one_file_each() {
    let dir = std::env::temp_dir().join(format!("vc-export-all-one-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "name": "pic"})).unwrap();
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
    s.execute("file.place", &json!({"name": "a.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    s.execute("document.save", &json!({"path": dir.join("pic.svg"), "format": "svg", "options": {"images": "link"}})).unwrap();
    let saved: Vec<_> = std::fs::read_dir(&dir).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().is_file()).collect();
    assert!(saved.len() > 1, "the linked save wrote its image beside it: {saved:?}");
    let out = dir.join("out");
    let r = s.execute("addon.document.exportAllOpen", &json!({"folder": out, "format": "svg"})).unwrap();
    let names: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    assert_eq!(names, ["pic.svg"], "{r}");
    assert!(std::fs::read_to_string(out.join("pic.svg")).unwrap().contains("data:image/png;base64,"), "the image is embedded");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A PDF document last saved with a page range exports with every page, and an SVG document with
/// two artboards exports as one SVG holding the art of both (#4920 review).
#[test]
fn export_all_open_documents_keeps_every_page_and_artboard() {
    let dir = std::env::temp_dir().join(format!("vc-export-all-pages-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("out")).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100, "artboards": 2, "name": "pages"})).unwrap();
    s.execute("document.save", &json!({"path": dir.join("pages.pdf"), "format": "pdf", "options": {"range": "1"}})).unwrap();
    let pages = |b: &[u8]| {
        String::from_utf8_lossy(b).matches("/Type /Page\n").count()
            + String::from_utf8_lossy(b).matches("/Type/Page/").count()
            + String::from_utf8_lossy(b).matches("/Type /Page/").count()
            + String::from_utf8_lossy(b).matches("/Type /Page ").count()
    };
    let first = pages(&std::fs::read(dir.join("pages.pdf")).unwrap());
    let out = dir.join("out");
    s.execute("addon.document.exportAllOpen", &json!({"folder": out, "format": "pdf"})).unwrap();
    let copy = pages(&std::fs::read(out.join("pages.pdf")).unwrap());
    assert!(copy > first, "the copy has every page: {first} saved, {copy} exported");
    // SVG: one file with the art on both artboards.
    let a = s.doc().unwrap().doc.artboards[1].rect;
    s.execute("shape.rectangle", &json!({"x": a.x0 + 10.0, "y": a.y0 + 10.0, "width": 20, "height": 20})).unwrap();
    s.execute("addon.document.exportAllOpen", &json!({"folder": out, "format": "svg"})).unwrap();
    let svgs: Vec<String> =
        std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with(".svg")).collect();
    assert_eq!(svgs, ["pages.svg"]);
    let svg = std::fs::read_to_string(out.join("pages.svg")).unwrap();
    // Not the first artboard alone (its 100 × 100 box at the origin): the art's own bounds.
    let view = svg.split("viewBox=\"").nth(1).and_then(|v| v.split('"').next()).unwrap();
    let w: f64 = view.split_whitespace().nth(2).unwrap().parse().unwrap();
    assert!(w > 19.0 && w < 30.0, "the SVG shows the art (the square on the second artboard), not the first artboard: viewBox {view}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// #4921: each image of the folder is traced and saved under its own name; a file that isn't an
/// image is left alone, one that can't be read is reported, and every document the batch opened
/// is closed again, the active one staying active.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn batch_trace_folder_traces_and_saves_each_image() {
    const C: &str = "addon.document.batchTraceFolder";
    let dir = folder("batch-trace");
    let (src, out) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&src).unwrap();
    png(&src.join("logo.png"), true);
    png(&src.join("mark.png"), false);
    std::fs::write(src.join("notes.txt"), "not an image").unwrap();
    std::fs::write(src.join("broken.png"), b"not a png").unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 100})).unwrap();
    let docs = s.documents().len();
    let r = s.execute(C, &json!({"folder": src, "destinationFolder": out, "format": "svg", "expand": true})).unwrap();
    assert_eq!(r["traced"].as_array().unwrap().len(), 2, "{r}");
    assert_eq!(r["failed"].as_array().unwrap().len(), 1, "{r}");
    assert!(r["failed"][0]["path"].as_str().unwrap().ends_with("broken.png"));
    let mut names: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["logo.svg", "mark.svg"]);
    let svg = std::fs::read_to_string(out.join("logo.svg")).unwrap();
    assert!(svg.contains("<path") && !svg.contains("<image"), "traced and expanded, not the image");
    assert_eq!(s.documents().len(), docs, "the opened images are closed");
    assert_eq!(s.active_index(), Some(0));
    // Again: the taken names are numbered, nothing is replaced.
    s.execute(C, &json!({"folder": src, "destinationFolder": out, "format": "svg"})).unwrap();
    assert!(out.join("logo-2.svg").exists() && out.join("mark-2.svg").exists());
    // The journal holds the params as given: the dates of the saves are no part of them.
    let (command, params) = s.journal.last().unwrap();
    assert_eq!((command.as_str(), params), (C, &json!({"folder": src, "destinationFolder": out, "format": "svg"})));
    // Refused: no folders, an unknown preset or format, a folder without images.
    for bad in [
        json!({"destinationFolder": out}),
        json!({"folder": src}),
        json!({"folder": src, "destinationFolder": out, "preset": "No Such Preset"}),
        json!({"folder": src, "destinationFolder": out, "format": "docx"}),
        json!({"folder": out.join("empty"), "destinationFolder": out}),
    ] {
        assert!(s.execute(C, &bad).is_err(), "{bad}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn batch_trace_folder_numbers_its_output_when_a_link_leads_out_of_the_write_root() {
    let dir = folder("batch-trace-link");
    let (src, out) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&out).unwrap();
    let image = src.join("logo.png");
    png(&image, true);
    let elsewhere = dir.join("elsewhere.svg");
    std::fs::write(&elsewhere, b"kept").unwrap();
    std::os::unix::fs::symlink(&elsewhere, out.join("logo.svg")).unwrap();
    let roots = crate::file_access::AutomationRoots::new(&[&src], &[&out]).unwrap();
    let mut s = Session::new();
    let r = crate::file_access::confine(roots.as_ref(), || {
        s.execute("addon.document.batchTraceFolder", &json!({"folder": src, "destinationFolder": out, "format": "svg"}))
    })
    .unwrap();
    assert_eq!(r["traced"], json!([{"path": image, "output": out.join("logo-2.svg")}]), "{r}");
    assert_eq!(r["failed"], json!([]), "{r}");
    assert!(out.join("logo-2.svg").is_file());
    assert_eq!(std::fs::read(&elsewhere).unwrap(), b"kept");
    let _ = std::fs::remove_dir_all(&dir);
}

/// JPEG files named `.jfif`, `.jfi`, `.jif` or `.jpe`, in any case, are traced like `.jpg` files.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn batch_trace_folder_traces_jpeg_files_by_their_other_names() {
    let dir = folder("batch-trace-jfif");
    let (src, out) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&src).unwrap();
    let names = ["a.jfif", "b.JFI", "c.jif", "d.jpe"];
    for name in names {
        let pixels = image::RgbImage::from_fn(24, 24, |x, y| {
            if (6..18).contains(&x) && (6..18).contains(&y) { image::Rgb([0, 0, 0]) } else { image::Rgb([255, 255, 255]) }
        });
        pixels.save_with_format(src.join(name), image::ImageFormat::Jpeg).unwrap();
    }
    let mut s = Session::new();
    let r = s.execute("addon.document.batchTraceFolder", &json!({"folder": src, "destinationFolder": out, "format": "svg"})).unwrap();
    assert_eq!(r["failed"], json!([]), "{r}");
    let mut traced: Vec<String> = std::fs::read_dir(&out).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    traced.sort();
    assert_eq!(traced, ["a.svg", "b.svg", "c.svg", "d.svg"]);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A layered PSD is traced as its merged image: a white layer under a black square gives the
/// square's shape, not a trace of the white layer alone.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn batch_trace_folder_traces_a_layered_psd_as_its_merged_image() {
    const C: &str = "addon.document.batchTraceFolder";
    let dir = folder("batch-trace-psd");
    let (src, out) = (dir.join("in"), dir.join("out"));
    std::fs::create_dir_all(&src).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 24, "height": 24})).unwrap();
    s.execute("paint.setStroke", &json!({"none": true})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#ffffff"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 24, "height": 24})).unwrap();
    s.execute("layer.new", &json!({"name": "Square"})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    s.execute("paint.setFill", &json!({"color": "#000000"})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 6, "y": 6, "width": 12, "height": 12})).unwrap();
    let psd = s.execute("document.export", &json!({"format": "psd"})).unwrap();
    std::fs::write(src.join("two.psd"), vectorcraft_format::base64_decode(psd["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    let r =
        s.execute(C, &json!({"folder": src, "destinationFolder": out, "format": "svg", "preset": "Black and White Logo", "expand": true})).unwrap();
    assert_eq!(r["traced"].as_array().unwrap().len(), 1, "{r}");
    let svg = std::fs::read_to_string(out.join("two.svg")).unwrap();
    assert!(svg.contains("fill=\"#000000\""), "the black square is traced: {svg}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// Batch Trace Folder rejects optional values with the wrong type before opening images.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn batch_trace_folder_rejects_wrong_typed_options() {
    const C: &str = "addon.document.batchTraceFolder";
    let dir = folder("batch-trace-bad-options");
    let src = dir.join("in");
    let out = dir.join("out");
    std::fs::create_dir_all(&src).unwrap();
    let mut s = Session::new();
    for (key, value) in [
        ("format", json!(42)),
        ("format", Value::Null),
        ("preset", json!(false)),
        ("preset", Value::Null),
        ("expand", json!("true")),
        ("expand", Value::Null),
        ("includeSubdirs", json!(1)),
        ("includeSubdirs", Value::Null),
    ] {
        let mut params = json!({"folder": src, "destinationFolder": out});
        params[key] = value;
        let error = s.execute(C, &params).unwrap_err();
        assert!(error.to_string().contains(&format!("`{key}`")), "{key}: {error}");
        assert!(!out.exists(), "invalid options must not create a destination folder");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
