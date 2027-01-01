//! Symbol libraries: the built-in library, saving a document's symbols as a library (User
//! Defined, or a file), reopening it and adding its symbols to another document (nested symbols,
//! patterns and Symbol Options along, one undo step, deduped, renamed on a clash, placed), other
//! documents' symbols, and files that can't be read.

use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind, SymbolRegistration};

use crate::*;

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
    s
}

fn run(s: &mut Session, id: &str, p: Value) -> Value {
    s.execute(id, &p).unwrap_or_else(|e| panic!("{id} {p}: {e}"))
}

fn doc(s: &Session) -> &vectorcraft_doc::Document {
    &s.doc().unwrap().doc
}

fn undo_len(s: &Session) -> usize {
    s.doc().unwrap().history.undo.len()
}

fn symbols(s: &Session) -> Vec<String> {
    doc(s).symbols.iter().map(|x| x.name.clone()).collect()
}

fn strs(v: &Value) -> Vec<&str> {
    v.as_array().unwrap().iter().map(|n| n.as_str().unwrap()).collect()
}

/// A folder of its own under the temp folder, emptied.
fn folder(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-symbollib-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    dir
}

/// A document with "Star" (a red star), "Badge" (a circle with a Star instance in it, registration
/// top left) and "Dots" (a square painted with pattern "Dots").
fn kit() -> Session {
    let mut s = session();
    run(&mut s, "shape.star", json!({"cx": 50, "cy": 50, "radius1": 20, "radius2": 8}));
    run(&mut s, "paint.setFill", json!({"color": "#ff0000"}));
    run(&mut s, "symbol.new", json!({"name": "Star"}));
    let star = s.doc().unwrap().selection.objects.clone();
    let ring = run(&mut s, "shape.ellipse", json!({"x": 20, "y": 20, "width": 60, "height": 60}))["id"].as_u64().unwrap();
    let mut ids: Vec<u64> = star.iter().map(|i| i.0).collect();
    ids.push(ring);
    run(&mut s, "symbol.new", json!({"name": "Badge", "ids": ids, "registration": 0}));
    s.edit("Pattern", |d, _| {
        let dot = vectorcraft_doc::Node::path(
            d.alloc_id(),
            craft_geom::shapes::ellipse(craft_geom::Rect::new(0.0, 0.0, 4.0, 4.0)),
            vectorcraft_doc::Appearance::default_art(),
        );
        let def = vectorcraft_doc::PatternDef {
            tile: craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0),
            ..vectorcraft_doc::PatternDef::new("Dots", vec![std::sync::Arc::new(dot)])
        };
        d.patterns.push(def);
        d.swatches.push(vectorcraft_color::Swatch {
            name: "Dots".into(),
            paint: vectorcraft_color::Paint::Pattern { pattern: "Dots".into(), xf: Default::default() },
            global: false,
            spot: false,
        });
        Ok(())
    })
    .unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 120, "y": 120, "width": 40, "height": 30}));
    run(&mut s, "paint.setFill", json!({"swatch": "Dots"}));
    run(&mut s, "symbol.new", json!({"name": "Dots"}));
    s
}

