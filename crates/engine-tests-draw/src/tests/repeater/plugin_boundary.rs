//! What a Repeater stores of a boundary with a plug-in effect (its outline and its backdrop
//! sample) follows the plug-ins installed and removed.

use std::sync::Arc;

use craft_geom::{Rect, shapes};
use vectorcraft_doc::repeater::BackdropSample;

use super::*;

include!("../../../../engine/src/tests/support/repeater/plugin_boundary.rs");

fn remove(s: &mut Session, id: &str) {
    s.execute("plugin.remove", &json!({"id": id})).unwrap();
}

#[test]
fn installing_and_removing_a_plugin_refreshes_the_outline_and_the_backdrop() {
    const ID: &str = "test.engine.repeater.refresh";
    let mut s = session();
    let r = sampled(&mut s, Some(ID));
    let (width, plain) = active(&s, r);
    assert_eq!(width, 100.0, "a missing plug-in leaves the boundary as it is");
    let copies = |s: &mut Session| s.execute("object.repeater.info", &json!({"ids": [r.0]})).unwrap()["repeaters"][0]["copies"].as_u64().unwrap();
    let all = copies(&mut s);
    s.doc_mut().unwrap().mark_saved();
    let steps = undo_steps(&s);

    install(&mut s, ID);
    let (width, reshaped) = active(&s, r);
    assert_eq!(width, 40.0, "the copies fill what the plug-in draws");
    assert!(reshaped != plain, "the backdrop is sampled from what the plug-in draws");
    assert!(copies(&mut s) < all);
    assert_eq!((undo_steps(&s), s.doc().unwrap().is_dirty()), (steps, false));

    remove(&mut s, ID);
    assert!(active(&s, r) == (100.0, plain), "the removal puts both back");
    assert_eq!(copies(&mut s), all);
    assert_eq!((undo_steps(&s), s.doc().unwrap().is_dirty()), (steps, false));
}

#[test]
fn undo_and_redo_bring_back_repeaters_evaluated_with_the_plugins_now() {
    const ID: &str = "test.engine.repeater.undo";
    let mut s = session();
    let r = sampled(&mut s, Some(ID));
    let (_, plain) = active(&s, r);
    rect(&mut s, 60.0, 60.0, 5.0, 5.0);
    let steps = undo_steps(&s);
    install(&mut s, ID);
    s.execute("edit.undo", &json!({})).unwrap();
    let (width, reshaped) = active(&s, r);
    assert_eq!(width, 40.0, "Undo brings back a state from before the install");
    assert!(reshaped != plain);
    assert_eq!((undo_steps(&s), s.doc().unwrap().history.redo.len()), (steps - 1, 1), "no step of its own");
    remove(&mut s, ID);
    s.execute("edit.redo", &json!({})).unwrap();
    assert!(active(&s, r) == (100.0, plain), "Redo brings back a state from before the removal");
}

#[test]
fn a_document_with_a_preview_open_follows_the_plugins_once_it_ends() {
    const ID: &str = "test.engine.repeater.preview";
    let mut other = session();
    let r = sampled(&mut other, Some(ID));
    select(&mut other, &[r]);
    other.begin_interaction("Move").unwrap();
    other.preview("object.move", &json!({"dx": 5, "dy": 0})).unwrap();
    let shown = other.doc().unwrap().doc.clone();
    install(&mut session(), ID);
    assert!(other.poll_plugin_art(), "the document waits for the preview to end");
    assert!(Arc::ptr_eq(&other.doc().unwrap().doc, &shown));
    other.cancel_interaction().unwrap();
    assert!(!other.poll_plugin_art());
    assert_eq!(active(&other, r).0, 40.0);
}

#[test]
fn a_file_saved_without_the_plugin_opens_evaluated_with_it() {
    const ID: &str = "test.engine.repeater.open";
    let mut s = session();
    let r = sampled(&mut s, Some(ID));
    let (_, plain) = active(&s, r);
    let file = vectorcraft_format::save(&s.doc().unwrap().doc, false);
    install(&mut s, ID);
    let doc = vectorcraft_format::load(&file).unwrap();
    assert_eq!(stored(&doc, r).0, 100.0, "the file keeps the outline it was saved with");
    s.add_document(doc, None);
    assert!(!s.poll_plugin_art());
    let (width, reshaped) = active(&s, r);
    assert_eq!(width, 40.0);
    assert!(reshaped != plain);
    assert!(!s.doc().unwrap().is_dirty());
}

