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

/// Runs `command` twice with the same values, with a nudge that Undo takes back in between, and checks that the
/// second run keeps the document, its undo steps and the step that Redo brings back.
fn check_second_run(s: &mut Session, command: &str, params: &Value) {
    run(s, command, params.clone());
    run(s, "object.nudge", json!({"dx": 3, "dy": 0}));
    run(s, "edit.undo", json!({}));
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(s));
    assert_eq!(count.1, 1, "{command} {params}: the nudge can be redone");
    run(s, command, params.clone());
    assert!(s.doc().unwrap().same_content(&before), "{command} {params}");
    assert_eq!(steps(s), count, "{command} {params}");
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
        check_second_run(&mut s, command, &params);
    }
}

/// A document with the art `kind`, turned by `turn` degrees and selected, and the newest object of the art. The art
/// has numbers that a computed transform gives back with a rounding error. Of an "anchor", a curve, the middle anchor
/// is selected.
fn uneven_art(kind: &str, turn: i32) -> (Session, NodeId) {
    let mut s = session();
    let rectangle = json!({"x": 20.3, "y": 30.7, "width": 61.3, "height": 47.7});
    let path = |d: &str| json!({ "d": d });
    let curve = path("M 20.3 30.1 C 80 10 90 150 180 120");
    let id = match kind {
        "rectangle" => made(&mut s, "shape.rectangle", rectangle),
        "two objects" => {
            let below = made(&mut s, "shape.rectangle", rectangle);
            let triangle = made(&mut s, "path.create", path("M 90 20 L 130.7 60.1 L 70.9 99.7 Z"));
            select(&mut s, &[below, triangle]);
            triangle
        }
        "level line" => {
            let line = made(&mut s, "path.create", path("M 20 30 L 121.7 30"));
            run(&mut s, "stroke.set", json!({"weight": 7.3}));
            line
        }
        "anchor" => made(&mut s, "path.create", path("M 20.3 30.1 C 40 10 60 150 100.3 90.7 C 130 50 190 160 180 120")),
        "curve" => made(&mut s, "path.create", curve),
        "type on a path" => {
            let curve = made(&mut s, "path.create", curve);
            made(&mut s, "text.createInPath", json!({"path": curve.0, "mode": "onPath", "text": "abc"}))
        }
        kind => panic!("{kind}"),
    };
    if turn != 0 {
        run(&mut s, "object.rotate", json!({ "angle": turn }));
    }
    if kind == "anchor" {
        run(&mut s, "select.anchors", json!({"id": id.0, "anchors": [[0, 1]]}));
    }
    (s, id)
}

/// Commands that give art an angle, a size, a position or handles change it once: run again with the same values, they
/// keep the numbers of the art, the undo steps and the step that Redo brings back. The value named last, changed by a
/// little, is an edit again.
#[test]
fn the_same_values_again_keep_the_numbers_and_record_nothing() {
    let (turn, at) = (json!({"angle": 30, "absolute": true}), json!({"anchor": 1, "x": 90.1, "y": 20.3}));
    let (place, page) =
        (json!({"x": 40.1, "y": 30.3, "width": 24.7, "height": 90.9}), json!({"width": 24.7, "height": 90.9, "basis": "page", "reference": 8}));
    let linked = json!({"width": 77.7, "proportional": true});
    let handle = json!({"anchor": 1, "x": 90.1, "y": 20.3, "which": "in"});
    let linked_handle = json!({"anchor": 1, "x": 90.1, "y": 20.3, "which": "in", "proportional": true});
    let rows = [
        ("rectangle", 0, "object.rotate", &turn, "angle"),
        ("rectangle", 31, "object.rotate", &turn, "angle"),
        ("two objects", 0, "object.rotate", &turn, "angle"),
        ("rectangle", 0, "object.setBounds", &place, "width"),
        ("rectangle", 0, "object.setBounds", &page, "height"),
        ("rectangle", 0, "object.setBounds", &json!({"width": 0, "height": 21.7}), "height"),
        ("rectangle", 31, "object.setBounds", &json!({"x": 40.1, "y": 30.3}), "y"),
        ("rectangle", 31, "object.setBounds", &linked, "width"),
        ("rectangle", 31, "object.setBounds", &page, "width"),
        ("curve", 0, "object.setBounds", &linked, "width"),
        ("curve", 0, "object.setBounds", &json!({"width": 20.3, "height": 0, "basis": "page"}), "width"),
        ("two objects", 0, "object.setBounds", &place, "x"),
        ("level line", 0, "object.setBounds", &json!({"width": 20.3, "height": 21.7}), "width"),
        ("anchor", 0, "object.setBounds", &json!({"x": 90.1, "y": 20.3}), "x"),
        ("curve", 0, "object.makePixelPerfect", &json!({}), ""),
        ("two objects", 0, "object.makePixelPerfect", &json!({}), ""),
        ("anchor", 0, "addon.pathtools.setAnchor", &json!({"x": 90.1, "y": 20.3}), "x"),
        ("anchor", 31, "addon.pathtools.setAnchor", &json!({"inAngle": 30, "outAngle": 40}), "outAngle"),
        ("anchor", 0, "addon.pathtools.equalize", &json!({}), ""),
        ("curve", 0, "path.moveAnchor", &at, "x"),
        ("type on a path", 31, "path.moveAnchor", &at, "y"),
        ("type on a path", 31, "path.setHandle", &linked_handle, "x"),
        ("type on a path", 17, "path.setHandle", &handle, "x"),
        ("type on a path", 17, "path.convertAnchor", &json!({"anchor": 1, "x": 90.1, "y": 20.3, "to": "smooth"}), "x"),
        ("type on a path", 17, "text.setPathHandle", &handle, "x"),
    ];
    for preview_bounds in [false, true] {
        for (kind, angle, command, params, value) in rows {
            let (mut s, id) = uneven_art(kind, angle);
            run(&mut s, "prefs.set", json!({"key": "usePreviewBounds", "value": preview_bounds}));
            let mut params = params.clone();
            if !params["anchor"].is_null() {
                params["id"] = json!(id.0);
            }
            let row = format!("{kind} at {angle}°, {command} {params}, preview bounds: {preview_bounds}");
            let start = steps(&s).0;
            check_second_run(&mut s, command, &params);
            assert_eq!(steps(&s).0, start + 1, "{row}: the first run is an edit");
            if !value.is_empty() {
                params[value] = json!(params[value].as_f64().unwrap() + 1e-5);
                run(&mut s, command, params);
                assert_eq!(steps(&s), (start + 2, 0), "{row}: another {value}");
            }
        }
    }
}