#[test]
fn the_builtin_library_is_original_art_generated_in_code() {
    let mut s = Session::new();
    let list = run(&mut s, "symbol.libraries", json!({}));
    let libs = list["libraries"].as_array().unwrap();
    assert_eq!(libs.len(), 22, "{libs:?}");
    assert_eq!((libs[0]["id"].as_str(), libs[0]["category"].as_str()), (Some("basic-shapes"), Some("builtIn")));
    assert_eq!(
        (libs[1]["id"].as_str(), libs[1]["name"].as_str(), libs[1]["category"].as_str()),
        (Some("ui-frames"), Some("UI Frames"), Some("builtIn"))
    );
    assert_eq!(
        (libs[2]["id"].as_str(), libs[2]["name"].as_str(), libs[2]["category"].as_str()),
        (Some("map-markers"), Some("Map Markers"), Some("builtIn"))
    );
    assert_eq!(
        (libs[3]["id"].as_str(), libs[3]["name"].as_str(), libs[3]["category"].as_str()),
        (Some("inventory-icons"), Some("Inventory Icons"), Some("builtIn"))
    );
    assert_eq!(
        (libs[4]["id"].as_str(), libs[4]["name"].as_str(), libs[4]["category"].as_str()),
        (Some("skill-icons"), Some("Skill Icons"), Some("builtIn"))
    );
    assert_eq!(
        (libs[5]["id"].as_str(), libs[5]["name"].as_str(), libs[5]["category"].as_str()),
        (Some("weather-icons"), Some("Weather Icons"), Some("builtIn"))
    );
    assert_eq!(
        (libs[6]["id"].as_str(), libs[6]["name"].as_str(), libs[6]["category"].as_str()),
        (Some("nature-icons"), Some("Nature Icons"), Some("builtIn"))
    );
    assert_eq!(
        (libs[7]["id"].as_str(), libs[7]["name"].as_str(), libs[7]["category"].as_str()),
        (Some("media-controls"), Some("Media Controls"), Some("builtIn"))
    );
    assert_eq!(
        (libs[8]["id"].as_str(), libs[8]["name"].as_str(), libs[8]["category"].as_str()),
        (Some("currency-tokens"), Some("Currency Tokens"), Some("builtIn"))
    );
    assert_eq!(
        (libs[9]["id"].as_str(), libs[9]["name"].as_str(), libs[9]["category"].as_str()),
        (Some("world-props"), Some("World Props"), Some("builtIn"))
    );
    assert_eq!(
        (libs[10]["id"].as_str(), libs[10]["name"].as_str(), libs[10]["category"].as_str()),
        (Some("party-roles"), Some("Party Roles"), Some("builtIn"))
    );
    assert_eq!(
        (libs[11]["id"].as_str(), libs[11]["name"].as_str(), libs[11]["category"].as_str()),
        (Some("loot-chests"), Some("Loot Chests"), Some("builtIn"))
    );
    assert_eq!(
        (libs[12]["id"].as_str(), libs[12]["name"].as_str(), libs[12]["category"].as_str()),
        (Some("resource-nodes"), Some("Resource Nodes"), Some("builtIn"))
    );
    assert_eq!(
        (libs[13]["id"].as_str(), libs[13]["name"].as_str(), libs[13]["category"].as_str()),
        (Some("quest-marks"), Some("Quest Marks"), Some("builtIn"))
    );
    assert_eq!(
        (libs[14]["id"].as_str(), libs[14]["name"].as_str(), libs[14]["category"].as_str()),
        (Some("status-pips"), Some("Status Pips"), Some("builtIn"))
    );
    assert_eq!(
        (libs[15]["id"].as_str(), libs[15]["name"].as_str(), libs[15]["category"].as_str()),
        (Some("vehicle-icons"), Some("Vehicle Icons"), Some("builtIn"))
    );
    assert_eq!(
        (libs[16]["id"].as_str(), libs[16]["name"].as_str(), libs[16]["category"].as_str()),
        (Some("dialogue-ui"), Some("Dialogue UI"), Some("builtIn"))
    );
    assert_eq!(
        (libs[17]["id"].as_str(), libs[17]["name"].as_str(), libs[17]["category"].as_str()),
        (Some("crafting-stations"), Some("Crafting Stations"), Some("builtIn"))
    );
    assert_eq!(
        (libs[18]["id"].as_str(), libs[18]["name"].as_str(), libs[18]["category"].as_str()),
        (Some("arrow-marks"), Some("Arrow Marks"), Some("builtIn"))
    );
    assert_eq!(
        (libs[19]["id"].as_str(), libs[19]["name"].as_str(), libs[19]["category"].as_str()),
        (Some("ui-badges"), Some("UI Badges"), Some("builtIn"))
    );
    assert_eq!(
        (libs[20]["id"].as_str(), libs[20]["name"].as_str(), libs[20]["category"].as_str()),
        (Some("hazard-signs"), Some("Hazard Signs"), Some("builtIn"))
    );
    assert_eq!(
        (libs[21]["id"].as_str(), libs[21]["name"].as_str(), libs[21]["category"].as_str()),
        (Some("tool-icons"), Some("Tool Icons"), Some("builtIn"))
    );
    let lib = run(&mut s, "symbol.library", json!({"library": "basic shapes"}));
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Circle", "Square", "Rounded Square", "Triangle", "Diamond", "Hexagon", "Star", "Burst", "Arrow"]);
    assert_eq!(libs[0]["count"].as_u64(), Some(names.len() as u64));
    let arrow = lib["symbols"].as_array().unwrap().iter().find(|x| x["name"] == "Arrow").unwrap();
    assert_eq!(arrow["size"], json!([48.0, 32.0]));
    assert!(s.execute("symbol.library", &json!({"library": "nope"})).is_err());
}