#[test]
fn the_next_steps_of_a_batch_read_repeaters_evaluated_with_the_plugins_now() {
    const ID: &str = "test.engine.repeater.batch";
    let mut s = session();
    let r = sampled(&mut s, Some(ID));
    let file = vectorcraft_format::base64_encode(&vectorcraft_format::save_file(&s.doc().unwrap().doc));
    let info = json!({"command": "object.repeater.info", "params": {"ids": [r.0]}});
    let copies = |v: &Value| v["repeaters"][0]["copies"].as_u64().unwrap();
    let all = copies(&s.execute("object.repeater.info", &info["params"]).unwrap());
    s.doc_mut().unwrap().mark_saved();
    let steps = undo_steps(&s);

    let installs = json!({"commands": [{"command": "plugin.install", "params": {"dataBase64": module(ID), "replace": true}}, info]});
    let installed = s.execute("command.batch", &installs).unwrap();
    assert!(copies(&installed["results"][1]) < all, "{installed}");
    assert_eq!((undo_steps(&s), s.doc().unwrap().is_dirty()), (steps, false));

    let opens = json!({"commands": [{"command": "document.open", "params": {"name": "plain.vectorcraft", "dataBase64": file}}, info]});
    let opened = s.execute("command.batch", &opens).unwrap();
    assert_eq!(copies(&opened["results"][1]), copies(&installed["results"][1]), "the file was saved without the plug-in");

    rect(&mut s, 60.0, 60.0, 5.0, 5.0);
    remove(&mut s, ID);
    let undone = s.execute("command.batch", &json!({"commands": [{"command": "edit.undo"}, info]})).unwrap();
    assert_eq!(copies(&undone["results"][1]), all, "Undo brought back a state from before the removal");
}

#[test]
fn the_next_steps_of_a_batch_follow_plugins_a_preference_loads() {
    const ID: &str = "test.engine.repeater.folder";
    let _folder = crate::tests::plugins::PREFS_FOLDER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = crate::tests_links::Folder::new("repeater-plugin-folder");
    std::fs::write(dir.0.join("square.wasm"), wasm(ID)).unwrap();
    let mut s = session();
    let r = sampled(&mut s, Some(ID));
    let info = json!({"command": "object.repeater.info", "params": {"ids": [r.0]}});
    let all = s.execute("object.repeater.info", &info["params"]).unwrap()["repeaters"][0]["copies"].as_u64().unwrap();
    let loads = json!({"command": "prefs.set", "params": {"key": "pluginsFolder", "value": dir.0.display().to_string()}});
    let loaded = s.execute("command.batch", &json!({"commands": [loads, info]})).unwrap();
    remove(&mut s, ID);
    assert!(loaded["results"][1]["repeaters"][0]["copies"].as_u64().unwrap() < all, "{loaded}");
}

#[test]
fn a_plugin_effect_in_a_boundarys_pattern_refreshes_its_backdrop_alone() {
    const ID: &str = "test.engine.repeater.pattern";
    let mut s = session();
    let patterned = |s: &mut Session, name: &str, effect: Option<&str>| {
        let tile = rect(s, 0.0, 0.0, 60.0, 60.0);
        s.execute("paint.setFill", &json!({"ids": [tile.0], "color": "#000000"})).unwrap();
        s.execute("paint.setStroke", &json!({"ids": [tile.0], "none": true})).unwrap();
        if let Some(id) = effect {
            add_effect(s, tile, id);
        }
        s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": name, "edit": false})).unwrap();
        let (boundary, _) = shapes(s);
        s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": name})).unwrap();
        id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap())
    };
    let drawn = patterned(&mut s, "Effect Tile", Some(ID));
    let plain = patterned(&mut s, "Plain Tile", None);
    let marker = marked(&mut s, &[drawn, plain]);
    install(&mut s, ID);
    assert!(backdrop_sample(&s, drawn) != marker, "its pattern draws the plug-in effect");
    assert!(Arc::ptr_eq(&backdrop_sample(&s, plain), &marker), "nothing in its backdrop draws one");
}

/// Gives each of `repeaters` a sample no refresh would give, which tells whether it was sampled
/// again.
fn marked(s: &mut Session, repeaters: &[NodeId]) -> Arc<BackdropSample> {
    let marker = {
        let mut black = session();
        let r = sampled(&mut black, None);
        backdrop_sample(&black, r)
    };
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for &r in repeaters {
        let NodeKind::Repeat(spec) = &mut doc.node_mut(r).unwrap().kind else { panic!("a Repeat") };
        let RepeatKind::Repeater(grid) = &mut spec.kind else { panic!("a Repeater") };
        grid.backdrop.sample = Some(marker.clone());
    }
    marker
}

/// A Repeater that samples a boundary filled with pattern `name`, whose tile is then `art` alone.
fn over_tile(s: &mut Session, name: &str, art: NodeKind) -> NodeId {
    let tile = rect(s, 0.0, 0.0, 60.0, 60.0);
    s.execute("object.pattern.make", &json!({"ids": [tile.0], "name": name, "edit": false})).unwrap();
    let (boundary, _) = shapes(s);
    s.execute("paint.setFill", &json!({"ids": [boundary.0], "swatch": name})).unwrap();
    let r = id_of(&s.execute("object.repeater.make", &json!({"colorizer": "backdropContent"})).unwrap());
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let id = doc.alloc_id();
    doc.patterns.iter_mut().find(|tile| tile.name == name).unwrap().art = vec![Arc::new(vectorcraft_doc::Node::new(id, art))];
    r
}