/// A turn by whole turns leaves the art in place and records nothing. With a copy it is an edit, and Transform Each
/// with Random turns the art by a share of it.
#[test]
fn a_whole_turn_records_nothing_without_a_copy() {
    for (command, key) in [("object.rotate", "angle"), ("object.transformEach", "rotate")] {
        for (kind, turn) in [("rectangle", 0), ("rectangle", 31), ("curve", 0), ("two objects", 0)] {
            for angle in [360, -720] {
                let (mut s, _) = uneven_art(kind, turn);
                let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
                run(&mut s, command, json!({ key: angle }));
                assert!(s.doc().unwrap().same_content(&before), "{command} {angle}, {kind} at {turn}°");
                assert_eq!(steps(&s), count, "{command} {angle}, {kind} at {turn}°");
                run(&mut s, command, json!({key: angle, "copy": true}));
                assert_eq!(steps(&s), (count.0 + 1, 0), "{command} {angle} with a copy");
            }
        }
    }
    let (mut s, _) = uneven_art("rectangle", 0);
    let count = steps(&s);
    run(&mut s, "object.transformEach", json!({"rotate": 360, "random": true}));
    assert_eq!(steps(&s), (count.0 + 1, 0), "Random turns the rectangle by a share of a whole turn");
}

/// With `absolute`, a multiple of 360° is the angle 0°: a turned rectangle turns back to it in one undo step, and then
/// stands there already.
#[test]
fn a_multiple_of_360_as_the_new_angle_turns_a_box_back() {
    for angle in [360, -720] {
        let (mut s, id) = uneven_art("rectangle", 31);
        let count = steps(&s);
        let turned = |s: &Session| s.doc().unwrap().doc.node(id).unwrap().bbox_angle;
        assert!((turned(&s) - 31.0).abs() < 1e-9, "{}", turned(&s));
        for _ in 0..2 {
            run(&mut s, "object.rotate", json!({"angle": angle, "absolute": true}));
            assert!(turned(&s).abs() < 1e-9, "{angle}: {}", turned(&s));
            assert_eq!(steps(&s), (count.0 + 1, 0), "{angle}");
        }
    }
}

/// An artboard that is given the position or the size that it has keeps its exact rectangle, the undo steps and the step
/// that Redo brings back. Another value given with them changes that value alone.
#[test]
fn an_artboard_given_its_own_rectangle_keeps_it_and_records_nothing() {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    run(&mut s, "artboard.setProps", json!({"index": 0, "x": 0, "y": 0, "width": 612, "height": 792}));
    // Three moves by 0.1 leave the edges a rounding error away from 0.3, 612.3 and 792.3.
    for _ in 0..3 {
        run(&mut s, "artboard.move", json!({"index": 0, "dx": 0.1, "dy": 0.1}));
    }
    let board = s.doc().unwrap().doc.artboards[0].rect;
    assert!(board.x0 != 0.3 && board.width() != 612.0 && board.height() != 792.0, "{board:?}");
    select(&mut s, &[square]);
    run(&mut s, "object.nudge", json!({"dx": 3, "dy": 0}));
    run(&mut s, "edit.undo", json!({}));
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    assert_eq!(count.1, 1, "the nudge can be redone");
    for (params, value) in [
        (json!({"index": 0, "x": 0.3}), "x"),
        (json!({"index": 0, "y": 0.3, "moveArt": true}), "y"),
        (json!({"index": 0, "width": 612, "height": 792}), "height"),
        (json!({"index": 0, "x": 0.3, "y": 0.3, "width": 612, "height": 792, "scaleArt": true}), "width"),
    ] {
        run(&mut s, "artboard.setProps", params.clone());
        assert!(s.doc().unwrap().same_content(&before), "{params}");
        assert_eq!(steps(&s), count, "{params}");
        let mut other = Session::new();
        other.add_document((*before).clone(), None);
        let start = steps(&other).0;
        let mut named = params.clone();
        named["name"] = json!("Cover");
        run(&mut other, "artboard.setProps", named);
        let artboard = &other.doc().unwrap().doc.artboards[0];
        assert_eq!((artboard.name.as_str(), artboard.rect), ("Cover", board), "{params} with a name");
        let mut changed = params;
        changed[value] = json!(changed[value].as_f64().unwrap() + 1e-5);
        run(&mut other, "artboard.setProps", changed);
        assert_ne!(other.doc().unwrap().doc.artboards[0].rect, board, "another {value}");
        assert_eq!(steps(&other), (start + 2, 0), "another {value}");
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

/// A document with a selected square that a command moved from x 10 to x 15, and the square.
fn moved_square() -> (Session, NodeId) {
    let mut s = session();
    let square = rect(&mut s, 10.0);
    select(&mut s, &[square]);
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    (s, square)
}

/// A document with two squares in an isolated group, and the one at x 10, which has the same ID each time.
fn isolated_square() -> (Session, NodeId) {
    let mut s = session();
    let (square, other) = (rect(&mut s, 10.0), rect(&mut s, 50.0));
    select(&mut s, &[square, other]);
    let group = made(&mut s, "object.group", json!({}));
    run(&mut s, "object.isolate", json!({"id": group.0}));
    run(&mut s, "select.none", json!({}));
    (s, square)
}

/// The batch step that moves the selected objects right by `dx`.
fn move_by(dx: i32) -> Value {
    json!({"command": "object.move", "params": {"dx": dx, "dy": 0}})
}

/// The batch step that moves `object` right by `dx` and leaves the selection as it is.
fn move_object(object: NodeId, dx: i32) -> Value {
    json!({"command": "object.move", "params": {"ids": [object.0], "dx": dx, "dy": 0}})
}

/// The left edge of `object`.
fn left_edge(s: &Session, object: NodeId) -> Option<f64> {
    s.doc().unwrap().doc.node(object).and_then(Node::geometric_bounds).map(|bounds| bounds.x0)
}

/// Undo and Redo steps of a batch act on the steps before them, as separate commands do. What is left of the batch is one
/// undo step, which goes back to the document and the selection from before it.
#[test]
fn undo_and_redo_in_a_batch_act_on_the_steps_before_them() {
    let undo = json!({"command": "edit.undo", "params": {}});
    let redo = json!({"command": "edit.redo", "params": {}});
    let fill = json!({"command": "paint.setFill", "params": {"color": "#00ff00"}});
    let begin = json!({"command": "edit.undoGroup.begin", "params": {}});
    let end = json!({"command": "edit.undoGroup.end", "params": {}});
    // The steps, the square's left edge after them, and how many undo steps they add and redo steps they leave.
    let cases = [
        (json!([move_by(1), undo, move_by(2)]), 17.0, 1, 0),
        (json!([move_by(1), fill, undo, undo, move_by(2)]), 17.0, 1, 0),
        (json!([move_by(1), move_by(4), undo]), 16.0, 1, 1),
        (json!([move_by(1), undo]), 15.0, 0, 1),
        (json!([move_by(1), undo, redo]), 16.0, 1, 0),
        (json!([move_by(1), undo, undo, redo, move_by(2)]), 17.0, 1, 0),
        (json!([begin, move_by(1), undo, move_by(2), end]), 17.0, 1, 0),
        (json!([move_by(1), begin, move_by(2), end]), 18.0, 1, 0),
    ];
    for (commands, x, added, to_redo) in cases {
        let (mut separate, square) = moved_square();
        for step in commands.as_array().unwrap() {
            run(&mut separate, step["command"].as_str().unwrap(), step["params"].clone());
        }
        let expected = separate.doc().unwrap().doc.node(square).cloned();

        let (mut s, square) = moved_square();
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        run(&mut s, "command.batch", json!({"label": "Steps", "commands": commands}));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(x), (count.0 + added, to_redo)), "{commands}");
        assert_eq!(s.doc().unwrap().doc.node(square), expected.as_ref(), "{commands}: separate commands");
        for _ in 0..added {
            assert_eq!(last(&s).0, "Steps", "{commands}");
            run(&mut s, "edit.undo", json!({}));
        }
        assert!(s.doc().unwrap().same_content(&before), "{commands}: Undo");
        assert_eq!(s.doc().unwrap().selection.objects, [square], "{commands}: Undo");
    }
}