#[test]
fn ui_frames_symbols_carry_default_nine_slice_when_added() {
    let mut s = session();
    let lib = run(&mut s, "symbol.library", json!({"library": "ui-frames"}));
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Panel", "Button", "Bar"]);
    let mut placed = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let r = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "ui-frames", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(r["added"], json!([name]));
        placed.push(r["placed"].as_u64().unwrap());
    }
    let d = doc(&s);
    for name in &names {
        assert_eq!(d.symbol_nine_slice(name), Some(vectorcraft_doc::SymbolNineSlice::default()), "{name} should have default 9-slice guides");
    }
    assert!(matches!(
        d.node(NodeId(placed[0])).map(|n| &n.kind),
        Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == "Panel"
    ));
}

#[test]
fn inventory_icons_symbols_add_without_nine_slice() {
    let mut s = session();
    let lib = run(&mut s, "symbol.library", json!({"library": "inventory-icons"}));
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Sword", "Shield", "Potion", "Key", "Gem"]);
    let mut placed = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let r = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "inventory-icons", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(r["added"], json!([name]));
        placed.push(r["placed"].as_u64().unwrap());
    }
    let d = doc(&s);
    for name in &names {
        assert_eq!(d.symbol_nine_slice(name), None, "{name} should not carry 9-slice guides");
    }
    assert!(matches!(
        d.node(NodeId(placed[0])).map(|n| &n.kind),
        Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == "Sword"
    ));
}

#[test]
fn skill_icons_symbols_add_without_nine_slice() {
    let mut s = session();
    let lib = run(&mut s, "symbol.library", json!({"library": "skill-icons"}));
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Attack", "Defend", "Heal", "Buff", "Ult"]);
    let mut placed = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let r = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "skill-icons", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(r["added"], json!([name]));
        placed.push(r["placed"].as_u64().unwrap());
    }
    let d = doc(&s);
    for name in &names {
        assert_eq!(d.symbol_nine_slice(name), None, "{name} should not carry 9-slice guides");
    }
    assert!(matches!(
        d.node(NodeId(placed[0])).map(|n| &n.kind),
        Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == "Attack"
    ));
}

#[test]
fn map_markers_symbols_add_without_nine_slice() {
    let mut s = session();
    let lib = run(&mut s, "symbol.library", json!({"library": "map-markers"}));
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Pin", "Flag", "Crosshair", "Checkpoint"]);
    let mut placed = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let r = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "map-markers", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(r["added"], json!([name]));
        placed.push(r["placed"].as_u64().unwrap());
    }
    let d = doc(&s);
    for name in &names {
        assert_eq!(d.symbol_nine_slice(name), None, "{name} should not carry 9-slice guides");
    }
    assert!(matches!(
        d.node(NodeId(placed[0])).map(|n| &n.kind),
        Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == "Pin"
    ));
}

#[test]
fn weather_icons_library_lists_and_places() {
    let mut s = session();
    let lib = run(&mut s, "symbol.library", json!({"library": "weather-icons"}));
    let names: Vec<&str> = lib["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Sun", "Moon", "Cloud", "Rain", "Thunder", "Snow"]);
    let mut placed = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let r = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "weather-icons", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(r["added"], json!([name]));
        placed.push(r["placed"].as_u64().unwrap());
    }
    let d = doc(&s);
    for (i, name) in names.iter().enumerate() {
        assert_eq!(d.symbol_nine_slice(name), None, "{name} should not carry 9-slice guides");
        assert!(matches!(
            d.node(NodeId(placed[i])).map(|n| &n.kind),
            Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == *name
        ));
    }
}

