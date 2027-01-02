//! A command that leaves the document as it was records no undo step: the undo and redo steps and the
//! saved state stay as they are.

use std::sync::Arc;

use serde_json::{Value, json};
use vectorcraft_doc::{Node, NodeId, SavedSelection};

use crate::*;

include!("../../../engine/src/tests/support/step_subjects.rs");

/// How many undo and redo steps the document has.
fn steps(s: &Session) -> (usize, usize) {
    let h = &s.doc().unwrap().history;
    (h.undo.len(), h.redo.len())
}

/// The object `command` made, which it leaves selected.
fn made(s: &mut Session, command: &str, p: Value) -> NodeId {
    run(s, command, p);
    s.doc().unwrap().selection.objects[0]
}

/// Renames the first artboard as typing in progress, which the next edit ends, and returns the document with it.
fn type_a_name(s: &mut Session) -> Arc<Document> {
    s.begin_interaction("Typing").unwrap();
    s.preview("artboard.rename", &json!({"index": 0, "name": "Typed"})).unwrap();
    s.doc().unwrap().doc.clone()
}

/// Typing that a command ends keeps its undo step. The command adds one of its own only when it changes the
/// document, and the session tells which of the two the newest step is.
#[test]
fn typing_ended_by_a_command_keeps_its_step() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    let mirror = made(&mut s, "object.repeat.mirror", json!({}));
    select(&mut s, &[mirror]);
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    for (command, unchanged, newest) in [("object.repeat.mirror", true, "Typing"), ("object.repeat.grid", false, "Grid Repeat")] {
        let typed = type_a_name(&mut s);
        run(&mut s, command, json!({}));
        let added = if unchanged { 1 } else { 2 };
        assert_eq!(steps(&s), (count.0 + added, 0), "{command}");
        assert_eq!(last(&s).0, newest);
        let st = s.doc().unwrap();
        assert_eq!((st.last_edit_unchanged(), st.doc == typed), (unchanged, unchanged), "{command}");
        for _ in 0..added {
            run(&mut s, "edit.undo", json!({}));
        }
        assert!(s.doc().unwrap().same_content(&before), "{command}");
    }
}

/// An SVG filter put in the place of the same filter changes no art. The default filter's copy that it adds to the
/// document is an undo step of its own, apart from typing the command ended.
#[test]
fn an_unchanged_svg_filter_does_not_join_its_copy_to_the_typing() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    let name = vectorcraft_render::effects::svg_filter::defaults::DEFAULT_FILTERS[0].name;
    run(&mut s, "svgFilter.apply", json!({ "name": name }));
    s.edit("Remove", |d, _| {
        d.svg_filters.clear();
        Ok(())
    })
    .unwrap();
    let count = steps(&s);
    let typed = type_a_name(&mut s);
    run(&mut s, "svgFilter.apply", json!({"name": name, "index": 0}));
    assert_eq!(s.doc().unwrap().doc.svg_filters.len(), 1);
    assert_eq!((steps(&s), last(&s).0.as_str()), ((count.0 + 2, 0), "SVG Filter"));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc, typed, "Undo of the filter keeps the typing");
}

/// Commands that change artboards, guides, layers, the document's setup or its metadata record a step, run alone
/// and as a preview.
#[test]
fn a_command_that_changes_only_document_settings_records_a_step() {
    let mut s = session();
    let layer = s.doc().unwrap().doc.layers[0].id.0;
    let cases = [
        ("artboard.rename", json!({"index": 0, "name": "Cover"})),
        ("artboard.setProps", json!({"index": 0, "locked": true})),
        ("guide.add", json!({"vertical": true, "pos": 50})),
        ("layer.setProps", json!({"id": layer, "name": "Ink"})),
        ("layer.setProps", json!({"id": layer, "locked": true})),
        ("document.setUnits", json!({"units": "Millimeters"})),
        ("document.setup", json!({"bleed": 9})),
        ("document.setRulerOrigin", json!({"x": 5, "y": 6})),
        ("document.rasterEffectsSettings", json!({"resolution": 300})),
        ("file.info", json!({"title": "Poster"})),
    ];
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    for (command, params) in cases {
        for previewed in [false, true] {
            if previewed {
                s.begin_interaction("Preview").unwrap();
                s.preview(command, &params).unwrap();
                s.commit_interaction().unwrap();
            } else {
                run(&mut s, command, params.clone());
            }
            assert_eq!(steps(&s), (count.0 + 1, 0), "{command} {params}, previewed: {previewed}");
            run(&mut s, "edit.undo", json!({}));
            assert!(s.doc().unwrap().same_content(&before), "{command} {params}, previewed: {previewed}");
        }
    }
}

