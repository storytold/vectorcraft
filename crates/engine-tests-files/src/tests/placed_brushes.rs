//! The brushes of a placed file in a copy saved for an older version and in Expand Appearance, where
//! the art of the file becomes art of the document.

use std::collections::HashMap;

use craft_geom::{Rect, shapes};
use serde_json::json;
use vectorcraft_brush::{Brush, BrushKind, Calligraphic};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::{Appearance, Document, Node, NodeId};
use vectorcraft_engine::Session;

use crate::tests_links::{Folder, place, session, write};

/// The round Calligraphic brush `name`, `size` points across.
fn nib(name: &str, size: f64) -> Brush {
    Brush { name: name.into(), kind: BrushKind::Calligraphic(Calligraphic { size, ..Default::default() }) }
}

/// Add a level line from `x0` to `x1` at `y`, 1 pt wide with the brush `brush`, to `doc`.
fn brushed(doc: &mut Document, brush: &str, (x0, x1): (f64, f64), y: f64) -> NodeId {
    let mut look = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some(brush.into());
    let line = Node::path(doc.alloc_id(), shapes::line((x0, y).into(), (x1, y).into()), look);
    doc.insert(doc.default_layer(), usize::MAX, line).unwrap()
}

/// A document with a 24 pt brush `Nib` and a line at y 40 that uses it, and a placed file with a line
/// at y 140 that uses its own 8 pt `Nib` and one at y 165 that uses its 6 pt `Pen`, a name the
/// document does not have. → the session, the placed file and the line.
fn two_nibs(dir: &Folder) -> (Session, NodeId, NodeId) {
    let src = dir.file("nibs.vectorcraft");
    let mut file = Document::new(100.0, 60.0);
    vectorcraft_brush::store(&mut file, &[nib("Nib", 8.0), nib("Pen", 6.0)]);
    brushed(&mut file, "Nib", (10.0, 90.0), 20.0);
    brushed(&mut file, "Pen", (10.0, 90.0), 45.0);
    write(&src, &vectorcraft_format::save_file(&file));
    let mut s = session();
    // The middle of the file goes to (200, 150).
    let placed = place(&mut s, &src);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    vectorcraft_brush::store(doc, &[nib("Nib", 24.0)]);
    let own = brushed(doc, "Nib", (100.0, 180.0), 40.0);
    (s, placed, own)
}

/// Saved for a version without placed files, the file becomes a group whose strokes keep the brushes
/// of the file, and the document's stroke keeps the document's.
#[test]
fn a_save_for_an_older_version_keeps_the_brushes_of_placed_files() {
    let dir = Folder::new("placed-brushes-older");
    let (mut s, ..) = two_nibs(&dir);
    let version = vectorcraft_format::PLACED_SINCE - 1;
    let out = s.execute("document.serialize", &json!({"format": "vectorcraft", "version": version})).unwrap();
    let data = vectorcraft_format::base64_decode(out["dataBase64"].as_str().unwrap()).unwrap();
    let saved = vectorcraft_format::load(&data).unwrap();
    assert!(!saved.has_placed());
    let sizes: HashMap<String, f64> = vectorcraft_brush::library(&saved)
        .into_iter()
        .filter_map(|b| if let BrushKind::Calligraphic(c) = b.kind { Some((b.name, c.size)) } else { None })
        .collect();
    let mut strokes = vec![];
    saved.walk(|n| {
        if let (Some(at), Some(brush)) = (n.geometric_bounds(), n.appearance.stroke().and_then(|st| st.brush.clone())) {
            let size = sizes.get(&brush).copied();
            strokes.push((at.y0.round(), brush, size));
        }
    });
    strokes.sort_by(|a, b| a.0.total_cmp(&b.0));
    let expected = [(40.0, "Nib", 24.0), (140.0, "Nib 2", 8.0), (165.0, "Pen", 6.0)];
    assert_eq!(strokes, expected.map(|(y, brush, size)| (y, brush.to_string(), Some(size))));
    let live = &s.doc().unwrap().doc;
    let names: Vec<String> = vectorcraft_brush::library(live).into_iter().map(|b| b.name).collect();
    assert_eq!(names, ["Nib"], "the document itself keeps its library");
}

/// Expand Appearance of a placed file with a Transform effect and of a brushed line draws each stroke
/// with the brush of its own library, in one undo step.
#[test]
fn expand_appearance_draws_a_placed_file_with_its_own_brushes() {
    let dir = Folder::new("placed-brushes-expand");
    let (mut s, placed, own) = two_nibs(&dir);
    s.execute("effect.apply", &json!({"ids": [placed.0], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    s.execute("effect.expandAppearance", &json!({"ids": [placed.0, own.0]})).unwrap();
    let mut drawn: Vec<Rect> = vec![];
    let mut brushed = 0;
    s.doc().unwrap().doc.walk(|n| {
        brushed += usize::from(n.appearance.stroke().is_some_and(|st| st.brush.is_some()));
        if n.path_data().is_some() && n.appearance.fill().is_some_and(|f| !f.paint.is_none()) {
            drawn.extend(n.geometric_bounds());
        }
    });
    drawn.sort_by(|a, b| a.center().y.total_cmp(&b.center().y));
    let sizes: Vec<(f64, f64)> = drawn.iter().map(|r| (r.center().y.round(), r.height().round())).collect();
    assert_eq!((sizes, brushed), (vec![(40.0, 24.0), (140.0, 8.0), (165.0, 6.0)], 0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.layers == before.layers, "one undo step takes the art back");
}
