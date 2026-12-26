//! Delete Unused Panel Items (`document.deleteUnused`): the unused graphic styles, symbols, brushes
//! and swatches go together, and the used ones stay.

use serde_json::{Value, json};

use crate::*;

const DELETE_UNUSED: &str = "document.deleteUnused";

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

/// A selected 10 pt square at `x` without a stroke, filled with `fill` (`paint.setFill` params).
fn square(s: &mut Session, x: f64, fill: Value) -> Value {
    let id = run(s, "shape.rectangle", json!({"x": x, "y": 0, "width": 10, "height": 10}))["id"].clone();
    run(s, "select.set", json!({"ids": [id]}));
    run(s, "paint.setFill", fill);
    run(s, "paint.setStroke", json!({"none": true}));
    id
}

fn styles(s: &Session) -> Vec<&str> {
    doc(s).graphic_styles.iter().map(|g| g.name.as_str()).collect()
}

fn symbols(s: &Session) -> Vec<&str> {
    doc(s).symbols.iter().map(|x| x.name.as_str()).collect()
}

fn brushes(s: &Session) -> Vec<String> {
    vectorcraft_brush::library(doc(s)).into_iter().map(|b| b.name).collect()
}

fn swatches(s: &Session) -> Vec<&str> {
    doc(s).swatches_iter().map(|w| w.name.as_str()).collect()
}