/// An edit of one part of the document.
type Edit = fn(&mut Document);
/// An [`Edit`] that holds art or an object's ID.
type ArtEdit = Box<dyn Fn(&mut Document)>;

/// An edit of any one of these parts of the document records a step. What the end of an edit reads from the art again,
/// such as whether the document holds dimensions, is not among them.
#[test]
fn an_edit_of_any_part_of_the_document_records_a_step() {
    use serde_json::from_value;
    use vectorcraft_doc::{CanvasKind, ColorMode, GraphDesign, ImageBlob, RulerMode, Slice, Symbol, Unit, dimension::DimensionMeasurement};

    let art = || Arc::new(Node::group(NodeId(0), vec![]));
    let mut s = session();
    let square = rect(&mut s, 10.0);
    // The parts that hold art or an object's ID, which a plain function below cannot make.
    let edits: [(&str, ArtEdit); _] = [
        ("symbols", Box::new(move |d| d.symbols.push(Symbol { name: "S".into(), art: art(), dynamic: false }))),
        ("graph designs", Box::new(move |d| d.graph_designs.push(GraphDesign { name: "G".into(), art: art() }))),
        ("saved selections", Box::new(move |d| d.saved_selections.push(SavedSelection { name: "S".into(), objects: vec![square] }))),
        ("assets", Box::new(move |d| d.assets.push(from_value(json!({"id": 1, "name": "A", "nodes": [square.0]})).unwrap()))),
        ("open layers", Box::new(move |d| d.layers_open = Some(vec![square]))),
        ("object", Box::new(move |d| d.node_mut(square).unwrap().name = Some("Square".into()))),
    ];
    let parts: [(&str, Edit); _] = [
        ("version", |d| d.version += 1),
        ("title", |d| d.title.push('x')),
        ("template", |d| d.template = !d.template),
        ("units", |d| d.units = Unit::Q),
        ("dimension measurement", |d| d.dimension_measurement = Some(DimensionMeasurement::from_options(&Default::default()))),
        ("ruler origin", |d| d.ruler_origin.x += 5.0),
        ("rulers", |d| d.rulers = if d.rulers == RulerMode::Global { RulerMode::Artboard } else { RulerMode::Global }),
        ("artboard ruler origins", |d| {
            d.artboard_ruler_origins.insert(d.artboards[0].id, craft_geom::Vec2::new(1.0, 2.0));
        }),
        ("color mode", |d| d.color_mode = ColorMode::Cmyk),
        ("normal type color", |d| d.normal_char_default_color = Some(Color::WHITE)),
        ("canvas", |d| d.canvas = CanvasKind::Infinite),
        ("canvas center", |d| d.canvas_center = Some(craft_geom::Point::new(7.0, 8.0))),
        ("artboard name", |d| d.artboards[0].name.push('x')),
        ("artboard size", |d| d.artboards[0].rect.x1 += 1.0),
        ("artboard lock", |d| d.artboards[0].locked = true),
        ("artboard center mark", |d| d.artboards[0].show_center_mark = true),
        ("artboard color", |d| d.artboards[0].color = Some(Color::BLACK)),
        ("layer name", |d| Arc::make_mut(&mut d.layers[0]).name = Some("Ink".into())),
        ("layer visibility", |d| Arc::make_mut(&mut d.layers[0]).visible = false),
        ("layer lock", |d| Arc::make_mut(&mut d.layers[0]).locked = true),
        ("swatches", |d| d.swatches.truncate(1)),
        ("swatch groups", |d| d.swatch_groups.push(from_value(json!({"name": "G", "swatches": []})).unwrap())),
        ("tint sources", |d| {
            let source = vectorcraft_color::gradient::TintSource { shown: Color::BLACK, ink: Color::WHITE };
            d.tint_sources.insert("T".into(), source);
        }),
        ("graphic styles", |d| d.graphic_styles.truncate(1)),
        ("materials", |d| d.materials.push(from_value(json!({"name": "M", "surface": {}})).unwrap())),
        ("character styles", |d| d.char_styles.push(from_value(json!({"name": "C"})).unwrap())),
        ("paragraph styles", |d| d.para_styles.push(from_value(json!({"name": "P"})).unwrap())),
        ("composite fonts", |d| {
            let part = json!({"font": "Arial"});
            let parts = json!({"kanji": part, "kana": part, "punctuation": part, "symbols": part, "roman": part, "numerals": part});
            d.composite_fonts.push(from_value(json!({"name": "F", "parts": parts})).unwrap());
        }),
        ("kinsoku sets", |d| d.kinsoku_sets.push(Default::default())),
        ("mojikumi sets", |d| d.mojikumi_sets.push(from_value(json!({"name": "M", "base": "none"})).unwrap())),
        ("views", |d| d.views.push(from_value(json!({"name": "V", "center": {"x": 1.0, "y": 2.0}, "zoom": 1.0})).unwrap())),
        ("last view", |d| d.last_view = Some(from_value(json!({"name": "", "center": {"x": 1.0, "y": 2.0}, "zoom": 1.0})).unwrap())),
        ("images", |d| {
            d.images.insert("key".into(), ImageBlob::new("image/png", vec![1]));
        }),
        ("slices", |d| {
            let slice = Slice { id: NodeId(9000), rect: craft_geom::Rect::new(0.0, 0.0, 9.0, 9.0), options: Default::default() };
            d.slices.push(slice);
        }),
        ("variables", |d| d.variables.variables.push(from_value(json!({"name": "V", "kind": "text"})).unwrap())),
        ("grid", |d| d.grid.subdivisions += 1),
        ("raster effects resolution", |d| d.raster_effects_ppi += 1.0),
        ("patterns", |d| {
            let tile = serde_json::to_value(craft_geom::Rect::new(0.0, 0.0, 10.0, 10.0)).unwrap();
            d.patterns.push(from_value(json!({"name": "P", "tile": tile, "art": []})).unwrap());
        }),
        ("unknown data", |d| {
            d.unknown.insert("key".into(), json!(1));
        }),
        ("page isolation", |d| d.page_isolate = !d.page_isolate),
        ("page knockout", |d| d.page_knockout = !d.page_knockout),
        ("spot colors use Lab", |d| d.spot_use_lab = !d.spot_use_lab),
        ("setup", |d| d.setup.bleed[0] += 1.0),
        ("paste remembers layers", |d| d.paste_remembers_layers = !d.paste_remembers_layers),
        ("metadata", |d| d.metadata.author.push('x')),
        ("raster effects", |d| d.raster_effects.anti_alias = !d.raster_effects.anti_alias),
        ("transparency grid", |d| d.transparency_grid = Some(true)),
        ("color profiles", |d| d.color_profiles.rgb = Some("Profile".into())),
        ("export settings", |d| {
            d.export_settings.insert("key".into(), json!(1));
        }),
        ("large canvas", |d| d.large_canvas = !d.large_canvas),
        ("other keys", |d| {
            d.extra.insert("key".into(), json!(1));
        }),
        ("slices clip to artboard", |d| d.slices_clip_to_artboard = !d.slices_clip_to_artboard),
        ("print setup", |d| d.print_setup = Some(json!({"copies": 2}))),
        ("SVG scripts", |d| d.svg_scripts.push("a.js".into())),
        ("SVG filters", |d| d.svg_filters.push(from_value(json!({"name": "F", "xml": ""})).unwrap())),
        ("SVG size in points", |d| d.svg_size_in_points = !d.svg_size_in_points),
    ];
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    let mut check = |part: &str, edit: &dyn Fn(&mut Document)| {
        s.edit("Change", |d, _| {
            edit(d);
            Ok(())
        })
        .unwrap();
        assert_eq!(steps(&s), (count.0 + 1, 0), "{part}");
        run(&mut s, "edit.undo", json!({}));
        assert!(s.doc().unwrap().same_content(&before), "{part}");
    };
    edits.iter().for_each(|(part, edit)| check(part, edit));
    parts.iter().for_each(|(part, edit)| check(part, edit));
}