#[test]
fn a_placed_file_in_a_backdrop_is_sampled_again_when_its_bytes_are_at_hand() {
    use vectorcraft_doc::{ImageBlob, LinkInfo, PlacedDocument};
    const ID: &str = "test.engine.repeater.placed";
    let mut s = session();
    let placed = |key: &str| {
        let placed = PlacedDocument {
            link: LinkInfo::new("card.vectorcraft"),
            key: key.into(),
            bounding: false,
            page_box: Default::default(),
            width: 40.0,
            height: 20.0,
            xf: Affine::IDENTITY,
            placement: Default::default(),
        };
        NodeKind::PlacedDocument(Box::new(placed))
    };
    let stored = over_tile(&mut s, "Stored Tile", placed("repeater-plugin-stored"));
    let missing = over_tile(&mut s, "Missing Tile", placed("repeater-plugin-missing"));
    let card = vectorcraft_format::save_file(&Document::new(40.0, 20.0));
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    doc.images.insert("repeater-plugin-stored".into(), ImageBlob::new("application/json", card));
    let marker = marked(&mut s, &[stored, missing]);
    install(&mut s, ID);
    assert!(backdrop_sample(&s, stored) != marker, "its stored file can draw a plug-in effect, though not read yet");
    assert!(Arc::ptr_eq(&backdrop_sample(&s, missing), &marker), "without its file it keeps the sample it has");
}

#[test]
fn a_brush_on_a_type_path_in_a_backdrop_is_followed() {
    const ID: &str = "test.engine.repeater.typepath";
    let mut s = session();
    let brush = |s: &mut Session, name: &str, effect: Option<&str>| {
        let art = rect(s, 0.0, 0.0, 10.0, 10.0);
        if let Some(id) = effect {
            add_effect(s, art, id);
        }
        s.execute("brush.new", &json!({"type": "art", "name": name, "ids": [art.0]})).unwrap();
    };
    brush(&mut s, "Effect Brush", Some(ID));
    brush(&mut s, "Plain Brush", None);
    let frame = |brush: &str| {
        let mut appearance = vectorcraft_doc::Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
        appearance.stroke_mut().unwrap().brush = Some(brush.into());
        let mut text = vectorcraft_doc::TextObject::point(craft_geom::Point::ZERO, "", Default::default());
        text.kind = vectorcraft_doc::TextKind::Area { frame: shapes::rectangle(Rect::new(0.0, 0.0, 40.0, 40.0)) };
        text.type_path_paint = Some(Box::new(appearance));
        NodeKind::Text(Box::new(text))
    };
    let drawn = over_tile(&mut s, "Effect Frame", frame("Effect Brush"));
    let plain = over_tile(&mut s, "Plain Frame", frame("Plain Brush"));
    let marker = marked(&mut s, &[drawn, plain]);
    install(&mut s, ID);
    assert!(backdrop_sample(&s, drawn) != marker, "its brush draws the plug-in effect");
    assert!(Arc::ptr_eq(&backdrop_sample(&s, plain), &marker));
}

#[test]
fn a_repeater_stored_only_in_a_brush_follows_the_plugins() {
    const ID: &str = "test.engine.repeater.brush";
    let mut s = session();
    let r = sampled(&mut s, Some(ID));
    s.execute("brush.new", &json!({"type": "scatter", "name": "Stored Repeater", "ids": [r.0]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [r.0]})).unwrap();
    assert!(s.doc().unwrap().doc.node(r).is_none());
    let width = |s: &Session| {
        let brushes = vectorcraft_brush::library(&s.doc().unwrap().doc);
        let mut width = None;
        for art in brushes.iter().find(|brush| brush.name == "Stored Repeater").unwrap().art() {
            art.walk(&mut |node| {
                if let NodeKind::Repeat(spec) = &node.kind
                    && let RepeatKind::Repeater(grid) = &spec.kind
                {
                    let (outline, _) = grid.boundary_distortion.as_ref().unwrap().outline.as_ref().unwrap();
                    width = Some(outline.bounds().unwrap().width());
                }
            });
        }
        width.unwrap()
    };
    assert_eq!(width(&s), 100.0);
    s.doc_mut().unwrap().mark_saved();
    let steps = undo_steps(&s);
    install(&mut s, ID);
    assert_eq!(width(&s), 40.0, "the brush's copies fill what the plug-in draws");
    remove(&mut s, ID);
    assert_eq!(width(&s), 100.0);
    assert_eq!((undo_steps(&s), s.doc().unwrap().is_dirty()), (steps, false));
}