#[test]
fn nature_icons_library_places_and_survives_save() {
    let mut s = session();
    let listed = run(&mut s, "symbol.libraries", json!({}));
    let entry = listed["libraries"].as_array().unwrap().iter().find(|l| l["id"] == "nature-icons").unwrap();
    assert_eq!((entry["name"].as_str(), entry["count"].as_u64()), (Some("Nature Icons"), Some(5)));
    let library = run(&mut s, "symbol.library", json!({"library": "nature-icons"}));
    let names: Vec<&str> = library["symbols"].as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Leaf", "Flower", "Tree", "Mountain", "Wave"]);
    for (i, name) in names.iter().enumerate() {
        let symbol = &library["symbols"][i];
        let size = symbol["size"].as_array().unwrap();
        assert_eq!(size.len(), 2, "{name}: width and height");
        assert!(size.iter().all(|n| n.as_f64().is_some_and(|n| n.is_finite() && n > 0.0)), "{name}");
        let added = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "nature-icons", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(added["added"], json!([name]));
        let id = NodeId(added["placed"].as_u64().unwrap());
        assert!(matches!(doc(&s).node(id).map(|n| &n.kind), Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == *name));
        assert_eq!(doc(&s).symbol_nine_slice(name), None);
    }
    let saved = run(&mut s, "symbol.saveLibrary", json!({"names": ["Leaf", "Flower", "Tree", "Mountain", "Wave"]}));
    let bytes = vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap();
    let reopened = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(reopened.symbols.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), names);
}

#[test]
fn media_controls_library_lists_and_places() {
    let mut s = session();
    let lib = run(&mut s, "symbol.library", json!({"library": "media-controls"}));
    let symbols = lib["symbols"].as_array().unwrap();
    assert_eq!(symbols.len(), 6, "media-controls must load with exactly 6 symbols");
    let names: Vec<&str> = symbols.iter().map(|x| x["name"].as_str().unwrap()).collect();
    assert_eq!(names, ["Play", "Pause", "Stop", "Skip Next", "Shuffle", "Repeat"]);
    let mut placed = Vec::new();
    for (i, name) in names.iter().enumerate() {
        let r = run(
            &mut s,
            "symbol.addFromLibrary",
            json!({"library": "media-controls", "name": name, "place": true, "x": 100.0 + 80.0 * i as f64, "y": 100.0}),
        );
        assert_eq!(r["added"], json!([name]));
        placed.push(r["placed"].as_u64().unwrap());
    }
    let d = doc(&s);
    for (i, name) in names.iter().enumerate() {
        assert_eq!(d.symbol_nine_slice(name), None, "{name} should not carry 9-slice guides");
        assert!(matches!(
            d.node(NodeId(placed[i])).map(|n| &n.kind),
            Some(NodeKind::SymbolInstance { symbol, .. }) if symbol == *name
        ));
        let sym = d.symbols.iter().find(|s| s.name == *name).expect("symbol exists in document");
        assert!(matches!(sym.art.kind, NodeKind::Path { .. }), "{name} art should be a path");
        if let NodeKind::Path { path, .. } = &sym.art.kind {
            assert!(!path.subpaths.is_empty(), "{name} path data must have subpaths");
            for sp in &path.subpaths {
                assert!(!sp.anchors.is_empty(), "{name} subpath must contain anchor points");
            }
        }
    }
}