/// A Redo step after an edit in the same batch has nothing to redo, as after separate commands. The batch is refused and
/// leaves the art and the redo steps as they were.
#[test]
fn a_redo_after_an_edit_in_the_same_batch_is_refused() {
    let (mut s, square) = moved_square();
    run(&mut s, "edit.undo", json!({}));
    let count = steps(&s);
    let commands = json!([move_by(1), {"command": "edit.redo", "params": {}}]);
    let error = s.execute("command.batch", &json!({"commands": commands})).unwrap_err().to_string();
    assert!(error.contains("nothing to redo"), "{error}");
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(10.0), count));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), (count.0 + 1, 0)));
}

/// An undo group that a batch begins right after an Undo step and leaves open has an undo step of its own. A cancel of the
/// group keeps the edits before it.
#[test]
fn a_batch_keeps_the_edits_before_an_open_undo_group() {
    let undo = json!({"command": "edit.undo", "params": {}});
    let begin = json!({"command": "edit.undoGroup.begin", "params": {}});
    let cases = [
        (json!([move_by(1), move_by(2), undo, begin, move_by(4)]), 16.0),
        (json!([move_by(1), move_by(2), move_by(8), undo, begin, move_by(4)]), 18.0),
    ];
    for (commands, x) in cases {
        for cancel in [true, false] {
            let (mut s, square) = moved_square();
            let count = steps(&s);
            run(&mut s, "command.batch", json!({"commands": commands}));
            assert_eq!(left_edge(&s, square), Some(x + 4.0), "{commands}");
            if cancel {
                run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
            } else {
                run(&mut s, "object.move", json!({"dx": 2, "dy": 0}));
                run(&mut s, "edit.undoGroup.end", json!({}));
                assert_eq!((left_edge(&s, square), steps(&s)), (Some(x + 6.0), (count.0 + 2, 0)), "{commands}");
                run(&mut s, "edit.undo", json!({}));
            }
            assert_eq!((left_edge(&s, square), steps(&s).0), (Some(x), count.0 + 1), "{commands}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((left_edge(&s, square), steps(&s).0), (Some(15.0), count.0), "{commands}");
        }
    }
}

/// A batch whose moves take each other back keeps the redo steps, also when it begins and ends an undo group.
#[test]
fn a_batch_that_changes_nothing_and_opens_and_closes_a_group_keeps_redo() {
    let (mut s, square) = moved_square();
    run(&mut s, "edit.undo", json!({}));
    let count = steps(&s);
    let begin = json!({"command": "edit.undoGroup.begin", "params": {}});
    let end = json!({"command": "edit.undoGroup.end", "params": {}});
    run(&mut s, "command.batch", json!({"commands": [move_by(1), move_by(-1), begin, end]}));
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(10.0), count));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), (count.0 + 1, 0)));
}

/// Moves that take each other back keep the document's redo steps when the batch undoes a move in another document.
#[test]
fn a_batch_that_undoes_in_another_document_keeps_redo_for_unchanged_art() {
    let (mut s, a) = moved_square();
    run(&mut s, "edit.undo", json!({}));
    let a_steps = steps(&s);
    assert_eq!((left_edge(&s, a), a_steps.1), (Some(10.0), 1));

    run(&mut s, "file.new", json!({"width": 400, "height": 300}));
    let b = rect(&mut s, 50.0);
    select(&mut s, &[b]);
    run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
    assert_eq!(left_edge(&s, b), Some(55.0));
    run(&mut s, "document.activate", json!({"index": 0}));

    run(
        &mut s,
        "command.batch",
        json!({"commands": [
            move_by(1),
            move_by(-1),
            {"command": "document.activate", "params": {"index": 1}},
            {"command": "edit.undo", "params": {}}
        ]}),
    );
    assert_eq!(s.active_index(), Some(1));
    assert_eq!(left_edge(&s, b), Some(50.0));

    run(&mut s, "document.activate", json!({"index": 0}));
    assert_eq!((left_edge(&s, a), steps(&s)), (Some(10.0), a_steps));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((left_edge(&s, a), steps(&s)), (Some(15.0), (a_steps.0 + 1, 0)));
}