/// Convert Anchor Points to the points a live shape already has leaves it live and records no undo step.
#[test]
fn convert_anchor_points_to_what_a_live_shape_has_records_nothing() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    let round = made(&mut s, "shape.ellipse", json!({"x": 60, "y": 10, "width": 40, "height": 40}));
    for (id, to, other) in [(square, "corner", "smooth"), (round, "smooth", "corner")] {
        select(&mut s, &[id]);
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        run(&mut s, "path.convertAnchors", json!({ "to": to }));
        assert!(s.doc().unwrap().same_content(&before), "{to}");
        assert_eq!(steps(&s), count, "{to}");

        run(&mut s, "path.convertAnchors", json!({ "to": other }));
        assert_eq!(steps(&s), (count.0 + 1, 0), "{other} changes the shape");
        assert_eq!(last(&s).0, "Convert Anchor Points");
    }
}

/// Commands of several panels, each run on what an earlier run of it left: the second run keeps the
/// document, its undo steps and the step that Redo brings back.
#[test]
fn a_command_that_changes_nothing_keeps_the_undo_and_redo_steps() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    let line = made(&mut s, "path.create", json!({"d": "M 10 80 L 60 90"}));
    let text = made(&mut s, "text.create", json!({"x": 20, "y": 120, "text": "Type"}));
    rect(&mut s, 60.0);
    let envelope = made(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let blurred = rect(&mut s, 110.0);
    run(&mut s, "effect.apply", json!({"ids": [blurred.0], "effect": "blur.gaussian", "params": {"radius": 1}}));
    let cases = [
        (square, "path.convertAnchors", json!({"to": "corner"})),
        (square, "layer.flatten", json!({})),
        (square, "object.makePixelPerfect", json!({})),
        (square, "graphicStyle.breakLink", json!({})),
        (square, "graphicStyle.sortByName", json!({})),
        (square, "swatch.resetDefaults", json!({})),
        (square, "swatch.sortByKind", json!({})),
        (line, "path.quickPen", json!({"id": line.0})),
        (text, "type.resetTracking", json!({})),
        (text, "type.resetHorizontalScale", json!({})),
        (envelope, "object.envelope.options", json!({})),
        (envelope, "object.envelope.resetWithWarp", json!({})),
        (blurred, "effect.setParams", json!({"index": 0})),
    ];
    for (id, command, params) in cases {
        select(&mut s, &[id]);
        run(&mut s, command, params.clone());
        run(&mut s, "object.nudge", json!({"dx": 3, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        assert_eq!(count.1, 1, "{command}: the nudge can be redone");
        run(&mut s, command, params);
        assert!(s.doc().unwrap().same_content(&before), "{command}");
        assert_eq!(steps(&s), count, "{command}");
    }
}

/// OK in a dialog, or the end of a panel's edit, whose preview left the document as it was records no undo
/// step, and one whose preview changed it does.
#[test]
fn a_preview_that_changes_nothing_records_nothing() {
    let mut s = session();
    rect(&mut s, 10.0);
    made(&mut s, "object.envelope.makeWithWarp", json!({"style": "arc", "bend": 50}));
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    for (params, dialog, added) in [(json!({}), true, 0), (json!({}), false, 0), (json!({"fidelity": 20}), true, 1)] {
        s.begin_interaction("Envelope Options").unwrap();
        s.doc_mut().unwrap().interaction.as_mut().unwrap().dialog_preview = dialog;
        s.preview("object.envelope.options", &params).unwrap();
        s.commit_interaction().unwrap();
        assert_eq!(steps(&s), (count.0 + added, 0), "{params}, dialog: {dialog}");
        assert_eq!(s.doc().unwrap().same_content(&before), added == 0, "{params}, dialog: {dialog}");
    }
}

/// A document saved in a batch after a command that changes nothing is saved when the batch ends.
#[test]
fn a_save_in_a_batch_that_changes_nothing_leaves_the_document_saved() {
    let dir = vectorcraft_testkit::TempDir::new("unchanged-batch-save");
    let path = dir.join("drawing.vectorcraft").to_string_lossy().into_owned();
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "file.saveAs", json!({"path": path, "modified": 100}));
    let count = steps(&s);
    let corner = json!({"command": "path.convertAnchors", "params": {"to": "corner"}});
    let save = json!({"command": "file.saveAs", "params": {"path": path, "modified": 200}});
    run(&mut s, "command.batch", json!({ "commands": [corner, save] }));
    assert_eq!((steps(&s), s.doc().unwrap().is_dirty()), (count, false));
    assert_eq!(s.doc().unwrap().doc.metadata.modified, Some(200));
}

/// Switching color modes without conversion and then switching back keeps the redo step.
#[test]
fn a_batch_that_switches_color_modes_back_keeps_redo() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "object.move", json!({"dx": 3, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    assert_eq!(count.1, 1);
    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "file.documentColorMode", "params": {"mode": "cmyk", "convert": false}},
            {"command": "file.documentColorMode", "params": {"mode": "rgb", "convert": false}},
        ]}),
    );
    assert!(s.doc().unwrap().same_content(&before));
    assert_eq!(steps(&s), count);
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(steps(&s), (count.0 + 1, 0));
}

