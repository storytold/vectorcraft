//! The brushes of placed files in the editing data.

use std::collections::HashMap;

use vectorcraft_brush::BrushKind;
use vectorcraft_doc::Document;

use super::{AiEditingOptions, AiVersion, eps_editing_data, export_ai_editing, opts, private_data, writer};
use crate::brush_samples::{brushed, place, put, with_nibs};

/// For each brushed path of `doc`, from left to right: its left edge, its brush's name, and the size
/// of the Calligraphic brush of that name in the library.
fn brushed_paths(doc: &Document) -> Vec<(f64, String, Option<f64>)> {
    let sizes: HashMap<String, f64> = vectorcraft_brush::library(doc)
        .into_iter()
        .filter_map(|b| if let BrushKind::Calligraphic(c) = b.kind { Some((b.name, c.size)) } else { None })
        .collect();
    let mut found = vec![];
    doc.walk(|n| {
        if let (Some(bounds), Some(name)) = (n.geometric_bounds(), n.appearance.stroke().and_then(|s| s.brush.clone())) {
            let size = sizes.get(&name).copied();
            found.push((bounds.x0.round(), name, size));
        }
    });
    found.sort_by(|a, b| a.0.total_cmp(&b.0));
    found
}

/// A document with a 24 pt brush `Nib` and a path that uses it, over a placed file with a path that
/// uses its own 8 pt `Nib` and one that uses its 6 pt `Pen`, a name the document does not have.
fn sample_with_placed_nibs(key: &str) -> Document {
    let mut source = with_nibs(&[("Nib", 8.0), ("Pen", 6.0)]);
    let art = vec![brushed(&mut source, "Nib", 100.0), brushed(&mut source, "Pen", 200.0)];
    let mut doc = with_nibs(&[("Nib", 24.0)]);
    place(&mut doc, source, art, key);
    let own = brushed(&mut doc, "Nib", 20.0);
    put(&mut doc, own);
    doc
}

/// What [`sample_with_placed_nibs`] reads back as.
fn expected() -> [(f64, String, Option<f64>); 3] {
    [(20.0, "Nib".into(), Some(24.0)), (100.0, "Nib 2".into(), Some(8.0)), (200.0, "Pen".into(), Some(6.0))]
}

/// The strokes of a placed file read back with the brushes of that file, in the form of every
/// version, and those of the document with its own. A brush whose name the document uses for another
/// gets a number.
#[test]
fn the_strokes_of_a_placed_file_keep_its_brushes() {
    let doc = sample_with_placed_nibs("ai-editing-placed-nibs");
    for version in [AiVersion::Current, AiVersion::V14, AiVersion::V15, AiVersion::V16] {
        let (data, _) = private_data(&doc, &AiEditingOptions { version, ..opts() }).unwrap();
        assert_eq!(brushed_paths(&crate::ai_alone(&data.data).unwrap().0), expected(), "{version:?}");
    }
}

/// The data has no place for what a renamed brush's random values start from, so a brush with random
/// values that takes a number is warned about.
#[test]
fn a_numbered_brush_with_random_values_is_warned_about() {
    let varied = |variation: f64| {
        let nib = vectorcraft_brush::Calligraphic { size: 8.0, variation: [0.0, 0.0, variation], ..Default::default() };
        vectorcraft_brush::Brush { name: "Nib".into(), kind: BrushKind::Calligraphic(nib) }
    };
    for (own, variation, warned) in [("Nib", 4.0, true), ("Nib", 0.0, false), ("Other", 4.0, false)] {
        let mut source = with_nibs(&[]);
        vectorcraft_brush::store(&mut source, &[varied(variation)]);
        let art = vec![brushed(&mut source, "Nib", 100.0)];
        let mut doc = with_nibs(&[(own, 24.0)]);
        place(&mut doc, source, art, &format!("ai-editing-varied-{own}-{variation}"));
        let out = export_ai_editing(&doc, &opts()).unwrap();
        assert_eq!(out.warnings.iter().any(|w| w == writer::BRUSH_SEEDS), warned, "{own}, {variation}: {:?}", out.warnings);
    }
}