/// Moves that take each other back before an open undo group leave no undo step, also with a brush chosen between them. The
/// group's own step, if it has one, goes back to the place before the moves, and the brush stays.
#[test]
fn a_batch_drops_unchanged_steps_before_an_open_undo_group() {
    let undo = json!({"command": "edit.undo", "params": {}});
    let begin = json!({"command": "edit.undoGroup.begin", "params": {}});
    let brush = json!({"command": "brush.setCurrent", "params": {"name": "Charcoal"}});
    for (commands, edited, chosen) in [
        (json!([move_by(1), move_by(-1), move_by(5), undo, begin]), false, false),
        (json!([move_by(1), move_by(-1), move_by(5), undo, begin, move_by(4)]), true, false),
        (json!([move_by(1), brush, move_by(-1), move_by(5), undo, begin, move_by(4)]), true, true),
    ] {
        for cancel in [true, false] {
            let (mut s, square) = moved_square();
            let count = steps(&s).0;
            run(&mut s, "command.batch", json!({"commands": commands}));
            let (x, added) = if edited { (19.0, 1) } else { (15.0, 0) };
            assert_eq!((left_edge(&s, square), steps(&s).0), (Some(x), count + added), "{commands}");
            if edited && !cancel {
                run(&mut s, "object.move", json!({"dx": 2, "dy": 0}));
                assert_eq!((left_edge(&s, square), steps(&s).0), (Some(21.0), count + 1), "{commands}: one more move");
            }
            run(&mut s, "edit.undoGroup.end", json!({"cancel": cancel}));
            if edited && !cancel {
                run(&mut s, "edit.undo", json!({}));
            }
            assert_eq!((left_edge(&s, square), steps(&s).0), (Some(15.0), count), "{commands}, cancel: {cancel}");
            let current = vectorcraft_brush::current(&s.doc().unwrap().doc);
            assert_eq!(current.as_deref() == Some("Charcoal"), chosen, "{commands}, cancel: {cancel}");
            run(&mut s, "edit.undo", json!({}));
            assert_eq!((left_edge(&s, square), steps(&s).0), (Some(10.0), count - 1), "{commands}, cancel: {cancel}");
        }
    }
}

/// Undo and Redo of joined moves keep the brush chosen between or after the moves.
#[test]
fn undo_and_redo_of_joined_batch_steps_keep_the_current_brush() {
    let undo = json!({"command": "edit.undo", "params": {}});
    let brush = json!({"command": "brush.setCurrent", "params": {"name": "Charcoal"}});
    for commands in [json!([move_by(1), move_by(2), move_by(4), undo, brush]), json!([move_by(1), brush, move_by(2), move_by(4), undo])] {
        let (mut s, square) = moved_square();
        let count = steps(&s);
        run(&mut s, "command.batch", json!({"commands": commands}));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(18.0), (count.0 + 1, 1)), "{commands}");
        for (command, x) in [("edit.undo", 15.0), ("edit.redo", 18.0)] {
            run(&mut s, command, json!({}));
            assert_eq!(left_edge(&s, square), Some(x), "{commands}: {command}");
            assert_eq!(vectorcraft_brush::current(&s.doc().unwrap().doc).as_deref(), Some("Charcoal"), "{commands}: {command}");
        }
    }
}

/// Undoing a batch that has an Undo step brings back the selection from before the batch, not one its steps made. It does
/// so, too, when the batch chooses a brush or saves the document, which record no undo step, or leaves an undo group open
/// that holds its last edit. The chosen brush stays.
#[test]
fn undoing_a_batch_with_an_undo_step_brings_back_the_selection_from_before_it() {
    let dir = vectorcraft_testkit::TempDir::new("batch-undo-selection");
    let path = dir.join("drawing.vectorcraft").to_string_lossy().into_owned();
    let all = json!({"command": "select.all", "params": {}});
    let undo = json!({"command": "edit.undo", "params": {}});
    let brush = json!({"command": "brush.setCurrent", "params": {"name": "Charcoal"}});
    let save = json!({"command": "file.saveAs", "params": {"path": path, "modified": 200}});
    let begin = json!({"command": "edit.undoGroup.begin", "params": {}});
    let (one, two) = (move_by(1), move_by(2));
    for (commands, chosen) in [
        (vec![&all, &one, &undo, &two], false),
        (vec![&all, &brush, &one, &undo, &two], true),
        (vec![&all, &one, &brush, &undo, &two], true),
        (vec![&all, &save, &one, &undo, &two], false),
        (vec![&all, &one, &undo, &two, &begin], false),
    ] {
        let (mut s, square) = moved_square();
        run(&mut s, "select.none", json!({}));
        run(&mut s, "command.batch", json!({"commands": commands}));
        assert_eq!(left_edge(&s, square), Some(17.0), "{commands:?}");
        assert_eq!(s.doc().unwrap().selection.objects, [square], "{commands:?}");
        if commands.contains(&&begin) {
            run(&mut s, "edit.undoGroup.end", json!({}));
        }
        run(&mut s, "edit.undo", json!({}));
        let st = s.doc().unwrap();
        assert_eq!(left_edge(&s, square), Some(15.0), "{commands:?}");
        assert!(st.selection.is_empty(), "{commands:?}");
        assert_eq!(vectorcraft_brush::current(&st.doc).as_deref() == Some("Charcoal"), chosen, "{commands:?}");
    }
}

/// A batch step that leaves isolation or makes a document from a state ends the edit in progress. What the steps before it
/// changed is still in the batch's undo step, which goes back to the document and the selection from before the batch, also
/// when that step selected the group before the first edit.
#[test]
fn a_batch_step_that_ends_the_edit_in_progress_keeps_the_steps_before_it_on_undo() {
    let square = isolated_square().1;
    let by = |dx: i32| move_object(square, dx);
    let leave = json!({"command": "object.exitIsolation", "params": {}});
    let copy = json!({"command": "edit.newDocumentFromState", "params": {}});
    for (commands, x) in
        [(json!([by(1), leave]), 11.0), (json!([by(1), leave, by(2)]), 13.0), (json!([leave, by(2)]), 12.0), (json!([by(1), copy]), 11.0)]
    {
        let (mut s, _) = isolated_square();
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        run(&mut s, "command.batch", json!({"commands": commands}));
        s.set_active(0);
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(x), (count.0 + 1, 0)), "{commands}");
        run(&mut s, "edit.undo", json!({}));
        let st = s.doc().unwrap();
        assert!(st.same_content(&before), "{commands}: Undo");
        assert!(st.selection.is_empty(), "{commands}: Undo");
    }
}