/// In a batch, a command that changes nothing leaves the step to the commands that do.
#[test]
fn a_batch_records_its_step_for_the_command_that_changes_the_document() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    let corner = json!({"command": "path.convertAnchors", "params": {"to": "corner"}});
    run(&mut s, "command.batch", json!({ "commands": [corner] }));
    assert!(s.doc().unwrap().same_content(&before));
    assert_eq!(steps(&s), count);

    let nudge = json!({"command": "object.nudge", "params": {"dx": 3, "dy": 0}});
    run(&mut s, "command.batch", json!({ "commands": [corner, nudge, corner] }));
    assert_eq!(steps(&s), (count.0 + 1, 0));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().same_content(&before));
}

/// Renaming a recalled selection back to its original name keeps redo and the recall.
#[test]
fn a_batch_that_renames_a_recalled_selection_back_keeps_redo() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "select.save", json!({"name": "Saved"}));
    run(&mut s, "object.move", json!({"dx": 3, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    run(&mut s, "select.recall", json!({"name": "Saved"}));
    let count = steps(&s);
    assert_eq!(count.1, 1);
    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "select.editSaved", "params": {"name": "Saved", "newName": "Temporary"}},
            {"command": "select.editSaved", "params": {"name": "Temporary", "newName": "Saved"}},
        ]}),
    );
    assert_eq!(steps(&s), count);
    assert_eq!(run(&mut s, "select.update", json!({})), json!({"name": "Saved"}));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(steps(&s), (count.0 + 1, 0));
}

