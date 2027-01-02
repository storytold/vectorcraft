//! The brushes of a placed file in a copy saved for an older version and in Expand Appearance, where
//! the art of the file becomes art of the document.

use std::collections::HashMap;
use std::sync::Arc;

use craft_geom::{PathData, Point, Rect, shapes};
use serde_json::json;
use vectorcraft_brush::{ArtBrush, Brush, BrushKind, Calligraphic};
use vectorcraft_color::{Color, Paint};
use vectorcraft_doc::pattern::{PatternDef, pattern_paint};
use vectorcraft_doc::shaper::{EdgeEdit, SOURCES, ShaperSpec};
use vectorcraft_doc::{Appearance, Document, Effect, Node, NodeId};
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
    with_libraries(dir, nib("Nib", 24.0), |file| vectorcraft_brush::store(file, &[nib("Nib", 8.0), nib("Pen", 6.0)]))
}

/// The lines of [`two_nibs`] in a document with the one brush `own` and a placed file whose library
/// `library` fills.
fn with_libraries(dir: &Folder, own: Brush, library: impl FnOnce(&mut Document)) -> (Session, NodeId, NodeId) {
    let src = dir.file("nibs.vectorcraft");
    let mut file = Document::new(100.0, 60.0);
    library(&mut file);
    brushed(&mut file, "Nib", (10.0, 90.0), 20.0);
    brushed(&mut file, "Pen", (10.0, 90.0), 45.0);
    write(&src, &vectorcraft_format::save_file(&file));
    let mut s = session();
    // The middle of the file goes to (200, 150).
    let placed = place(&mut s, &src);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    vectorcraft_brush::store(doc, &[own]);
    let own = brushed(doc, "Nib", (100.0, 180.0), 40.0);
    (s, placed, own)
}

/// The strokes of the document of `s` saved for the version before placed files, from the top: their
/// y, their brush, and the size of the Calligraphic brush of that name in the file.
fn strokes_in_older_file(s: &mut Session) -> Vec<(f64, String, Option<f64>)> {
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
    strokes
}

/// The filled paths of the document of `s`, from the top.
fn filled(s: &Session) -> Vec<(Rect, PathData)> {
    let mut drawn = vec![];
    s.doc().unwrap().doc.walk(|n| {
        if let (Some(path), Some(at)) = (n.path_data(), n.geometric_bounds())
            && n.appearance.fill().is_some_and(|f| !f.paint.is_none())
        {
            drawn.push((at, path.clone()));
        }
    });
    drawn.sort_by(|a, b| a.0.center().y.total_cmp(&b.0.center().y));
    drawn
}

/// The middle and the height of each path of [`filled`], in whole points.
fn heights(s: &Session) -> Vec<(f64, f64)> {
    filled(s).iter().map(|(at, _)| (at.center().y.round(), at.height().round())).collect()
}

/// Give the placed file `placed` a Transform effect, so that Expand Appearance turns it into its art.
fn move_live(s: &mut Session, placed: NodeId) {
    s.execute("effect.apply", &json!({"ids": [placed.0], "item": null, "effect": "distort.transform", "params": {"moveH": 10}})).unwrap();
}

fn expand(s: &mut Session, ids: &[NodeId]) {
    let ids: Vec<u64> = ids.iter().map(|id| id.0).collect();
    s.execute("effect.expandAppearance", &json!({ "ids": ids })).unwrap();
}

/// Saved for a version without placed files, the file becomes a group whose strokes keep the brushes
/// of the file, and the document's stroke keeps the document's.
#[test]
fn a_save_for_an_older_version_keeps_the_brushes_of_placed_files() {
    let dir = Folder::new("placed-brushes-older");
    let (mut s, ..) = two_nibs(&dir);
    let strokes = strokes_in_older_file(&mut s);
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
    move_live(&mut s, placed);
    let before = s.doc().unwrap().doc.clone();
    expand(&mut s, &[placed, own]);
    let mut brushed = 0;
    s.doc().unwrap().doc.walk(|n| brushed += usize::from(n.appearance.stroke().is_some_and(|st| st.brush.is_some())));
    assert_eq!((heights(&s), brushed), (vec![(40.0, 24.0), (140.0, 8.0), (165.0, 6.0)], 0));
    s.execute("edit.undo", &json!({})).unwrap();
    assert!(s.doc().unwrap().doc.layers == before.layers, "one undo step takes the art back");
}

/// A stroke of a placed file whose library lacks its brush expands as the plain 1 pt stroke that the
/// canvas draws, also when the document has a brush of that name.
#[test]
fn expand_appearance_draws_a_plain_stroke_for_a_brush_the_placed_file_lacks() {
    let dir = Folder::new("placed-brushes-expand-lacking");
    let (mut s, placed, own) = with_libraries(&dir, nib("Nib", 24.0), |file| vectorcraft_brush::store(file, &[nib("Pen", 6.0)]));
    move_live(&mut s, placed);
    expand(&mut s, &[placed, own]);
    assert_eq!(heights(&s), [(40.0, 24.0), (140.0, 1.0), (165.0, 6.0)]);
}