/// Moves of a batch that take each other back leave no undo step and keep the redo steps, also when a step between them
/// ends the edit in progress. An Undo step before them leaves its own step to redo, and Clear History leaves none.
#[test]
fn a_batch_keeps_redo_when_a_step_that_ends_the_edit_is_between_moves_that_take_each_other_back() {
    let square = isolated_square().1;
    let by = |dx: i32| move_object(square, dx);
    let leave = json!({"command": "object.exitIsolation", "params": {}});
    let undo = json!({"command": "edit.undo", "params": {}});
    let clear = json!({"command": "edit.clearHistory", "params": {}});
    // The steps before the moves, the square's left edge after the batch and after a Redo, and how many of the earlier
    // steps the batch undoes, or none when it clears them all.
    for (first, x, redone, undone) in
        [(vec![], 12.0, 17.0, Some(0)), (vec![undo.clone()], 10.0, 12.0, Some(1)), (vec![by(1), undo, clear], 12.0, 12.0, None)]
    {
        let (mut s, _) = isolated_square();
        for dx in [2, 5] {
            run(&mut s, "object.move", json!({"ids": [square.0], "dx": dx, "dy": 0}));
        }
        run(&mut s, "edit.undo", json!({}));
        let (to_undo, to_redo) = steps(&s);
        assert!(s.doc().unwrap().isolation.is_some() && to_redo == 1);
        let commands = [first, vec![by(1), leave.clone(), by(-1)]].concat();
        run(&mut s, "command.batch", json!({"commands": commands}));
        let left = undone.map_or((0, 0), |undone| (to_undo - undone, to_redo + undone));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(x), left), "{commands:?}");
        if left.1 > 0 {
            run(&mut s, "edit.redo", json!({}));
        }
        assert_eq!(left_edge(&s, square), Some(redone), "{commands:?}: Redo");
    }
}

/// Steps of a batch that take each other back bring back the steps to redo from before the first of them, also when an
/// Undo step or an action between them left and cleared others.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn canceling_steps_bring_back_the_redo_from_before_the_first_of_them() {
    let square = moved_square().1;
    let by = |dx: i32| move_object(square, dx);
    let [undo, redo] = ["edit.undo", "edit.redo"].map(|command| json!({"command": command, "params": {}}));
    let between = json!([by(1), by(2), undo, by(-1)]);
    let action = json!({"command": "action.batch", "params": {"source": "datasets", "commands": between}});
    for commands in [between.clone(), json!([by(1), undo, redo, by(-1)]), json!([by(20), action, by(-20)]), json!([action, by(20), action, by(-20)])]
    {
        let (mut s, _) = moved_square();
        run(&mut s, "dataset.new", json!({"name": "One"}));
        run(&mut s, "dataset.select", json!({"name": "One"}));
        run(&mut s, "object.move", by(5)["params"].clone());
        run(&mut s, "edit.undo", json!({}));
        let count = steps(&s);
        assert_eq!((left_edge(&s, square), count.1), (Some(15.0), 1));
        run(&mut s, "command.batch", json!({ "commands": commands }));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), count), "{commands}");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(20.0), (count.0 + 1, 0)), "{commands}: Redo");
    }
}

#[test]
fn canceling_moves_keep_the_redo_created_by_an_undo_in_the_batch() {
    let (mut s, square) = isolated_square();
    let by = |dx| move_object(square, dx);
    run(&mut s, "object.move", by(5)["params"].clone());
    run(&mut s, "edit.undo", json!({}));
    let count = steps(&s);
    assert_eq!((left_edge(&s, square), count.1), (Some(10.0), 1));

    let undo = json!({"command": "edit.undo", "params": {}});
    let leave = json!({"command": "object.exitIsolation", "params": {}});
    run(&mut s, "command.batch", json!({"commands": [by(1), undo, by(2), leave, by(-2)]}));

    assert_eq!((left_edge(&s, square), steps(&s)), (Some(10.0), count));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(11.0), (count.0 + 1, 0)));
}

#[test]
fn clearing_automatic_plane_positioning_between_canceling_moves_keeps_redo() {
    use craft_geom::Point;
    use vectorcraft_tools::distort::perspective::{PerspectiveGrid, Plane};

    let (mut s, square) = isolated_square();
    let by = |dx| move_object(square, dx);
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    run(&mut s, "perspective.plane.set", json!({"plane": "left"}));
    run(&mut s, "object.move", by(5)["params"].clone());
    run(&mut s, "edit.undo", json!({}));
    let grid = PerspectiveGrid::current(&s.doc().unwrap().doc);
    let at = grid.to_page(Plane::Left, Point::new(3.0 * grid.cell, 2.0 * grid.cell)).unwrap();
    let held = run(&mut s, "perspective.plane.infer", json!({"at": [at.x, at.y], "tolerance": 1}));
    let count = steps(&s);
    assert_eq!((held["active"].as_bool(), left_edge(&s, square), count.1), (Some(true), Some(10.0), 1));

    let leave = json!({"command": "object.exitIsolation", "params": {}});
    let clear = json!({"command": "perspective.plane.infer", "params": {"clear": true}});
    run(&mut s, "command.batch", json!({"commands": [by(2), leave, clear, by(-2)]}));

    assert_eq!((left_edge(&s, square), steps(&s)), (Some(10.0), count));
    assert!(!PerspectiveGrid::positioning(&s.doc().unwrap().doc));
    run(&mut s, "edit.redo", json!({}));
    assert_eq!(left_edge(&s, square), Some(15.0));
    assert!(!PerspectiveGrid::positioning(&s.doc().unwrap().doc));
}

/// An action on data sets that runs as a step of a batch undoes the last of the steps before it. When its own steps take
/// each other back, the steps to redo from before the batch stay cleared: they go on from a document without the batch's
/// earlier move.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_action_in_a_batch_undoes_one_step_and_brings_no_older_steps_back_to_redo() {
    let square = moved_square().1;
    let by = |dx: i32| move_object(square, dx);
    let undo = json!({"command": "edit.undo", "params": {}});
    // The batch's steps before the action, the action's steps and how many steps to redo they leave.
    for (mut batch, commands, to_redo) in [(vec![by(20)], json!([by(1), by(2), undo, by(-1)]), 0), (vec![by(20), by(3)], json!([undo]), 1)] {
        let (mut s, _) = moved_square();
        run(&mut s, "dataset.new", json!({"name": "One"}));
        run(&mut s, "dataset.select", json!({"name": "One"}));
        run(&mut s, "object.move", json!({"ids": [square.0], "dx": 5, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let count = steps(&s);
        assert_eq!((left_edge(&s, square), count.1), (Some(15.0), 1));
        let action = batch.len();
        batch.push(json!({"command": "action.batch", "params": {"source": "datasets", "commands": commands}}));
        let reply = run(&mut s, "command.batch", json!({"commands": batch}));
        assert_eq!(reply["results"][action]["failed"], 0, "{reply}");
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(35.0), (count.0 + 1, to_redo)), "{commands}");
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(left_edge(&s, square), Some(15.0), "{commands}: Undo");
    }
}