/// Replacing a saved selection with the same objects records its new identity. Update Selection finds it until
/// Undo restores the earlier saved selection.
#[test]
fn a_recalled_selection_can_be_updated_after_an_unchanged_batch() {
    let mut s = session();
    let first = rect(&mut s, 10.0);
    select(&mut s, &[first]);
    run(&mut s, "select.save", json!({"name": "Saved"}));
    let count = steps(&s);
    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            {"command": "select.editSaved", "params": {"name": "Saved", "delete": true}},
            {"command": "select.save", "params": {"name": "Saved"}},
            {"command": "select.recall", "params": {"name": "Saved"}},
        ]}),
    );
    assert_eq!(steps(&s), (count.0 + 1, 0));

    assert_eq!(run(&mut s, "select.update", json!({})), json!({"name": "Saved"}));
    assert_eq!(steps(&s), (count.0 + 1, 0));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!(s.doc().unwrap().doc.saved_selections[0].objects, [first]);
    let error = s.execute("select.update", &json!({})).unwrap_err().to_string();
    assert!(error.contains("no saved selection recalled"), "{error}");
}

/// A move too small for the pixel grid updates Transform Again without an undo step. Undo and redo with
/// Transform Again Follows Undo History restore the earlier recorded move.
#[test]
fn a_move_that_snaps_back_sets_transform_again_without_an_undo_step() {
    let mut s = session();
    let path = made(&mut s, "path.create", json!({"d": "M 10 10 H 30 V 30 H 10 Z"}));
    select(&mut s, &[path]);
    run(&mut s, "object.setPixelAligned", json!({"on": true}));
    run(&mut s, "object.move", json!({"dx": 4, "dy": 0}));
    let recorded_repeat = s.doc().unwrap().last_transform.clone();
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    let params = json!({"matrix": [1, 0, 0, 1, 0.25, 0], "copy": false, "typeAreas": false, "patterns": false, "objects": true});

    s.begin_interaction("Move").unwrap();
    s.preview("object.transform", &params).unwrap();
    s.commit_interaction().unwrap();
    assert!(s.doc().unwrap().doc.unchanged_since(&before));
    assert_eq!(steps(&s), count);
    // The options also hold values that a move does not use, and a preview and a command keep different ones.
    let repeated = |s: &Session| match &s.doc().unwrap().last_transform {
        Some(LastTransform::Matrix(matrix, _)) => matrix.as_coeffs(),
        other => panic!("not a matrix: {other:?}"),
    };
    let small_move = [1.0, 0.0, 0.0, 1.0, 0.25, 0.0];
    assert_eq!(repeated(&s), small_move);

    run(&mut s, "object.transform", params);
    assert!(s.doc().unwrap().doc.unchanged_since(&before));
    assert_eq!(steps(&s), count);
    assert_eq!(repeated(&s), small_move);
    run(&mut s, "edit.undo", json!({"transformAgainFollowsHistory": true}));
    run(&mut s, "edit.redo", json!({"transformAgainFollowsHistory": true}));
    assert_eq!(s.doc().unwrap().last_transform, recorded_repeat);
}