/// The notes in the art of a placed file's brush are left out with the warning that the document's own give.
#[test]
fn the_data_in_the_art_of_a_placed_files_brush_is_warned_about() {
    use craft_geom::{Rect, shapes};
    use vectorcraft_brush::{ArtBrush, Brush};
    use vectorcraft_doc::{Appearance, Node, NodeId};

    for noted in [false, true] {
        let mut tip = Node::path(NodeId(20), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 10.0)), Appearance::default_art());
        if noted {
            tip.edit_attrs(|a| a.note = "Tip".into());
        }
        let mut source = with_nibs(&[]);
        let ribbon = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art: tip, ..ArtBrush::default() }) };
        vectorcraft_brush::store(&mut source, &[ribbon]);
        let art = vec![brushed(&mut source, "Ribbon", 100.0)];
        let mut doc = with_nibs(&[("Nib", 24.0)]);
        place(&mut doc, source, art, &format!("ai-editing-noted-brush-{noted}"));
        let out = export_ai_editing(&doc, &opts()).unwrap();
        let warned = out.warnings.iter().any(|w| w == crate::object_data::NOT_IN_EDITING_DATA);
        assert_eq!(warned, noted, "with a note: {noted}, {:?}", out.warnings);
    }
}

/// So are the notes in the art of a placed file, on a layer and in the art of a symbol or of a brush.
#[test]
fn the_data_in_the_art_of_a_placed_file_is_warned_about() {
    use std::sync::Arc;

    use vectorcraft_brush::{ArtBrush, Brush};
    use vectorcraft_doc::Symbol;

    for (at, noted) in [("layer", false), ("layer", true), ("symbol", true), ("brush", false), ("brush", true)] {
        let mut source = with_nibs(&[("Nib", 8.0)]);
        let mut frame = brushed(&mut source, "Nib", 20.0);
        if noted {
            frame.edit_attrs(|a| a.note = "Cut twice".into());
        }
        let mut doc = with_nibs(&[]);
        let file = crate::brush_samples::placed(&mut doc, source, vec![frame], &format!("ai-editing-noted-file-{at}-{noted}"));
        match at {
            "layer" => put(&mut doc, file),
            "symbol" => doc.symbols.push(Symbol { dynamic: false, name: "Mark".into(), art: Arc::new(file) }),
            _ => {
                let ribbon = Brush { name: "Ribbon".into(), kind: BrushKind::Art(ArtBrush { art: file, ..ArtBrush::default() }) };
                vectorcraft_brush::store(&mut doc, &[ribbon]);
            }
        }
        let found = crate::object_data::has_object_data(&doc);
        assert_eq!(found, noted, "{at}, with a note: {noted}");
        if at == "layer" {
            let out = export_ai_editing(&doc, &opts()).unwrap();
            let warned = out.warnings.iter().any(|w| w == crate::object_data::NOT_IN_EDITING_DATA);
            assert_eq!(warned, noted, "{at}, with a note: {noted}, {:?}", out.warnings);
        }
    }
}

/// The editing copy that an EPS carries keeps them too.
#[test]
fn an_eps_editing_copy_keeps_the_brushes_of_placed_files() {
    let doc = sample_with_placed_nibs("eps-editing-placed-nibs");
    let region = doc.artboards[0].rect;
    let (editing, _) = eps_editing_data(&doc, &opts(), region).unwrap();
    let origin = craft_geom::Point::new(region.x0, region.y1);
    let options = crate::EpsOptions { region, origin, preview: crate::Preview::None, editing: Some(editing), ..Default::default() };
    let eps = crate::export(&doc, &options, None, None).unwrap();
    let read = crate::import_with(&eps.bytes, true).unwrap();
    assert_eq!(brushed_paths(&read.document), expected(), "{:?}", read.warnings);
}