/// A batch that replaces a saved selection with the same objects, or that edits the perspective grid to hide it, leaves
/// nothing to redo, also when the moves of an action after that take each other back: its own step cleared the steps to
/// redo. They stay when the command before the action records no undo step.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn an_action_that_changes_nothing_keeps_redo_only_without_a_step_before_it() {
    let hide = |command: &str| json!({"command": command, "params": {"visible": false}});
    let replace = vec![
        json!({"command": "select.editSaved", "params": {"name": "Saved", "delete": true}}),
        json!({"command": "select.save", "params": {"name": "Saved"}}),
    ];
    for (before, added) in [(replace, 1), (vec![hide("perspective.grid.set")], 1), (vec![hide("perspective.grid.show")], 0)] {
        let (mut s, square) = moved_square();
        run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
        run(&mut s, "dataset.new", json!({"name": "One"}));
        run(&mut s, "dataset.select", json!({"name": "One"}));
        select(&mut s, &[square]);
        run(&mut s, "select.save", json!({"name": "Saved"}));
        run(&mut s, "object.move", json!({"dx": 5, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let count = steps(&s);
        assert_eq!((left_edge(&s, square), count.1), (Some(15.0), 1));
        let by = |dx: i32| move_object(square, dx);
        let undo = json!({"command": "edit.undo", "params": {}});
        let mut batch = before.clone();
        batch.push(json!({"command": "action.batch", "params": {"source": "datasets", "commands": [by(1), by(2), undo, by(-1)]}}));
        let reply = run(&mut s, "command.batch", json!({ "commands": batch }));
        assert_eq!(reply["results"][before.len()]["failed"], 0, "{before:?}: {reply}");
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), (count.0 + added, 1 - added)), "{before:?}");
    }
}

/// A batch that steps the stroke weight and then converts the colors of new art gives new art both back on Undo, and the
/// batch's on Redo.
#[test]
fn undoing_a_batch_gives_new_art_its_weight_and_its_colors_back() {
    let (mut s, _) = moved_square();
    run(&mut s, "paint.setStroke", json!({"color": "#ff0000"}));
    run(&mut s, "stroke.set", json!({"weight": 2}));
    let before = s.paint.clone();
    let undo = json!({"command": "edit.undo", "params": {}});
    let weight = json!({"command": "stroke.weightUp", "params": {}});
    let colors = json!({"command": "file.documentColorMode", "params": {"mode": "cmyk"}});
    run(&mut s, "command.batch", json!({"commands": [weight, move_by(1), undo, colors]}));
    let after = s.paint.clone();
    assert!(after.stroke_width > before.stroke_width && after.stroke != before.stroke, "the batch changes both");
    run(&mut s, "edit.undo", json!({}));
    assert!(s.paint == before, "Undo gives new art {} pt", s.paint.stroke_width);
    run(&mut s, "edit.redo", json!({}));
    assert!(s.paint == after, "Redo gives new art {} pt", s.paint.stroke_width);
}

/// Steps of a batch that take each other back leave no undo step, also with a brush chosen between them, which stays. Redo
/// brings back the step that an Undo step took back.
#[test]
fn a_batch_with_an_undo_step_that_ends_where_it_began_adds_no_undo_step() {
    let undo = json!({"command": "edit.undo", "params": {}});
    let brush = json!({"command": "brush.setCurrent", "params": {"name": "Charcoal"}});
    for (commands, chosen) in
        [(json!([move_by(3), move_by(-3), move_by(5), undo]), false), (json!([move_by(3), brush, move_by(-3), move_by(5), undo]), true)]
    {
        let (mut s, square) = moved_square();
        let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
        run(&mut s, "command.batch", json!({"commands": commands}));
        let st = s.doc().unwrap();
        assert!(chosen || st.same_content(&before), "{commands}");
        assert_eq!(vectorcraft_brush::current(&st.doc).as_deref() == Some("Charcoal"), chosen, "{commands}");
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), (count.0, 1)), "{commands}");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(20.0), (count.0 + 1, 0)), "{commands}");
    }
}

/// A batch takes one place in a full history, however many steps it has before an Undo step. A batch that fails leaves the
/// history and its limit as they were.
#[test]
fn a_batch_with_an_undo_step_takes_one_place_in_the_history() {
    let (mut s, square) = moved_square();
    let count = steps(&s);
    let limit = count.0 + 1;
    s.doc_mut().unwrap().history.limit = limit;
    let before = s.doc().unwrap().doc.clone();
    let undo = json!({"command": "edit.undo", "params": {}});
    let failing = json!({"command": "no.such.command", "params": {}});
    s.execute("command.batch", &json!({"commands": [move_by(1), move_by(1), undo, failing]})).unwrap_err();
    assert!(s.doc().unwrap().same_content(&before));
    assert_eq!((steps(&s), s.doc().unwrap().history.limit), (count, limit));

    run(&mut s, "command.batch", json!({"commands": [move_by(1), move_by(1), move_by(1), move_by(1), undo]}));
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(18.0), (limit, 1)));
    assert_eq!(s.doc().unwrap().history.limit, limit);
    for x in [15.0, 10.0] {
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(left_edge(&s, square), Some(x));
    }
}

/// A batch lets none of its steps go before it joins them, also past the memory budget, past a limit that one of its steps
/// sets and in a document that it opens. The limits apply again when it ends.
#[test]
fn a_batch_lets_none_of_its_steps_go_before_it_joins_them() {
    let moves = |n: usize| vec![move_by(1); n];
    let undo = || vec![json!({"command": "edit.undo", "params": {}})];
    let set_limit = json!({"key": "historyStates", "value": 5});
    let limit_step = vec![json!({"command": "prefs.set", "params": set_limit})];
    // The memory budget, the steps, the square's left edge after them and the limit that they set.
    let cases = [
        (0, [moves(History::MIN_STEPS + 4), undo()].concat(), 26.0, None),
        (usize::MAX, [moves(3), limit_step, moves(4), undo()].concat(), 21.0, Some(5)),
    ];
    for (budget, commands, x, limit) in cases {
        let (mut s, square) = moved_square();
        let count = steps(&s);
        let history = &mut s.doc_mut().unwrap().history;
        history.byte_budget = budget;
        let limit = limit.unwrap_or(history.limit);
        run(&mut s, "command.batch", json!({ "commands": commands }));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(x), (count.0 + 1, 1)), "budget {budget}");
        let history = &s.doc().unwrap().history;
        assert_eq!((history.byte_budget, history.limit), (budget, limit));
        run(&mut s, "edit.undo", json!({}));
        assert_eq!(left_edge(&s, square), Some(15.0), "budget {budget}: Undo");
    }

    let (mut s, _) = moved_square();
    run(&mut s, "prefs.set", set_limit);
    let drawing = vec![
        json!({"command": "file.new", "params": {"width": 200, "height": 200}}),
        json!({"command": "shape.rectangle", "params": {"x": 10, "y": 10, "width": 20, "height": 20}}),
    ];
    let commands = [drawing, moves(6), undo()].concat();
    run(&mut s, "command.batch", json!({ "commands": commands }));
    let square = s.doc().unwrap().selection.objects[0];
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), (1, 1)));
    run(&mut s, "edit.undo", json!({}));
    assert!(s.doc().unwrap().doc.node(square).is_none(), "Undo goes back to the new document");
}