#[test]
fn a_saved_library_reopens_and_its_symbols_join_another_document_in_one_step() {
    let dir = folder("user");
    let mut s = kit();
    s.symbol_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    // Saving the Badge brings the Star it nests, not Dots.
    let r = run(&mut s, "symbol.saveLibrary", json!({"user": true, "name": "Signs", "names": ["Badge"]}));
    assert_eq!((r["library"].as_str(), r["count"].as_u64()), (Some("user/Signs.vectorcraft"), Some(2)));
    let path = r["path"].as_str().unwrap().to_string();
    let list = run(&mut s, "symbol.libraries", json!({}));
    let user: Vec<&Value> = list["libraries"].as_array().unwrap().iter().filter(|l| l["category"] == "user").collect();
    assert_eq!(user.len(), 1);
    assert_eq!((user[0]["name"].as_str(), user[0]["count"].as_u64()), (Some("Signs"), Some(2)));
    // The file is a document: its symbols, no art.
    let bytes = std::fs::read(&path).unwrap();
    let saved = vectorcraft_format::load(&bytes).unwrap();
    assert_eq!(saved.symbols.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Star", "Badge"]);
    assert!(saved.layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())));
    // Loading the file gives that User Defined library.
    let r = run(&mut s, "symbol.loadLibrary", json!({ "path": path }));
    assert_eq!((r["library"].as_str(), r["name"].as_str()), (Some("user/Signs.vectorcraft"), Some("Signs")));

    // Into a new document: Badge and the Star in it, with Badge's registration, as one step.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let before = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": "Signs", "name": "Badge"}));
    assert_eq!((strs(&r["names"]), strs(&r["added"]), strs(&r["existing"])), (vec!["Badge"], vec!["Badge"], vec![]));
    assert_eq!(undo_len(&s), before + 1);
    assert_eq!(s.doc().unwrap().history.undo.last().unwrap().label, "Add to Symbols");
    assert_eq!(symbols(&s), ["Star", "Badge"]);
    assert_eq!(doc(&s).symbol_registration("Badge"), SymbolRegistration(0));
    let (_, lib) = cmd::symbollib::library(&s, "Signs").unwrap();
    assert_eq!(doc(&s).symbols, lib.doc.symbols);
    assert_eq!(doc(&s).unknown.get("symbolSizes").and_then(|m| m.get("Badge")), lib.doc.unknown.get("symbolSizes").and_then(|m| m.get("Badge")));
    assert_eq!(run(&mut s, "symbol.list", json!({}))["current"], "Badge");
    // Undo takes it all back.
    run(&mut s, "edit.undo", json!({}));
    assert!(symbols(&s).is_empty());
    run(&mut s, "edit.redo", json!({}));
    // Again: already there, so no step.
    let before = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": "user/Signs.vectorcraft", "names": ["Badge", "Star", "Badge"]}));
    assert_eq!((strs(&r["names"]), strs(&r["existing"])), (vec!["Badge", "Star"], vec!["Badge", "Star"]));
    assert_eq!((undo_len(&s), symbols(&s).len()), (before, 2));
    assert_eq!(run(&mut s, "symbol.list", json!({}))["current"], "Badge");
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_library_file_brings_patterns_renames_clashes_and_places_an_instance() {
    let dir = folder("file");
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Kit.vectorcraft");
    let mut s = kit();
    let r = run(&mut s, "symbol.saveLibrary", json!({"path": file.to_string_lossy()}));
    assert_eq!(r["count"].as_u64(), Some(3));
    let lib = run(&mut s, "symbol.loadLibrary", json!({"path": file.to_string_lossy()}));
    assert_eq!((lib["name"].as_str(), lib["count"].as_u64()), (Some("Kit"), Some(3)));
    let id = lib["library"].as_str().unwrap().to_string();
    assert!(id.starts_with("loaded/"));

    // A document with another "Star" of its own.
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(&mut s, "symbol.new", json!({"name": "Star"}));
    let mine = doc(&s).symbols[0].clone();
    let before = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": id, "names": ["Star", "Dots"], "place": true, "x": 30, "y": 40}));
    assert_eq!(undo_len(&s), before + 1, "adding and placing are one step");
    assert_eq!(strs(&r["names"]), ["Star 2", "Dots"]);
    assert_eq!(doc(&s).symbols[0], mine, "the document's own Star stays");
    // The pattern came along, with its swatch; the placed instance is the first one, selected.
    assert!(doc(&s).pattern("Dots").is_some() && doc(&s).swatch("Dots").is_some());
    let placed = NodeId(r["placed"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().selection.objects, [placed]);
    let NodeKind::SymbolInstance { symbol, .. } = &doc(&s).node(placed).unwrap().kind else { panic!("not an instance") };
    assert_eq!(symbol, "Star 2");
    let b = doc(&s).node(placed).unwrap().geometric_bounds().unwrap();
    assert!((b.center().x - 30.0).abs() < 0.01 && (b.center().y - 40.0).abs() < 0.01, "{b:?}");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(symbols(&s), ["Star"]);
    assert!(doc(&s).node(placed).is_none() && doc(&s).pattern("Dots").is_none());
    // Placing a symbol the document has still places (one step), without adding it again.
    run(&mut s, "edit.redo", json!({}));
    let before = undo_len(&s);
    let r = run(&mut s, "symbol.addFromLibrary", json!({"library": id, "name": "Dots", "place": true}));
    assert_eq!((undo_len(&s), strs(&r["existing"])), (before + 1, vec!["Dots"]));
    assert!(r["placed"].is_u64());
    assert!(s.execute("symbol.addFromLibrary", &json!({"library": id, "name": "Nope"})).is_err());
    let _ = std::fs::remove_dir_all(dir);
}

/// An instance here shows a symbol that the document lacks. A library symbol of that name comes in under a
/// numbered name, so the instance does not show it. The library symbol that it comes in with shows it under
/// its new name, and adding that one again adds nothing.
#[test]
fn a_library_symbol_takes_no_name_that_an_instance_gives_for_a_missing_one() {
    let mut s = kit();
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let lib = run(&mut s, "symbol.loadLibrary", json!({"dataBase64": b64, "name": "Kit.vectorcraft"}))["library"].clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    let own = NodeId(run(&mut s, "symbol.new", json!({"name": "Star"}))["id"].as_u64().unwrap());
    s.edit("Symbols", |d, _| {
        d.symbols.clear();
        Ok(())
    })
    .unwrap();
    let add = json!({"library": lib, "names": ["Badge"]});
    let r = run(&mut s, "symbol.addFromLibrary", add.clone());
    assert_eq!((strs(&r["added"]), symbols(&s)), (vec!["Badge"], vec!["Star 2".to_string(), "Badge".to_string()]), "{r}");
    let shown = |n: &vectorcraft_doc::Node| {
        let mut names = vec![];
        n.walk(&mut |n| {
            if let NodeKind::SymbolInstance { symbol, .. } = &n.kind {
                names.push(symbol.clone());
            }
        });
        names
    };
    let d = doc(&s);
    let badge = d.symbols.iter().find(|x| x.name == "Badge").unwrap();
    assert_eq!((shown(d.node(own).unwrap()), shown(&badge.art)), (vec!["Star".to_string()], vec!["Star 2".to_string()]));
    let steps = undo_len(&s);
    let again = run(&mut s, "symbol.addFromLibrary", add);
    assert_eq!((strs(&again["existing"]), symbols(&s).len(), undo_len(&s)), (vec!["Badge"], 2, steps), "{again}");
}

#[test]
fn other_documents_symbols_load_and_unreadable_files_are_errors() {
    let mut s = kit();
    // Another document's symbols load as a library, without its art.
    let b64 = run(&mut s, "document.serialize", json!({}))["dataBase64"].as_str().unwrap().to_string();
    let r = run(&mut s, "symbol.loadLibrary", json!({"dataBase64": b64, "name": "Poster.vectorcraft"}));
    assert_eq!((r["name"].as_str(), r["count"].as_u64()), (Some("Poster"), Some(3)));
    let (_, lib) = cmd::symbollib::library(&s, r["library"].as_str().unwrap()).unwrap();
    assert!(lib.doc.layers.iter().all(|l| l.children().is_none_or(|c| c.is_empty())));
    // So do an SVG's.
    let svg = r##"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="100" height="100"><defs><symbol id="dot" viewBox="0 0 10 10"><circle cx="5" cy="5" r="5"/></symbol></defs><use xlink:href="#dot" width="10" height="10"/></svg>"##;
    let r = run(&mut s, "symbol.loadLibrary", json!({"data": svg, "name": "Dots.svg"}));
    assert_eq!(r["count"].as_u64(), Some(1), "{r}");
    // Files that aren't documents, missing files and damaged native files are errors.
    assert!(s.execute("symbol.loadLibrary", &json!({"data": "hello", "name": "x.txt"})).is_err());
    assert!(s.execute("symbol.loadLibrary", &json!({"path": "/no/such/Library.vectorcraft"})).is_err());
    let dir = folder("bad");
    std::fs::create_dir_all(&dir).unwrap();
    let bad = dir.join("Broken.vectorcraft");
    std::fs::write(&bad, b"{\"format\": \"vectorcraft\", \"doc\": 7").unwrap();
    assert!(s.execute("symbol.loadLibrary", &json!({"path": bad.to_string_lossy()})).is_err());
    // A damaged file in the user folder isn't listed.
    s.symbol_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    let list = run(&mut s, "symbol.libraries", json!({}));
    assert!(list["libraries"].as_array().unwrap().iter().all(|l| l["category"] != "user"));
    s.symbol_libraries.set_user_dir(None);
    let _ = std::fs::remove_dir_all(dir);
    // Nothing to save, or no such symbol, is an error; a headless session has no user folder.
    assert!(s.execute("symbol.saveLibrary", &json!({"names": ["Nope"]})).is_err());
    assert!(s.execute("symbol.saveLibrary", &json!({"user": true})).is_err());
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    assert!(s.execute("symbol.saveLibrary", &json!({})).is_err());
    // Without a path the library comes back as the file's bytes.
    let mut s = kit();
    let r = run(&mut s, "symbol.saveLibrary", json!({"names": ["Star"]}));
    let bytes = vectorcraft_format::base64_decode(r["dataBase64"].as_str().unwrap()).unwrap();
    assert_eq!(vectorcraft_format::load(&bytes).unwrap().symbols.len(), 1);
}

/// A User Defined library whose file has a part that can't be used warns when one of its symbols is
/// added, also after the folder is listed again. A symbol the document has already adds nothing.
#[test]
fn a_symbol_of_a_user_library_that_lost_settings_warns_when_it_is_added() {
    let dir = folder("lost");
    std::fs::create_dir_all(&dir).unwrap();
    let mut s = kit();
    let saved = run(&mut s, "symbol.saveLibrary", json!({"names": ["Star"]}));
    let doc = vectorcraft_format::load(&vectorcraft_format::base64_decode(saved["dataBase64"].as_str().unwrap()).unwrap()).unwrap();
    let mut file: Value = serde_json::from_slice(&vectorcraft_format::save(&doc, false)).unwrap();
    file["document"]["symbols"][0]["art"]["mockup"] = json!({});
    std::fs::write(dir.join("Lost.vectorcraft"), serde_json::to_vec(&file).unwrap()).unwrap();
    s.symbol_libraries.set_user_dir(Some(dir.to_string_lossy().to_string()));
    run(&mut s, "symbol.libraries", json!({}));

    let note = vectorcraft_doc::lost::Lost { mockups: 1, ..Default::default() }.notes().concat();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let add = json!({"library": "user/Lost.vectorcraft", "name": "Star"});
    let r = run(&mut s, "symbol.addFromLibrary", add.clone());
    assert_eq!((strs(&r["added"]), r["warning"].as_str()), (vec!["Star"], Some(note.as_str())));
    let r = run(&mut s, "symbol.addFromLibrary", add);
    assert_eq!((strs(&r["existing"]), r["warning"].as_str()), (vec!["Star"], None));
    let _ = std::fs::remove_dir_all(dir);
}

/// `symbol.placeFromDocument` places another open document's symbol in the active document as
/// one undo step, with the symbol it nests, the pattern its art uses and its Symbol Options. A
/// second placement uses what the first added; the source document is left as it was; a symbol
/// of the active document itself is placed as it is; a closed document, a name the document does
/// not have and bad params are errors that change nothing.
#[test]
fn another_documents_symbol_is_added_and_placed_in_one_step() {
    let mut s = kit();
    let source = s.doc().unwrap().uid;
    let source_doc = s.doc().unwrap().doc.clone();
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let before = undo_len(&s);
    let r = run(&mut s, "symbol.placeFromDocument", json!({"sourceDocument": source, "name": "Badge", "x": 30, "y": 40}));
    assert_eq!(undo_len(&s), before + 1, "added and placed in one step");
    assert_eq!(r["name"], "Badge");
    let mut names = symbols(&s);
    names.sort();
    assert_eq!(names, ["Badge", "Star"], "the nested Star came along");
    assert_eq!(doc(&s).symbol_registration("Badge"), SymbolRegistration(0));
    let placed = NodeId(r["id"].as_u64().unwrap());
    assert_eq!(s.doc().unwrap().selection.objects, [placed]);
    let NodeKind::SymbolInstance { symbol, .. } = &doc(&s).node(placed).unwrap().kind else { panic!("not an instance") };
    assert_eq!(symbol, "Badge");
    let size = |d: &vectorcraft_doc::Document| d.unknown.get("symbolSizes").and_then(|m| m.get("Badge")).cloned();
    assert!(size(doc(&s)).is_some());
    assert_eq!(size(doc(&s)), size(&source_doc));
    // The Dots symbol brings its pattern and swatch.
    run(&mut s, "symbol.placeFromDocument", json!({"sourceDocument": source, "name": "Dots"}));
    assert!(doc(&s).pattern("Dots").is_some() && doc(&s).swatch("Dots").is_some());
    // Placed again, Badge is the one already added.
    let count = doc(&s).symbols.len();
    let r = run(&mut s, "symbol.placeFromDocument", json!({"sourceDocument": source, "name": "Badge"}));
    assert_eq!((r["name"].as_str(), doc(&s).symbols.len()), (Some("Badge"), count));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "edit.undo", json!({}));
    assert!(symbols(&s).is_empty() && doc(&s).pattern("Dots").is_none());
    // The active document's own symbol, by its uid: placed, nothing added.
    run(&mut s, "shape.rectangle", json!({"x": 0, "y": 0, "width": 10, "height": 10}));
    run(&mut s, "symbol.new", json!({"name": "Star"}));
    let own = s.doc().unwrap().uid;
    let before = undo_len(&s);
    let r = run(&mut s, "symbol.placeFromDocument", json!({"sourceDocument": own, "name": "Star", "x": 70, "y": 70}));
    assert_eq!((undo_len(&s), r["name"].as_str(), symbols(&s)), (before + 1, Some("Star"), vec!["Star".to_string()]));
    // Errors change nothing.
    let before = (undo_len(&s), doc(&s).clone());
    for p in [
        json!({"sourceDocument": source, "name": "Nope"}),
        json!({"sourceDocument": source}),
        json!({"name": "Star"}),
        json!({"sourceDocument": -1, "name": "Star"}),
        json!({"sourceDocument": "1", "name": "Star"}),
        json!({"sourceDocument": source, "name": "Star", "x": "10"}),
        json!({"sourceDocument": u64::MAX, "name": "Star"}),
    ] {
        assert!(s.execute("symbol.placeFromDocument", &p).is_err(), "{p}");
        assert_eq!((undo_len(&s), doc(&s)), (before.0, &before.1), "{p}");
    }
    // The source document is left as it was, and once it is closed its symbols are gone with it.
    assert!(s.set_active(0));
    assert_eq!(*s.doc().unwrap().doc, *source_doc);
    run(&mut s, "file.close", json!({"index": 0}));
    let e = s.execute("symbol.placeFromDocument", &json!({"sourceDocument": source, "name": "Star"})).unwrap_err();
    assert!(e.to_string().contains("no longer open"), "{e}");
}