/// Expand Appearance of a placed file with a Drop Shadow that the copies of a Transform effect carry: the
/// pattern and the brush that a Shaper group of the file keeps for an edge that no visible piece shows
/// join the document, and the group in each copy names them.
#[test]
fn expand_appearance_brings_in_what_a_shaper_group_keeps_with_each_copy() {
    let dir = Folder::new("placed-brushes-expand-kept");
    let src = dir.file("shaper.vectorcraft");
    let square = |id: NodeId, x: f64| {
        let look = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
        Node::path(id, shapes::rectangle(Rect::new(x, 10.0, x + 20.0, 30.0)), look)
    };
    let mut file = Document::new(100.0, 60.0);
    vectorcraft_brush::store(&mut file, &[nib("Nib", 8.0)]);
    let tile = square(file.alloc_id(), 0.0);
    file.patterns.push(PatternDef::new("Tile", vec![Arc::new(tile)]));
    let mut look = Appearance::basic(pattern_paint("Tile"), Paint::solid(Color::BLACK), 1.0);
    look.stroke_mut().unwrap().brush = Some("Nib".into());
    let edge = EdgeEdit { source: 0, sides: [vec![0], vec![]], anchor: Point::ZERO, erase: false, paint: Some(look) };
    let mut sources = Node::group(file.alloc_id(), vec![Arc::new(square(file.alloc_id(), 10.0))]);
    sources.name = Some(SOURCES.into());
    let mut shaper = Node::group(file.alloc_id(), vec![Arc::new(sources), Arc::new(square(file.alloc_id(), 10.0))]);
    shaper.extras_mut().shaper = Some(Box::new(ShaperSpec { edges: vec![edge], ..Default::default() }));
    let beside = square(file.alloc_id(), 60.0);
    for n in [shaper, beside] {
        file.insert(file.default_layer(), usize::MAX, n).unwrap();
    }
    write(&src, &vectorcraft_format::save_file(&file));

    let mut s = session();
    let placed = place(&mut s, &src);
    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    for (id, params) in [("stylize.dropShadow", json!({"blur": 2})), ("distort.transform", json!({"moveH": 150, "copies": 1}))] {
        doc.node_mut(placed).unwrap().appearance.effects.push(Effect { id: id.into(), params, visible: true });
    }
    expand(&mut s, &[placed]);

    let doc = &s.doc().unwrap().doc;
    let library = vectorcraft_brush::library(doc);
    let mut kept: Vec<Appearance> = vec![];
    doc.walk(|n| kept.extend(n.extras().shaper.iter().flat_map(|spec| spec.looks()).cloned()));
    // Whether the document has the pattern that each look names, and the size of the brush it names.
    let found = kept.iter().map(|look| {
        let Paint::Pattern { pattern, .. } = &look.fill().unwrap().paint else { panic!("a pattern") };
        let brush = look.stroke().unwrap().brush.as_deref().and_then(|name| library.iter().find(|b| b.name == name));
        let size = brush.and_then(|b| if let BrushKind::Calligraphic(c) = &b.kind { Some(c.size) } else { None });
        (doc.pattern(pattern).is_some(), size)
    });
    assert_eq!(found.collect::<Vec<_>>(), [(true, Some(8.0)); 2], "the original and its copy");
}

/// Saved for a version without placed files, such a stroke keeps its brush name, which is that of the
/// document's brush in the saved file. No brush of the file takes the name.
#[test]
fn a_save_for_an_older_version_keeps_the_name_of_a_brush_the_placed_file_lacks() {
    let dir = Folder::new("placed-brushes-older-lacking");
    let (mut s, ..) = with_libraries(&dir, nib("Nib", 24.0), |file| vectorcraft_brush::store(file, &[nib("Pen", 6.0)]));
    let expected = [(40.0, "Nib", 24.0), (140.0, "Nib", 24.0), (165.0, "Pen", 6.0)];
    assert_eq!(strokes_in_older_file(&mut s), expected.map(|(y, brush, size)| (y, brush.to_string(), Some(size))));
}

/// The art of the placed file's `Nib` uses a pattern of the file, so Expand Appearance draws its
/// stroke with the document's `Nib`. The random size of that brush starts from its name in the
/// document, whatever name the file keeps for its own.
#[test]
fn the_documents_brush_in_place_of_a_placed_files_keeps_its_own_random_values() {
    let mut drawn = vec![];
    for seed in ["Nib", "Elsewhere"] {
        let dir = Folder::new(&format!("placed-brushes-expand-seed-{seed}"));
        let varied = Calligraphic { size: 24.0, variation: [0.0, 0.0, 4.0], ..Default::default() };
        let own = Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(varied) };
        let (mut s, placed, _) = with_libraries(&dir, own, |file| {
            let square = |paint| Node::path(NodeId(0), shapes::rectangle(Rect::new(0.0, 0.0, 4.0, 4.0)), Appearance::basic(paint, Paint::None, 0.0));
            file.patterns.push(PatternDef::new("Squares", vec![Arc::new(square(Paint::solid(Color::BLACK)))]));
            let art = ArtBrush { art: square(pattern_paint("Squares")), ..Default::default() };
            vectorcraft_brush::store(file, &[Brush { name: "Nib".into(), kind: BrushKind::Art(art) }, nib("Pen", 6.0)]);
            file.unknown.insert(vectorcraft_brush::SEED_NAMES.into(), json!({ "Nib": seed }));
        });
        move_live(&mut s, placed);
        expand(&mut s, &[placed]);
        let (at, path) = filled(&s).remove(0);
        assert!((19.5..28.5).contains(&at.height()), "the document's nib, not the art of the file's brush: {} high", at.height());
        drawn.push(path);
    }
    assert_eq!(drawn[0], drawn[1]);
}