/// The current brush changes without an undo step, also in a batch. An Undo step after it takes back the edit before the
/// batch.
#[test]
fn a_batch_that_only_chooses_a_brush_adds_no_undo_step() {
    let (mut s, square) = moved_square();
    let count = steps(&s);
    let brush = |name: &str| json!({"command": "brush.setCurrent", "params": {"name": name}});
    run(&mut s, "command.batch", json!({"commands": [brush("Charcoal")]}));
    assert_eq!(steps(&s), count);
    let undo = json!({"command": "edit.undo", "params": {}});
    run(&mut s, "command.batch", json!({"commands": [brush("Bristle Round"), undo]}));
    assert_eq!((left_edge(&s, square), steps(&s)), (Some(10.0), (count.0 - 1, 1)));
}

/// `perspective.grid.show` hides the grid without an undo step, and `perspective.grid.set` with one. Both do so in a batch,
/// too, alone and between moves that take each other back. The step stays one after an Undo and a Redo in the batch.
#[test]
fn a_batch_records_a_step_for_a_view_option_only_when_its_command_does() {
    for (command, added) in [("perspective.grid.show", 0), ("perspective.grid.set", 1)] {
        let hide = json!({"command": command, "params": {"visible": false}});
        let (undo, redo) = (json!({"command": "edit.undo", "params": {}}), json!({"command": "edit.redo", "params": {}}));
        let mut batches = vec![None, Some(json!([hide])), Some(json!([move_by(1), hide, move_by(2), undo, move_by(-1)]))];
        if added > 0 {
            batches.push(Some(json!([hide, undo, redo, move_by(1), move_by(2), undo, move_by(-1)])));
        }
        for batch in batches {
            let (mut s, square) = moved_square();
            run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
            let count = steps(&s);
            match &batch {
                Some(commands) => run(&mut s, "command.batch", json!({ "commands": commands })),
                None => run(&mut s, command, hide["params"].clone()),
            };
            assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), (count.0 + added, 0)), "{command} in {batch:?}");
            let shown = |s: &mut Session| run(s, "perspective.grid.get", json!({}))["grid"]["visible"].clone();
            assert_eq!(shown(&mut s), json!(false), "{command} in {batch:?}");
            if added > 0 {
                run(&mut s, "edit.undo", json!({}));
                assert_eq!(shown(&mut s), json!(true), "{command} in {batch:?}: Undo");
            }
        }
    }
}

/// Edits of the perspective grid that take each other back in a batch leave no step and keep the step to redo, also beside a
/// command that records none: one that chooses a brush, or one that hides the grid. What that command did stays.
#[test]
fn edits_that_take_each_other_back_leave_no_step_beside_a_choice() {
    let lock = |locked: bool| json!({"command": "perspective.grid.set", "params": {"locked": locked}});
    let undo = json!({"command": "edit.undo", "params": {}});
    let brush = json!({"command": "brush.setCurrent", "params": {"name": "Charcoal"}});
    let hide = json!({"command": "perspective.grid.show", "params": {"visible": false}});
    for choice in [&brush, &hide] {
        for commands in [json!([lock(true), choice, lock(false)]), json!([lock(true), choice, move_by(2), undo, lock(false)])] {
            let (mut s, square) = moved_square();
            run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
            run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
            run(&mut s, "edit.undo", json!({}));
            let count = steps(&s);
            run(&mut s, "command.batch", json!({ "commands": commands }));
            assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), count), "{commands}");
            let chosen = vectorcraft_brush::current(&s.doc().unwrap().doc).as_deref() == Some("Charcoal");
            let shown = run(&mut s, "perspective.grid.get", json!({}))["grid"]["visible"].clone();
            assert_eq!((chosen, shown), (choice == &brush, json!(choice == &brush)), "{commands}");
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(left_edge(&s, square), Some(16.0), "{commands}: Redo");
        }
    }
}

