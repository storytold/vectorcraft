//! The warning about more than 30 bristle brush strokes in saving, printing and Flatten Transparency.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_color::Paint;
use vectorcraft_doc::appearance::AppearanceItem;
use vectorcraft_doc::shaper::SOURCES;
use vectorcraft_doc::{Appearance, Document, GraphDesign, Node, NodeId, NodeKind, OpacityMask, PatternDef, PatternEdit, Symbol};

use crate::cmd::bristle_strokes::{LIMIT, WARNING, warning};
use crate::*;

const BRISTLE: &str = "Bristle Round";

/// A document of `count` separate rectangles whose strokes have the brush `name` → their ids.
fn brushed(count: usize, name: &str) -> (Session, Vec<NodeId>) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let ids: Vec<u64> = (0..count)
        .map(|i| {
            let (x, y) = (10 + i % 10 * 20, 10 + i / 10 * 20);
            s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap()
        })
        .collect();
    s.execute("brush.apply", &json!({"name": name, "ids": ids})).unwrap();
    (s, ids.into_iter().map(NodeId).collect())
}

/// A document at the limit, which one more stroke takes past it, and the ids of its rectangles.
fn at_limit() -> (Document, Vec<NodeId>) {
    let (s, ids) = brushed(LIMIT, BRISTLE);
    let doc = document(&s);
    assert_eq!(warning(&doc), None);
    (doc, ids)
}

/// A copy of the open document, to change.
fn document(s: &Session) -> Document {
    Document::clone(&s.doc().unwrap().doc)
}

/// A copy of the object `id` with a new id.
fn copy(doc: &mut Document, id: NodeId) -> Node {
    let mut copy = doc.node(id).unwrap().clone();
    copy.id = doc.alloc_id();
    copy
}

/// Whether the reply `v` lists the warning once in `list`.
fn listed(v: &Value, list: &str) -> bool {
    let count = v[list].as_array().map_or(0, |list| list.iter().filter(|w| **w == WARNING).count());
    assert!(count <= 1, "{v}");
    count == 1
}