/// A symbol dragged onto the canvas, from another document's Symbols panel or from a symbol
/// library, is stacked as Place Symbol Instance stacks it: in Draw Behind directly below the
/// selected object, or at the bottom of the current layer with nothing selected, in one undo step
/// with the symbol it adds. A locked layer refuses it with no edit.
#[test]
fn dropped_symbols_go_below_the_selection_in_draw_behind() {
    let mut s = kit();
    let source = s.doc().unwrap().uid;
    run(&mut s, "file.new", json!({"width": 100, "height": 100}));
    let rect =
        |s: &mut Session, x: f64| NodeId(run(s, "shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10}))["id"].as_u64().unwrap());
    let (a, b) = (rect(&mut s, 0.0), rect(&mut s, 20.0));
    let layer = doc(&s).layers[0].id;
    let kids = |s: &Session| doc(s).node(layer).unwrap().children().unwrap().iter().map(|c| c.id).collect::<Vec<_>>();
    run(&mut s, "view.drawMode", json!({"mode": "behind"}));
    let drops = [
        ("symbol.placeFromDocument", json!({"sourceDocument": source, "name": "Badge", "x": 30, "y": 40}), "id"),
        ("symbol.addFromLibrary", json!({"library": "basic shapes", "name": "Square", "place": true, "x": 30, "y": 40}), "placed"),
    ];
    for (cmd, p, key) in &drops {
        for (picked, at) in [(vec![b], 1), (vec![], 0)] {
            run(&mut s, "select.set", json!({"ids": picked.iter().map(|i| i.0).collect::<Vec<_>>()}));
            let before = undo_len(&s);
            let placed = NodeId(run(&mut s, cmd, p.clone())[*key].as_u64().unwrap());
            let mut want = vec![a, b];
            want.insert(at, placed);
            assert_eq!(kids(&s), want, "{cmd} {picked:?}");
            assert_eq!(undo_len(&s), before + 1, "{cmd}");
            assert_eq!(s.doc().unwrap().selection.objects, [placed]);
            run(&mut s, "edit.undo", json!({}));
            assert!(symbols(&s).is_empty(), "{cmd}: the undo takes the added symbol too");
        }
    }
    // A locked layer takes nothing.
    run(&mut s, "layer.setProps", json!({"id": layer.0, "locked": true}));
    let before = (undo_len(&s), doc(&s).clone());
    for (cmd, p, _) in &drops {
        assert!(s.execute(cmd, p).is_err(), "{cmd}");
        assert_eq!((undo_len(&s), doc(&s)), (before.0, &before.1), "{cmd}");
    }
}