/// A batch hides the perspective grid as an edit and leaves isolation, which makes that edit an undo step. Showing the grid
/// again records no step, so the batch leaves none and keeps the step to redo. A grid that stays hidden keeps the step.
#[test]
fn a_step_taken_back_by_a_command_that_records_none_is_dropped_from_a_batch() {
    let hide = json!({"command": "perspective.grid.set", "params": {"visible": false}});
    let leave = json!({"command": "object.exitIsolation", "params": {}});
    let show = json!({"command": "perspective.grid.show", "params": {"visible": true}});
    for (commands, shown) in [(json!([hide, leave, show]), true), (json!([hide, show, leave]), true), (json!([hide, leave]), false)] {
        let (mut s, square) = isolated_square();
        run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
        run(&mut s, "object.move", json!({"ids": [square.0], "dx": 1, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let (to_undo, to_redo) = steps(&s);
        assert!(s.doc().unwrap().isolation.is_some() && to_redo == 1, "{commands}");
        run(&mut s, "command.batch", json!({ "commands": commands }));
        assert!(s.doc().unwrap().isolation.is_none(), "{commands}");
        let visible = run(&mut s, "perspective.grid.get", json!({}))["grid"]["visible"].clone();
        let left = if shown { (to_undo, 1) } else { (to_undo + 1, 0) };
        assert_eq!((visible, steps(&s)), (json!(shown), left), "{commands}");
        if shown {
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(left_edge(&s, square), Some(11.0), "{commands}: Redo");
        } else {
            run(&mut s, "edit.undo", json!({}));
            let visible = run(&mut s, "perspective.grid.get", json!({}))["grid"]["visible"].clone();
            assert_eq!(visible, json!(true), "{commands}: Undo");
        }
    }
}

/// A batch takes back its own edits and then moves the square in an undo group that it leaves open, with the move done or
/// undone. A cancel of the group brings back the step to redo from before the batch.
#[test]
fn canceling_a_group_after_edits_that_take_each_other_back_keeps_redo() {
    let hide = json!({"command": "perspective.grid.set", "params": {"visible": false}});
    let show = json!({"command": "perspective.grid.show", "params": {"visible": true}});
    // The steps before an Undo step are undo steps of their own until the batch ends.
    let grouped = [
        json!({"command": "edit.undoGroup.begin", "params": {}}),
        move_by(4),
        json!({"command": "edit.undo", "params": {}}),
        json!({"command": "edit.redo", "params": {}}),
    ];
    let moves = [move_by(1), move_by(-1)];
    let grid = [hide, show];
    for (edits, moved) in [(&moves, true), (&moves, false), (&grid, true), (&grid, false)] {
        let grouped = if moved { &grouped[..] } else { &grouped[..3] };
        let (mut s, square) = moved_square();
        run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
        run(&mut s, "object.move", json!({"dx": 1, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let count = steps(&s);
        let commands: Vec<&Value> = edits.iter().chain(grouped).collect();
        run(&mut s, "command.batch", json!({ "commands": commands }));
        let after = if moved { (Some(19.0), (count.0 + 1, 0)) } else { (Some(15.0), (count.0, 1)) };
        assert_eq!((left_edge(&s, square), steps(&s)), after, "{edits:?}, moved: {moved}");
        run(&mut s, "edit.undoGroup.end", json!({"cancel": true}));
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), count), "{edits:?}, moved: {moved}, canceled");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!(left_edge(&s, square), Some(16.0), "{edits:?}, moved: {moved}, Redo");
    }
}

/// A batch that changes the cell size of the perspective grid and hides the grid: Undo brings back the cell size and leaves
/// the grid hidden.
#[test]
fn undo_of_a_batch_brings_back_a_grid_that_the_batch_also_hides() {
    let mut s = session();
    run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
    let grid = |s: &mut Session| {
        let grid = run(s, "perspective.grid.get", json!({}))["grid"].clone();
        (grid["cell"].as_f64().unwrap(), grid["visible"].as_bool().unwrap())
    };
    let ((cell, _), count) = (grid(&mut s), steps(&s));
    let wider = json!({"command": "perspective.grid.set", "params": {"cell": cell + 10.0}});
    let hide = json!({"command": "perspective.grid.show", "params": {"visible": false}});
    run(&mut s, "command.batch", json!({"commands": [wider, hide]}));
    assert_eq!((grid(&mut s), steps(&s)), ((cell + 10.0, false), (count.0 + 1, 0)));
    run(&mut s, "edit.undo", json!({}));
    assert_eq!((grid(&mut s), steps(&s)), ((cell, false), (count.0, 1)));
}

/// A batch hides the perspective grid as an edit, takes that back and redoes it, and then shows the grid with the command
/// that records no step. No undo step is left for the grid, and the step to redo from before the batch stays. Beside a
/// move, Undo takes back the move alone and leaves a grid that was hidden after the batch as it is. Without the command
/// that shows the grid, Undo and Redo of the batch show and hide it.
#[test]
fn a_step_redone_in_a_batch_and_then_taken_back_leaves_the_grid_out_of_undo() {
    let hide = json!({"command": "perspective.grid.set", "params": {"visible": false}});
    let show = json!({"command": "perspective.grid.show", "params": {"visible": true}});
    let (undo, redo) = (json!({"command": "edit.undo", "params": {}}), json!({"command": "edit.redo", "params": {}}));
    let shown = |s: &mut Session| run(s, "perspective.grid.get", json!({}))["grid"]["visible"] == json!(true);
    // The commands, how far they move the square, and whether they leave the grid shown.
    for (commands, dx, left_shown) in [
        (json!([hide, undo, redo, show]), 0, true),
        (json!([hide, undo, redo, show, move_by(1)]), 1, true),
        (json!([move_by(1), hide, undo, redo, show]), 1, true),
        (json!([hide, undo, redo, move_by(1)]), 1, false),
    ] {
        let (mut s, square) = moved_square();
        run(&mut s, "perspective.grid.preset", json!({"kind": 2}));
        run(&mut s, "object.move", json!({"dx": 3, "dy": 0}));
        run(&mut s, "edit.undo", json!({}));
        let count = steps(&s);
        run(&mut s, "command.batch", json!({ "commands": commands }));
        assert_eq!(shown(&mut s), left_shown, "{commands}");
        if dx == 0 {
            assert_eq!((left_edge(&s, square), steps(&s)), (Some(15.0), count), "{commands}");
            run(&mut s, "edit.redo", json!({}));
            assert_eq!(left_edge(&s, square), Some(18.0), "{commands}: Redo");
            continue;
        }
        assert_eq!((left_edge(&s, square), steps(&s)), (Some(16.0), (count.0 + 1, 0)), "{commands}");
        if left_shown {
            run(&mut s, "perspective.grid.show", json!({"visible": false}));
        }
        run(&mut s, "edit.undo", json!({}));
        assert_eq!((left_edge(&s, square), shown(&mut s)), (Some(15.0), !left_shown), "{commands}: Undo");
        run(&mut s, "edit.redo", json!({}));
        assert_eq!((left_edge(&s, square), shown(&mut s)), (Some(16.0), false), "{commands}: Redo");
    }
}

/// An undo scope taken back leaves the document, the selection and the undo steps it began with. The document counts a
/// restore only when the scope gave out an object ID, which another object can take afterward.
#[test]
fn an_undo_scope_taken_back_leaves_what_it_began_with() {
    let (mut s, square) = moved_square();
    let (before, count) = (s.doc().unwrap().doc.clone(), steps(&s));
    let other = json!({"x": 100, "y": 0, "width": 10, "height": 10});
    for (command, params, counted) in [("object.move", json!({"dx": 3, "dy": 0}), 0), ("shape.rectangle", other, 1)] {
        let restores = s.doc().unwrap().history_restores;
        let scope = s.begin_undo_scope().unwrap();
        run(&mut s, command, params);
        assert!(!s.doc().unwrap().same_content(&before), "{command}");
        assert!(s.take_back_undo_scope(scope), "{command}");
        let st = s.doc().unwrap();
        assert!(st.same_content(&before), "{command}");
        assert_eq!(st.selection.objects[..], [square], "{command}");
        assert_eq!(st.history_restores, restores + counted, "{command}");
        assert_eq!(steps(&s), count, "{command}");
    }
}