#[test]
fn a_document_warns_past_the_limit_of_strokes_with_a_brush_of_the_bristle_type() {
    let past = LIMIT + 1;
    let (s, _) = brushed(LIMIT, BRISTLE);
    assert_eq!(warning(&s.doc().unwrap().doc), None);
    let (mut s, ids) = brushed(past, BRISTLE);
    assert_eq!(warning(&s.doc().unwrap().doc), Some(WARNING));
    s.execute("brush.options", &json!({"name": BRISTLE, "newName": "Soft"})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert_eq!(doc.node(ids[0]).unwrap().appearance.stroke().unwrap().brush.as_deref(), Some("Soft"));
    assert_eq!(warning(doc), Some(WARNING), "a renamed bristle brush");
    s.execute("brush.new", &json!({"type": "calligraphic", "name": "Bristle-like"})).unwrap();
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    s.execute("brush.apply", &json!({"name": "Bristle-like", "ids": ids})).unwrap();
    assert_eq!(warning(&s.doc().unwrap().doc), None, "a calligraphic brush named as a bristle one");
}

/// Hidden objects, hidden strokes, lower strokes, opacity masks and type paths hold strokes that count;
/// a stroke without paint or width does not count, nor does a guide.
#[test]
fn every_painted_stroke_of_an_object_counts() {
    let (doc, ids) = at_limit();
    let stroke = AppearanceItem::Stroke(doc.node(ids[0]).unwrap().appearance.stroke().unwrap().clone());

    let mut two = doc.clone();
    two.node_mut(ids[0]).unwrap().appearance.items.push(stroke.clone());
    assert_eq!(warning(&two), Some(WARNING), "a second stroke on an object");
    for item in &mut two.node_mut(ids[0]).unwrap().appearance.items {
        if let AppearanceItem::Stroke(stroke) = item {
            stroke.visible = false;
        }
    }
    let object = two.node_mut(ids[1]).unwrap();
    (object.visible, object.locked) = (false, true);
    assert_eq!(warning(&two), Some(WARNING), "hidden strokes, and a hidden and locked object");
    for unpainted in [true, false] {
        let mut less = two.clone();
        let last = less.node_mut(ids[0]).unwrap().appearance.items.last_mut().unwrap();
        let AppearanceItem::Stroke(last) = last else { panic!("the added stroke is on top") };
        if unpainted {
            last.paint = Paint::None;
        } else {
            last.width = 0.0;
        }
        assert_eq!(warning(&less), None, "a stroke without paint ({unpainted}) or width");
    }
    let NodeKind::Path { guide, .. } = &mut two.node_mut(ids[2]).unwrap().kind else { panic!("a rectangle is a path") };
    *guide = true;
    assert_eq!(warning(&two), None, "a guide");

    let mut masked = doc.clone();
    let mask = copy(&mut masked, ids[0]);
    masked.node_mut(ids[1]).unwrap().extras_mut().mask = Some(OpacityMask::new(mask, true).into());
    assert_eq!(warning(&masked), Some(WARNING), "the art of an opacity mask");

    let (mut s, _) = brushed(LIMIT, BRISTLE);
    let area = json!({"x": 50, "y": 150, "area": {"width": 60, "height": 40}, "text": "Type"});
    let id = NodeId(s.execute("text.create", &area).unwrap()["id"].as_u64().unwrap());
    let mut typed = document(&s);
    assert_eq!(warning(&typed), None);
    let NodeKind::Text(text) = &mut typed.node_mut(id).unwrap().kind else { panic!("area type") };
    text.type_path_paint = Some(Box::new(Appearance { items: vec![stroke], ..Default::default() }));
    assert_eq!(warning(&typed), Some(WARNING), "the frame of area type");
}

/// The members of a compound shape keep strokes that it does not draw.
#[test]
fn a_compound_shape_counts_by_its_own_strokes() {
    let (mut s, ids) = brushed(LIMIT + 1, BRISTLE);
    assert_eq!(warning(&s.doc().unwrap().doc), Some(WARNING));
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    s.execute("object.compoundShape.make", &json!({"ids": ids})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.node(NodeId(ids[0])).unwrap().appearance.stroke().unwrap().brush.is_some(), "the member keeps its brush");
    assert_eq!(warning(doc), None);
}

/// Live Paint and Shaper groups keep the original paths beside the pieces they draw.
#[test]
fn live_paint_and_shaper_groups_count_the_pieces_they_draw() {
    let count = LIMIT / 2 + 1;
    let (mut s, ids) = brushed(count, BRISTLE);
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    let group = s.execute("livePaint.make", &json!({"ids": ids})).unwrap()["id"].as_u64().unwrap();
    let doc = &s.doc().unwrap().doc;
    let edges = vectorcraft_tools::builder::edges(doc.node(NodeId(group)).unwrap());
    let brushed = edges.iter().filter(|edge| edge.appearance.stroke().is_some_and(|stroke| stroke.brush.is_some())).count();
    assert!((count..=LIMIT).contains(&brushed), "{brushed} edges");
    assert_eq!(warning(doc), None);

    let (mut doc, ids) = at_limit();
    let original = copy(&mut doc, ids[0]);
    let mut kept = Node::group(doc.alloc_id(), vec![Arc::new(original)]);
    kept.name = Some(SOURCES.into());
    let id = doc.alloc_id();
    Arc::make_mut(&mut doc.layers[0]).children_mut().unwrap().push(Arc::new(Node::group(id, vec![Arc::new(kept)])));
    assert_eq!(warning(&doc), Some(WARNING), "a plain group");
    doc.node_mut(id).unwrap().extras_mut().shaper = Some(Box::default());
    assert_eq!(warning(&doc), None, "a Shaper group");
}

/// Mask editing shows the mask's art in a layer of its own, beside the mask that the object keeps.
#[test]
fn a_mask_being_edited_counts_once() {
    let (mut s, ids) = brushed(LIMIT, BRISTLE);
    let (object, mask) = (ids[LIMIT - 2].0, ids[LIMIT - 1].0);
    s.execute("transparency.makeOpacityMask", &json!({"ids": [object, mask]})).unwrap();
    s.execute("transparency.editOpacityMask", &json!({"id": object})).unwrap();
    let doc = &s.doc().unwrap().doc;
    assert!(doc.mask_edit.is_some());
    assert_eq!(warning(doc), None);
}

#[test]
fn definitions_count_once_and_the_pattern_being_edited_counts_as_its_tile() {
    let (doc, ids) = at_limit();

    let mut symbols = doc.clone();
    let art = copy(&mut symbols, ids[0]);
    symbols.symbols.push(Symbol { name: "Mark".into(), art: Arc::new(art), dynamic: false });
    assert_eq!(warning(&symbols), Some(WARNING), "a symbol's art");

    let mut designs = doc.clone();
    let art = copy(&mut designs, ids[0]);
    designs.graph_designs.push(GraphDesign { name: "Mark".into(), art: Arc::new(art) });
    assert_eq!(warning(&designs), Some(WARNING), "a graph design's art");

    // A document past the limit only when a symbol counts for each of its instances.
    let (mut s, rects) = brushed(LIMIT, BRISTLE);
    let symbol = s.execute("symbol.new", &json!({"name": "Mark", "ids": [rects[0].0]})).unwrap()["id"].as_u64().unwrap();
    let mut used = document(&s);
    let instance = copy(&mut used, NodeId(symbol));
    assert!(matches!(instance.kind, NodeKind::SymbolInstance { .. }));
    Arc::make_mut(&mut used.layers[0]).children_mut().unwrap().push(Arc::new(instance));
    assert_eq!(warning(&used), None, "two instances of one symbol");

    let mut patterns = doc;
    let art = copy(&mut patterns, ids[1]);
    patterns.patterns.push(PatternDef::new("Tile", vec![Arc::new(art)]));
    assert_eq!(warning(&patterns), Some(WARNING), "a pattern's art");
    patterns.pattern_edit = Some(PatternEdit { pattern: "Tile".into(), layer: patterns.layers[0].id, original: None });
    assert_eq!(warning(&patterns), None, "the edited pattern, whose tile art is in the layers");
}

#[test]
fn saves_and_print_jobs_return_the_warning_and_go_ahead() {
    let dir = vectorcraft_testkit::TempDir::new("bristle-strokes");
    for (count, warns) in [(LIMIT, false), (LIMIT + 1, true)] {
        let path = dir.join(format!("{count}.vectorcraft")).to_string_lossy().into_owned();
        let (mut s, _) = brushed(count, BRISTLE);
        for format in ["vectorcraft", "svg", "pdf"] {
            let r = s.execute("file.saveCopy", &json!({"format": format})).unwrap();
            assert!(r["dataBase64"].as_str().is_some_and(|data| !data.is_empty()));
            assert_eq!(listed(&r, "warnings"), warns, "{format}, {count} strokes: {}", r["warnings"]);
            // The status bar shows the first warning: what an SVG or PDF file loses.
            let first = r["warnings"][0].as_str().unwrap_or_default();
            assert_eq!(first.contains("keeps the artwork but not everything"), format != "vectorcraft", "{format}: {}", r["warnings"]);
        }
        let r = s.execute("file.saveCopy", &json!({"path": path})).unwrap();
        assert_eq!(listed(&r, "warnings"), warns, "a file, {count} strokes: {}", r["warnings"]);
        assert!(std::path::Path::new(&path).is_file());
        for (command, format) in [("print.preview", "pdf"), ("file.print", "pdf"), ("file.print", "postscript")] {
            let r = s.execute(command, &json!({"format": format})).unwrap();
            assert_eq!(listed(&r, "warnings"), warns, "{command} {format}, {count} strokes: {}", r["warnings"]);
            if command == "file.print" {
                assert!(r["dataBase64"].as_str().is_some_and(|data| !data.is_empty()), "{format}, {count} strokes");
            }
        }
    }
}

/// The status bar shows the first warning: an effect amount that a file's version can't hold comes
/// before the strokes, which lose nothing, in a file at a path and in one that comes back.
#[test]
fn what_an_older_version_loses_comes_before_the_strokes() {
    let dir = vectorcraft_testkit::TempDir::new("bristle-strokes-older");
    let (mut s, ids) = brushed(LIMIT + 1, BRISTLE);
    s.execute("effect.apply", &json!({"effect": "distort.puckerBloat", "params": {"amount": 150}, "item": null, "ids": [ids[0].0]})).unwrap();
    for p in [json!({"version": 4}), json!({"version": 4, "path": dir.join("older.vectorcraft")})] {
        let r = s.execute("file.saveCopy", &p).unwrap();
        assert!(r["warnings"][0].as_str().is_some_and(|w| w.contains("Pucker & Bloat")), "{p}: {}", r["warnings"]);
        assert!(listed(&r, "warnings"), "{p}: {}", r["warnings"]);
    }
}

/// The strokes of the whole document count, also those left out of the flattening; flattening that
/// changes nothing gives no warning.
#[test]
fn flatten_transparency_returns_the_warning_when_it_changes_the_document() {
    for (count, warns) in [(LIMIT, false), (LIMIT + 1, true)] {
        let (mut s, _) = brushed(count, BRISTLE);
        let id = s.execute("shape.rectangle", &json!({"x": 300, "y": 200, "width": 50, "height": 50})).unwrap()["id"].clone();
        s.execute("paint.setStroke", &json!({"none": true, "ids": [id]})).unwrap();
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id]})).unwrap();
        assert!(r.get("warning").is_none(), "opaque art is left as it is: {r}");
        s.execute("transparency.set", &json!({"opacity": 50, "ids": [id]})).unwrap();
        let r = s.execute("object.flattenTransparency", &json!({"ids": [id]})).unwrap();
        assert_eq!(listed(&r, "warningDetails"), warns, "{count} strokes: {r}");
        assert_eq!(r["warning"].as_str().is_some_and(|w| w.contains(WARNING)), warns, "{count} strokes: {r}");
    }
}