#[test]
fn used_items_stay_and_one_undo_brings_every_unused_one_back() {
    let mut s = session();
    square(&mut s, 0.0, json!({"color": "#123456"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Worn"}));
    square(&mut s, 20.0, json!({"color": "#654321"}));
    run(&mut s, "symbol.new", json!({"name": "Placed"}));
    square(&mut s, 40.0, json!({"color": "#654321"}));
    let gone = run(&mut s, "symbol.new", json!({"name": "Loose"}))["id"].clone();
    run(&mut s, "edit.clear", json!({"ids": [gone]}));
    square(&mut s, 60.0, json!({"color": "#654321"}));
    run(&mut s, "brush.apply", json!({"name": "6 pt. Flat"}));
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    square(&mut s, 80.0, json!({"swatch": "Teal"}));
    run(&mut s, "symbol.setCurrent", json!({"name": "Loose"}));
    run(&mut s, "brush.setCurrent", json!({"name": "Charcoal"}));
    for (list, unused) in [(styles(&s), "Sunshine"), (symbols(&s), "Loose"), (swatches(&s), "Orange")] {
        assert!(list.contains(&unused), "{unused}: {list:?}");
    }
    assert!(brushes(&s).contains(&"Charcoal".to_string()));

    let (before, undo) = (doc(&s).clone(), undo_len(&s));
    let deleted = run(&mut s, DELETE_UNUSED, json!({}));
    assert_eq!(styles(&s), [vectorcraft_doc::DEFAULT_GRAPHIC_STYLE, "Worn"]);
    assert_eq!(symbols(&s), ["Placed"]);
    assert_eq!(brushes(&s), ["6 pt. Flat"]);
    let left = swatches(&s);
    assert!(left.contains(&"[None]") && left.contains(&"Teal"), "{left:?}");
    assert!(!left.contains(&"Orange") && !left.contains(&"Sunset"), "{left:?}");
    assert_eq!(run(&mut s, "swatch.unused", json!({}))["names"], json!([]));
    assert_eq!(vectorcraft_brush::current(doc(&s)), None, "the current brush is gone");
    assert_eq!(doc(&s).unknown.get("currentSymbol"), None, "the current symbol is gone");
    assert_eq!(doc(&s).layers, before.layers, "the art stays as it is");
    let after = doc(&s).clone();
    let count =
        |d: &vectorcraft_doc::Document| (d.graphic_styles.len(), d.symbols.len(), vectorcraft_brush::library(d).len(), d.swatches_iter().count());
    let (was, is) = (count(&before), count(&after));
    let gone = json!({"graphicStyles": was.0 - is.0, "symbols": was.1 - is.1, "brushes": was.2 - is.2, "swatches": was.3 - is.3});
    assert_eq!(deleted, gone);

    assert_eq!(undo_len(&s), undo + 1, "one undo step");
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(*doc(&s), before, "Undo brings all four kinds back");
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(*doc(&s), after);

    let undo = undo_len(&s);
    assert_eq!(run(&mut s, DELETE_UNUSED, json!({})), json!({"graphicStyles": 0, "symbols": 0, "brushes": 0, "swatches": 0}));
    assert_eq!(undo_len(&s), undo, "nothing left to delete: no undo step");
}

#[test]
fn an_item_only_an_unused_item_uses_goes_too() {
    let mut s = session();
    // Stamped is placed only in the art of the brush Stamp, and Stamp paints no stroke. Stamped's
    // own art holds the only stroke of the brush Charcoal and the only paint of the swatch Teal.
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    square(&mut s, 0.0, json!({"swatch": "Teal"}));
    run(&mut s, "brush.apply", json!({"name": "Charcoal"}));
    let id = run(&mut s, "symbol.new", json!({"name": "Stamped"}))["id"].clone();
    run(&mut s, "brush.new", json!({"type": "art", "name": "Stamp", "ids": [id]}));
    run(&mut s, "edit.clear", json!({"ids": [id]}));
    assert_eq!(run(&mut s, "symbol.unused", json!({}))["names"], json!([]), "Stamp's art places Stamped");
    run(&mut s, DELETE_UNUSED, json!({}));
    assert_eq!(symbols(&s), Vec::<&str>::new());
    assert_eq!(brushes(&s), Vec::<String>::new());
    assert!(!swatches(&s).contains(&"Teal"), "{:?}", swatches(&s));
}

/// What a stroke's brush, a line of type, a placed symbol or a hidden piece of a Shaper group needs is
/// in use, in the panels' Select All Unused too.
#[test]
fn items_the_art_shows_through_another_item_stay() {
    let mut s = session();
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    let tip = square(&mut s, 0.0, json!({"swatch": "Teal"}));
    run(&mut s, "brush.new", json!({"type": "art", "name": "Stamp", "ids": [tip]}));
    run(&mut s, "edit.clear", json!({"ids": [tip]}));
    square(&mut s, 20.0, json!({"color": "#123456"}));
    run(&mut s, "brush.apply", json!({"name": "Stamp"}));

    square(&mut s, 40.0, json!({"color": "#123456"}));
    let mark = run(&mut s, "symbol.new", json!({"name": "Mark"}))["id"].clone();
    run(&mut s, "edit.clear", json!({"ids": [mark]}));
    let text = run(&mut s, "text.create", json!({"x": 20, "y": 100, "text": "Ink"}))["id"].clone();
    run(&mut s, "text.insertInline", json!({"id": text, "at": 1, "symbol": "Mark"}));

    square(&mut s, 60.0, json!({"color": "#123456"}));
    run(&mut s, "graphicStyle.new", json!({"name": "Worn"}));
    run(&mut s, "symbol.new", json!({"name": "Badge"}));

    let brush = |s: &Session| vectorcraft_brush::library(doc(s)).into_iter().find(|b| b.name == "Stamp");
    let before = brush(&s);
    run(&mut s, DELETE_UNUSED, json!({}));
    assert!(swatches(&s).contains(&"Teal"), "the brush's art is painted with it: {:?}", swatches(&s));
    assert_eq!((brushes(&s), brush(&s)), (vec!["Stamp".to_string()], before));
    assert_eq!(symbols(&s), ["Mark", "Badge"], "the type shows Mark");
    assert_eq!(styles(&s), [vectorcraft_doc::DEFAULT_GRAPHIC_STYLE, "Worn"], "Badge's art is linked to Worn");
    for query in ["graphicStyle.unused", "symbol.unused", "brush.unused", "swatch.unused"] {
        let names = run(&mut s, query, json!({}))["names"].clone();
        assert!(["Teal", "Stamp", "Mark", "Badge", "Worn"].iter().all(|n| !names.as_array().unwrap().contains(&json!(n))), "{query}: {names}");
    }
}

#[test]
fn a_swatch_a_hidden_shaper_edge_has_stays() {
    use vectorcraft_doc::{AppearanceItem, shaper::EdgeEdit};
    let mut s = session();
    run(&mut s, "swatch.edit", json!({"name": "Teal", "global": true}));
    let first = run(&mut s, "shape.rectangle", json!({"x": 20, "y": 20, "width": 100, "height": 100}))["id"].as_u64().unwrap();
    run(&mut s, "shape.rectangle", json!({"x": 70, "y": 20, "width": 100, "height": 100}));
    let teal = doc(&s).swatches_iter().find(|w| w.name == "Teal").and_then(|w| w.paint.color()).unwrap();
    let mut look = (*doc(&s).node(NodeId(first)).unwrap().appearance).clone();
    look.items.iter_mut().for_each(|it| {
        if let AppearanceItem::Stroke(stroke) = it {
            stroke.paint = vectorcraft_color::Paint::Solid { color: teal, swatch: Some("Teal".into()), tint: 1.0 };
        }
    });
    let group = run(&mut s, "shaper.scribble", json!({"points": [[45, 40], [95, 55], [50, 70], [145, 85]]}))["id"].as_u64().unwrap();
    assert!(run(&mut s, "swatch.unused", json!({}))["names"].as_array().unwrap().contains(&json!("Teal")));
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(NodeId(group)).unwrap();
    n.extras_mut().shaper.as_mut().unwrap().edges.push(EdgeEdit {
        source: 0,
        sides: [vec![], vec![]],
        anchor: craft_geom::Point::new(0.5, 0.5),
        erase: false,
        paint: Some(look),
    });
    run(&mut s, DELETE_UNUSED, json!({}));
    assert!(swatches(&s).contains(&"Teal"), "{:?}", swatches(&s));
    assert!(!swatches(&s).contains(&"Orange"), "{:?}", swatches(&s));
}

/// A tone of a Duotone effect prints with its swatch, and a tint swatch that stays for art of its
/// color keeps the global swatch it is a tint of.
#[test]
fn swatches_an_effect_or_a_used_tint_swatch_names_stay() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff6600", "spot": true}));
    square(&mut s, 0.0, json!({"color": "#808080"}));
    let tones = json!([{"color": "#ff6600", "swatch": "Ink"}]);
    run(&mut s, "effect.apply", json!({"effect": "addon.color.duotone", "params": {"tones": tones}}));
    run(&mut s, "swatch.new", json!({"name": "Base", "color": "#003366", "global": true}));
    run(&mut s, "swatch.new", json!({"name": "Light", "swatch": "Base", "tint": 40}));
    let light = doc(&s).swatches_iter().find(|w| w.name == "Light").unwrap().clone();
    assert_eq!(light.tint_of().map(|(base, _)| base), Some("Base"));
    let id = NodeId(square(&mut s, 20.0, json!({"color": "#808080"})).as_u64().unwrap());
    let n = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap();
    for item in n.appearance.items.iter_mut() {
        if let vectorcraft_doc::AppearanceItem::Fill(fill) = item {
            fill.paint = vectorcraft_color::Paint::solid(light.paint.color().unwrap());
        }
    }
    run(&mut s, DELETE_UNUSED, json!({}));
    assert!(["Ink", "Base"].iter().all(|n| swatches(&s).contains(n)), "{:?}", swatches(&s));
    assert_eq!(doc(&s).swatches_iter().find(|w| w.name == "Light"), Some(&light), "still a tint of Base");
    assert!(!swatches(&s).contains(&"Orange"), "{:?}", swatches(&s));
}

/// The swatch picked for a fold line role stays before any line has the role, and spot swatches stay
/// while a linked image shows its preview, since the plates of its file are not known.
#[test]
fn swatches_a_fold_line_role_or_an_unread_link_can_need_stay() {
    let mut s = session();
    run(&mut s, "swatch.new", json!({"name": "Die", "color": "#ff0066", "global": true}));
    run(&mut s, "addon.packaging.setRoleSwatch", json!({"role": "cut", "swatch": "Die"}));
    run(&mut s, "swatch.new", json!({"name": "Ink", "color": "#ff6600", "spot": true}));
    let dir = vectorcraft_testkit::TempDir::new("unused-link");
    let png = dir.join("pic.png");
    std::fs::write(&png, crate::tests_links::png(2, 2, crate::tests_links::RED)).unwrap();
    run(&mut s, "file.place", json!({"path": png.to_string_lossy()}));
    let unused = run(&mut s, "swatch.unused", json!({}))["names"].clone();
    assert!(unused.as_array().unwrap().contains(&json!("Ink")), "the file has been read: {unused}");
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for blob in d.images.values_mut() {
        blob.proxy = Some(blob.bytes.clone());
    }
    run(&mut s, DELETE_UNUSED, json!({}));
    assert!(["Die", "Ink"].iter().all(|n| swatches(&s).contains(n)), "{:?}", swatches(&s));
    assert!(!swatches(&s).contains(&"Orange"), "{:?}", swatches(&s));
}

/// An entry of the stored brushes that can't be read as a brush stays as it is stored, and a brush
/// numbered because another has its name keeps its number when the other goes.
#[test]
fn stored_brushes_that_stay_keep_their_entries_and_names() {
    let mut s = session();
    let nib = |size: f64| json!({"name": "Nib", "type": "calligraphic", "size": size, "later": true});
    let unknown = json!({"name": "Mist", "type": "from a later version", "density": 3});
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.unknown.insert(vectorcraft_brush::DOC_KEY.into(), json!([nib(3.0), unknown, nib(9.0)]));
    assert_eq!(brushes(&s), ["Nib", "Nib 2"]);
    square(&mut s, 0.0, json!({"color": "#123456"}));
    run(&mut s, "brush.apply", json!({"name": "Nib 2"}));
    assert_eq!(run(&mut s, DELETE_UNUSED, json!({}))["brushes"], 1);
    let mut kept = nib(9.0);
    kept["name"] = json!("Nib 2");
    assert_eq!(doc(&s).unknown.get(vectorcraft_brush::DOC_KEY), Some(&json!([unknown, kept])));
}

#[test]
fn an_unused_swatch_with_a_color_groups_name_leaves_the_group() {
    let mut s = session();
    run(&mut s, "swatch.newGroup", json!({"name": "Mine", "colors": ["#102030", "#405060"], "keepModel": true}));
    run(&mut s, "swatch.new", json!({"name": "Twin", "color": "#708090"}));
    square(&mut s, 0.0, json!({"color": "#102030"}));
    // Commands give a new swatch a free name; an opened file can hold the same name twice.
    let d = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    d.swatches.iter_mut().find(|w| w.name == "Twin").unwrap().name = "Mine".into();
    run(&mut s, DELETE_UNUSED, json!({}));
    let group = |s: &Session, name: &str| doc(s).swatch_groups.iter().find(|g| g.name == name).map(|g| g.swatches.len());
    assert_eq!(group(&s, "Mine"), Some(1), "the group keeps its swatch in use");
    assert!(!doc(&s).swatches.iter().any(|w| w.name == "Mine"));
    assert_eq!(group(&s, "Brights"), Some(0), "a color group left empty stays");
}

#[test]
fn delete_unused_is_refused_while_a_symbol_or_pattern_is_edited() {
    let mut s = session();
    square(&mut s, 0.0, json!({"color": "#123456"}));
    let id = run(&mut s, "symbol.new", json!({"name": "Mark"}))["id"].clone();
    run(&mut s, "edit.clear", json!({"ids": [id]}));
    let refused = |s: &mut Session| {
        let before = doc(s).clone();
        let error = s.execute(DELETE_UNUSED, &json!({})).unwrap_err().to_string();
        assert!(error.contains("finish editing the symbol or pattern first"), "{error}");
        assert_eq!(*doc(s), before);
    };
    run(&mut s, "symbol.edit", json!({"name": "Mark"}));
    refused(&mut s);
    run(&mut s, "symbol.exitEditing", json!({}));
    square(&mut s, 20.0, json!({"color": "#123456"}));
    run(&mut s, "object.pattern.make", json!({"name": "Dots", "width": 20, "height": 20}));
    refused(&mut s);
    run(&mut s, "object.pattern.done", json!({}));
    run(&mut s, DELETE_UNUSED, json!({}));
    assert_eq!(symbols(&s), Vec::<&str>::new());
}
