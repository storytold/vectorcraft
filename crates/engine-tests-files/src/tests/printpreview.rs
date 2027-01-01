//! `print.preview`'s pages say where the art lands (what the Print dialog's preview draws): the
//! transform from the document onto the page, the region each page prints and its trim box.

use serde_json::{Value, json};

use crate::*;

/// `print.preview {settings}`'s first page.
fn first_sheet(s: &mut Session, settings: Value) -> Value {
    s.execute("print.preview", &json!({ "settings": settings })).unwrap()["sheets"][0].clone()
}

/// `[a, b, c, d, e, f]` applied to (x, y).
fn apply(t: &Value, (x, y): (f64, f64)) -> (f64, f64) {
    let n = |i: usize| t[i].as_f64().unwrap();
    (n(0) * x + n(2) * y + n(4), n(1) * x + n(3) * y + n(5))
}

fn close(a: (f64, f64), b: (f64, f64)) -> bool {
    (a.0 - b.0).abs() < 1e-6 && (a.1 - b.1).abs() < 1e-6
}

#[test]
fn pages_place_the_artboard_on_the_trim_box() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("document.setup", &json!({"bleed": 9})).unwrap();
    // Centred on Letter, turned landscape for the wide artboard.
    let p = first_sheet(&mut s, json!({}));
    assert_eq!((p["width"].clone(), p["height"].clone()), (json!(792.0), json!(612.0)));
    assert_eq!(p["trim"], json!([246.0, 206.0, 546.0, 406.0]));
    assert!(close(apply(&p["transform"], (0.0, 0.0)), (246.0, 206.0)) && close(apply(&p["transform"], (300.0, 200.0)), (546.0, 406.0)));
    assert_eq!(p["area"], json!([-9.0, -9.0, 309.0, 209.0]), "the artboard with the document's bleed");
    // Flipped, the artboard's top-left corner lands on the trim box's bottom-right one.
    let p = first_sheet(
        &mut s,
        json!({"autoRotate": false, "orientation": "landscapeFlipped", "scaling": "custom", "scale": {"width": 50, "height": 50}}),
    );
    let t = &p["trim"];
    assert!(close(apply(&p["transform"], (0.0, 0.0)), (t[2].as_f64().unwrap(), t[3].as_f64().unwrap())), "{p}");
    assert_eq!(p["scale"], json!([50.0, 50.0]));
    // A tile prints its part of the artboard.
    let v = s.execute("print.preview", &json!({"settings": {"scaling": "tileFull", "scale": {"width": 400, "height": 400}}})).unwrap();
    let tiles = v["tiles"][0]["tiles"].as_array().unwrap();
    for (sheet, tile) in v["sheets"].as_array().unwrap().iter().zip(tiles) {
        let (a, t) = (&sheet["area"], tile);
        for i in 0..4 {
            let inside =
                if i < 2 { a[i].as_f64().unwrap() >= t[i].as_f64().unwrap() - 1e-6 } else { a[i].as_f64().unwrap() <= t[i].as_f64().unwrap() + 1e-6 };
            assert!(inside, "{a} within {t}");
        }
    }
}

#[test]
fn a_print_preset_lays_out_its_settings_with_settings_over_them() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 4})).unwrap();
    s.execute("print.setup", &json!({"settings": {"media": "a4"}})).unwrap();
    s.execute("print.presets.save", &json!({"name": "Sheet", "settings": {"artboards": "range", "range": "4"}})).unwrap();
    let v = s.execute("print.preview", &json!({"preset": "Sheet", "settings": {"artboards": "range", "range": "3"}})).unwrap();
    assert_eq!((v["pages"].clone(), v["sheets"][0]["artboard"].clone()), (json!(1), json!(2)), "{v}");
    assert_eq!(v["settings"]["media"], "letter", "the preset's paper, not the document's");
    let v = s.execute("print.preview", &json!({"preset": "Sheet"})).unwrap();
    assert_eq!((v["pages"].clone(), v["sheets"][0]["artboard"].clone()), (json!(1), json!(3)));
    assert_eq!(s.doc().unwrap().doc.print_setup.as_ref().unwrap()["media"], "a4", "the preview keeps nothing");
}

/// Point type at (`x`, `y`) in `family` → its id.
fn type_in(s: &mut Session, x: f64, y: f64, family: &str) -> u64 {
    s.execute("text.create", &json!({"x": x, "y": y, "text": "Ab", "font": family, "style": "Regular"})).unwrap()["id"].as_u64().unwrap()
}

/// The warnings in `v` about type in the fallback font.
fn fallback_warnings(v: &Value) -> Vec<&str> {
    v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(|w| w.contains("fallback font")).collect()
}

/// `print.preview {settings}`'s warnings about type in the fallback font.
fn preview_fallback(s: &mut Session, settings: Value) -> Vec<String> {
    let v = s.execute("print.preview", &json!({ "settings": settings })).unwrap();
    fallback_warnings(&v).into_iter().map(str::to_string).collect()
}

#[test]
fn type_that_prints_in_the_fallback_font_is_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    type_in(&mut s, 10.0, 50.0, vectorcraft_text::FALLBACK_FAMILY);
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "an installed family");
    // The warning PDF export gives.
    let id = type_in(&mut s, 10.0, 100.0, "Nonexistent Sans Probe");
    let export = s.execute("document.exportPdf", &json!({})).unwrap();
    let warned = preview_fallback(&mut s, json!({}));
    assert_eq!(warned, fallback_warnings(&export));
    assert!(warned.first().is_some_and(|w| w.contains("Nonexistent Sans Probe")), "{warned:?}");
    // A hidden object doesn't print.
    s.execute("object.setProps", &json!({"ids": [id], "visible": false})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new());
}

#[test]
fn fallback_fonts_count_only_layers_and_artboards_that_print() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    // On the second artboard, the type prints only when that artboard does.
    let r = s.doc().unwrap().doc.artboards[1].rect;
    type_in(&mut s, r.x0 + 10.0, r.y0 + 50.0, "Nonexistent Sans Probe");
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1"})), Vec::<String>::new());
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "2"})).len(), 1);
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
    // On a hidden layer, the type prints only with Print Layers: All.
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    type_in(&mut s, 10.0, 50.0, "Nonexistent Sans Probe");
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    for (layers, warns) in [("visiblePrintable", false), ("visible", false), ("all", true)] {
        let warned = preview_fallback(&mut s, json!({"artboards": "range", "range": "1", "printLayers": layers}));
        assert_eq!(!warned.is_empty(), warns, "{layers}");
    }
    // Template layers never print.
    s.execute("layer.setProps", &json!({"id": layer, "template": true})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1", "printLayers": "all"})), Vec::<String>::new());
}

#[test]
fn type_that_does_not_fit_its_frame_counts_only_where_it_shows() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let area = json!({"width": 100, "height": 20});
    let p = json!({"x": 10, "y": 10, "text": "Ab\nCd\nEf\nGh", "font": vectorcraft_text::FALLBACK_FAMILY, "size": 12, "area": area});
    let id = s.execute("text.create", &p).unwrap()["id"].as_u64().unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "font": "Nonexistent Sans Probe", "start": 9, "end": 11})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "only the first line shows");
    s.execute("text.areaOptions", &json!({"ids": [id], "height": 150})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
    // Nor does the pattern of characters that don't show.
    let tile = type_in(&mut s, 0.0, 15.0, "Pattern Probe Sans");
    s.execute("select.set", &json!({"ids": [tile]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Words", "width": 40, "height": 40})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [tile]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "font": vectorcraft_text::FALLBACK_FAMILY})).unwrap();
    s.execute("text.setStyle", &json!({"ids": [id], "tracking": 10, "start": 9, "end": 11})).unwrap();
    s.edit("pattern", |d, _| {
        if let vectorcraft_doc::NodeKind::Text(t) = &mut d.node_mut(vectorcraft_doc::NodeId(id)).unwrap().kind {
            t.runs.last_mut().unwrap().style.fill = vectorcraft_color::Paint::Pattern { pattern: "Words".into(), xf: Default::default() };
        }
        Ok(())
    })
    .unwrap();
    assert!(preview_fallback(&mut s, json!({}))[0].contains("Pattern Probe Sans"));
    s.execute("text.areaOptions", &json!({"ids": [id], "height": 20})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new());
}

/// Area type 100 × 20 pt at (`x`, `y`) holding four lines, of which the first shows → its id.
fn overset(s: &mut Session, x: f64, y: f64) -> u64 {
    let v = s.execute("text.create", &json!({"x": x, "y": y, "text": "Ab\nCd\nEf\nGh", "size": 12, "area": {"width": 100, "height": 20}})).unwrap();
    assert_eq!(v["overflow"], json!([v["id"]]), "{v}");
    v["id"].as_u64().unwrap()
}

/// `print.preview {settings}`'s warnings about type that doesn't fit its frame.
fn preview_overflow(s: &mut Session, settings: Value) -> Vec<String> {
    let v = s.execute("print.preview", &json!({ "settings": settings })).unwrap();
    let over = |w: &&str| w.contains("fit its frame") || w.contains("fit their frames");
    v["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).filter(over).map(str::to_string).collect()
}

#[test]
fn type_that_does_not_fit_its_frame_is_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = overset(&mut s, 10.0, 10.0);
    let one = format!("1 text object doesn't fit its frame: the text past the end of the frame doesn't print (id {id})");
    assert_eq!(preview_overflow(&mut s, json!({})), [one]);
    // A frame that holds its text, or a hidden object, leaves nothing out.
    s.execute("text.areaOptions", &json!({"ids": [id], "height": 150})).unwrap();
    assert_eq!(preview_overflow(&mut s, json!({})), Vec::<String>::new());
    s.execute("text.areaOptions", &json!({"ids": [id], "height": 20})).unwrap();
    s.execute("object.setProps", &json!({"ids": [id], "visible": false})).unwrap();
    assert_eq!(preview_overflow(&mut s, json!({})), Vec::<String>::new());
    s.execute("object.setProps", &json!({"ids": [id], "visible": true})).unwrap();
    // Type on a path that runs past the path's end.
    let path = s.execute("path.create", &json!({"d": "M10 150 L60 150"})).unwrap()["id"].clone();
    let on = s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Longer than its path"})).unwrap();
    assert_eq!(on["overflow"], json!([on["id"]]), "{on}");
    let both = format!("2 text objects don't fit their frames: the text past the end of each frame doesn't print (ids {id}, {})", on["id"]);
    assert_eq!(preview_overflow(&mut s, json!({})), [both]);
    // Past 20, the first 20 ids and how many more.
    let mut ids = vec![id, on["id"].as_u64().unwrap()];
    ids.extend((0..20).map(|i| overset(&mut s, 150.0, f64::from(i) * 5.0)));
    let named: Vec<String> = ids[..20].iter().map(u64::to_string).collect();
    let many =
        format!("22 text objects don't fit their frames: the text past the end of each frame doesn't print (ids {} and 2 more)", named.join(", "));
    assert_eq!(preview_overflow(&mut s, json!({})), [many]);
}

#[test]
fn type_that_does_not_fit_counts_only_layers_and_artboards_that_print() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    let r = s.doc().unwrap().doc.artboards[1].rect;
    overset(&mut s, r.x0 + 10.0, r.y0 + 10.0);
    assert_eq!(preview_overflow(&mut s, json!({"artboards": "range", "range": "1"})), Vec::<String>::new());
    assert_eq!(preview_overflow(&mut s, json!({"artboards": "range", "range": "2"})).len(), 1);
    // On a hidden layer, the type prints only with Print Layers: All.
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    overset(&mut s, 10.0, 10.0);
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    for (layers, warns) in [("visiblePrintable", false), ("visible", false), ("all", true)] {
        let warned = preview_overflow(&mut s, json!({"artboards": "range", "range": "1", "printLayers": layers}));
        assert_eq!(!warned.is_empty(), warns, "{layers}");
    }
    // A layer that doesn't print.
    s.execute("layer.setProps", &json!({"id": layer, "visible": true, "printable": false})).unwrap();
    assert_eq!(preview_overflow(&mut s, json!({"artboards": "range", "range": "1"})), Vec::<String>::new());
    assert_eq!(preview_overflow(&mut s, json!({"artboards": "range", "range": "1", "printLayers": "visible"})).len(), 1);
}

#[test]
fn type_that_does_not_fit_is_named_only_among_the_objects_of_the_document() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = overset(&mut s, 10.0, 10.0);
    assert_eq!(preview_overflow(&mut s, json!({})).len(), 1);
    s.execute("symbol.new", &json!({"name": "Label", "ids": [id]})).unwrap();
    assert_eq!(preview_overflow(&mut s, json!({})), Vec::<String>::new(), "the art of a symbol");
}

#[test]
fn a_threaded_story_is_named_only_when_its_last_frame_does_not_hold_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 300})).unwrap();
    let story = "The quick brown fox jumps over the lazy dog. ".repeat(8);
    let a = s.execute("text.create", &json!({"x": 10, "y": 10, "text": story, "area": {"width": 150, "height": 60}})).unwrap();
    assert_eq!(a["overflow"], json!([a["id"]]), "{a}");
    let b = s.execute("shape.rectangle", &json!({"x": 200, "y": 10, "width": 150, "height": 200})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [a["id"], b]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    assert_eq!(preview_overflow(&mut s, json!({})), Vec::<String>::new(), "the second frame holds the rest");
    s.execute("text.editRange", &json!({"id": a["id"], "start": 0, "end": 0, "insert": story.repeat(4)})).unwrap();
    let warned = preview_overflow(&mut s, json!({}));
    assert!(warned.len() == 1 && warned[0].ends_with(&format!("(id {b})")), "{warned:?}");
}

#[test]
fn type_of_an_artboard_larger_than_the_paper_counts_only_on_the_paper() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 2000, "height": 200})).unwrap();
    type_in(&mut s, 1800.0, 100.0, "Nonexistent Sans Probe");
    // At 100% the middle of the artboard prints on Letter paper.
    assert_eq!(preview_fallback(&mut s, json!({"scaling": "none"})), Vec::<String>::new());
    for scaling in ["fit", "tileFull"] {
        assert_eq!(preview_fallback(&mut s, json!({ "scaling": scaling })).len(), 1, "{scaling}");
    }
}

#[test]
fn symbol_instances_and_inline_graphics_print_the_type_of_their_symbol() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    let r = s.doc().unwrap().doc.artboards[1].rect;
    let id = type_in(&mut s, r.x0 + 10.0, r.y0 + 50.0, "Nonexistent Sans Probe");
    s.execute("symbol.new", &json!({"name": "Label", "ids": [id]})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1"})), Vec::<String>::new());
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "2"})).len(), 1);
    // An inline graphic in type on the first artboard prints its symbol's art.
    let id = type_in(&mut s, 10.0, 50.0, vectorcraft_text::FALLBACK_FAMILY);
    s.execute("text.insertInline", &json!({"id": id, "at": 0, "symbol": "Label"})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1"})).len(), 1);
}

#[test]
fn a_placed_document_prints_its_type() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 100, "height": 50})).unwrap();
    type_in(&mut src, 10.0, 30.0, "Nonexistent Sans Probe");
    let path = std::env::temp_dir().join(format!("vc-printfonts-{}.vectorcraft", std::process::id()));
    std::fs::write(&path, vectorcraft_format::save_file(&src.doc().unwrap().doc)).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("file.place", &json!({"path": path.to_string_lossy(), "at": [150, 100]})).unwrap();
    let _ = std::fs::remove_file(&path);
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
}

#[test]
fn type_prints_where_effects_paint_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    let r = s.doc().unwrap().doc.artboards[1].rect;
    let id = type_in(&mut s, r.x0 + 10.0, r.y0 + 50.0, "Nonexistent Sans Probe");
    // Onto the first artboard.
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id], "params": {"moveH": -r.x0, "moveV": -r.y0}})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1"})).len(), 1);
    assert_eq!(preview_fallback(&mut s, json!({"artboards": "range", "range": "2"})), Vec::<String>::new());
    // A group's shadow reaching the artboard prints the type above it.
    let id = type_in(&mut s, 10.0, -40.0, "Sans Probe Above");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    assert!(!preview_fallback(&mut s, json!({"artboards": "range", "range": "1"}))[0].contains("Sans Probe Above"));
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [group], "params": {"x": 0, "y": 60, "blur": 0}})).unwrap();
    assert!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1"}))[0].contains("Sans Probe Above"));
    // A hidden effect leaves each member of a group printing where it lies.
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 120, "width": 20, "height": 20})).unwrap()["id"].clone();
    let id = type_in(&mut s, r.x0 + 10.0, r.y0 + 150.0, "Sans Probe Hidden");
    s.execute("select.set", &json!({"ids": [shape, id]})).unwrap();
    let both = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "stylize.dropShadow", "ids": [both]})).unwrap();
    s.execute("effect.setParams", &json!({"index": 0, "visible": false, "ids": [both], "item": null})).unwrap();
    assert!(!preview_fallback(&mut s, json!({"artboards": "range", "range": "1"}))[0].contains("Sans Probe Hidden"));
    // A group's own fill, drawn from the glyphs of the type in it and moved onto the artboard, prints it too.
    let id = type_in(&mut s, 10.0, -80.0, "Sans Probe Fill");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    let group = s.execute("object.group", &json!({})).unwrap()["id"].clone();
    assert!(!preview_fallback(&mut s, json!({"artboards": "range", "range": "1"}))[0].contains("Sans Probe Fill"));
    s.execute("appearance.addFill", &json!({})).unwrap();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [group], "item": 0, "params": {"moveV": 100}})).unwrap();
    assert!(preview_fallback(&mut s, json!({"artboards": "range", "range": "1"}))[0].contains("Sans Probe Fill"));
}

#[test]
fn a_pattern_prints_the_type_of_its_tile() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Words", "width": 40, "height": 40})).unwrap();
    s.execute("object.pattern.done", &json!({})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "a pattern no object uses");
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 200, "height": 100})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [shape], "swatch": "Words"})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
    // A hidden fill paints nothing.
    let n = s.doc().unwrap().doc.node(vectorcraft_doc::NodeId(shape.as_u64().unwrap())).unwrap().clone();
    let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
    s.execute("appearance.setItem", &json!({"ids": [shape], "index": fill, "visible": false})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new());
}

#[test]
fn a_brushed_stroke_prints_the_type_of_its_brush() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
    s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [id]})).unwrap();
    s.execute("brush.new", &json!({"type": "art", "name": "Bent", "ids": [id]})).unwrap();
    s.execute("select.set", &json!({"ids": [id]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 200, "height": 100})).unwrap()["id"].clone();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new());
    // An art brush bends paths and leaves type out.
    s.execute("brush.apply", &json!({"name": "Bent", "ids": [shape]})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new());
    s.execute("brush.apply", &json!({"name": "Words", "ids": [shape]})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
}

/// Type "Hi" in a font that is available, on a path or in a frame, whose path or frame has a 1 pt
/// stroke with `brush`.
fn type_on_brushed_path(s: &mut Session, on_path: bool, brush: &str) -> NodeId {
    let made = if on_path {
        let path = s.execute("path.create", &json!({"d": "M20 100 L280 100"})).unwrap()["id"].clone();
        s.execute("text.createInPath", &json!({"path": path, "mode": "onPath", "text": "Hi"})).unwrap()
    } else {
        s.execute("text.create", &json!({"x": 40, "y": 40, "text": "Hi", "size": 12, "area": {"width": 200, "height": 100}})).unwrap()
    };
    let id = NodeId(made["id"].as_u64().unwrap());
    let font = json!({"ids": [id.0], "font": vectorcraft_text::FALLBACK_FAMILY, "style": "Regular"});
    s.execute("text.setStyle", &font).unwrap();
    s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
    s.execute("paint.setStroke", &json!({"color": "#000000"})).unwrap();
    s.execute("stroke.set", &json!({"weight": 1})).unwrap();
    s.execute("stroke.setAdvanced", &json!({"brush": brush})).unwrap();
    id
}

/// The type path of `id`, its own fills and strokes.
fn type_path_paint(d: &mut Document, id: NodeId) -> &mut vectorcraft_doc::Appearance {
    let NodeKind::Text(t) = &mut d.node_mut(id).unwrap().kind else { panic!("not type") };
    t.type_path_paint.as_deref_mut().unwrap()
}

/// Makes scatter brush `name` of type in `font`.
fn scatter_of_type(s: &mut Session, name: &str, font: &str) {
    let label = type_in(s, 0.0, 15.0, font);
    s.execute("brush.new", &json!({"type": "scatter", "name": name, "ids": [label]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
}

/// A 200 × 100 pt rectangle at (40, 40) whose stroke has `brush`.
fn brushed_rectangle(s: &mut Session, brush: &str) -> NodeId {
    let shape = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 200, "height": 100})).unwrap();
    s.execute("brush.apply", &json!({"name": brush, "ids": [shape["id"]]})).unwrap();
    NodeId(shape["id"].as_u64().unwrap())
}

/// A stroke without a width draws none of its brush's type, also beside one that draws.
#[test]
fn a_stroke_without_a_width_prints_no_type_of_its_brush() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    for (name, font) in [("First", "Nonexistent Sans Probe"), ("Second", "Nonexistent Serif Probe")] {
        let label = type_in(&mut s, 0.0, 15.0, font);
        s.execute("brush.new", &json!({"type": "scatter", "name": name, "ids": [label]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
    }
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 200, "height": 100})).unwrap()["id"].as_u64().unwrap();
    s.execute("brush.apply", &json!({"name": "First", "ids": [shape]})).unwrap();
    s.edit("Add a stroke without a width", |d, _| {
        let paint = &mut d.node_mut(NodeId(shape)).unwrap().appearance;
        let mut second = paint.stroke().unwrap().clone();
        second.brush = Some("Second".into());
        second.width = 0.0;
        paint.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));
        Ok(())
    })
    .unwrap();
    let warnings = preview_fallback(&mut s, json!({}));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Nonexistent Sans Probe") && !warnings[0].contains("Nonexistent Serif Probe"), "{}", warnings[0]);
}

/// The frame of area type and the path of type on a path print the type of their brushes, but not
/// one of a stroke that is hidden or has no width. Type in perspective draws neither.
#[test]
fn a_brushed_type_path_prints_the_type_of_its_brush() {
    for on_path in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let label = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
        s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [label]})).unwrap();
        s.execute("brush.new", &json!({"type": "art", "name": "Bent", "ids": [label]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
        // An art brush bends paths and leaves type out.
        let id = type_on_brushed_path(&mut s, on_path, "Bent");
        assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "on a path: {on_path}");
        s.execute("stroke.setAdvanced", &json!({"brush": "Words"})).unwrap();
        assert_eq!(preview_fallback(&mut s, json!({})).len(), 1, "on a path: {on_path}");
        for (visible, width, warnings) in [(false, 1.0, 0), (true, 0.0, 0), (true, 1.0, 1)] {
            s.edit("Change the stroke", |d, _| {
                let stroke = type_path_paint(d, id).stroke_mut().unwrap();
                (stroke.visible, stroke.width) = (visible, width);
                Ok(())
            })
            .unwrap();
            assert_eq!(preview_fallback(&mut s, json!({})).len(), warnings, "on a path: {on_path}, visible: {visible}, width: {width}");
        }
        s.edit("Put the type in perspective", |d, _| {
            d.node_mut(id).unwrap().extras_mut().perspective = Some(Box::new(vectorcraft_doc::PerspectiveAttachment::new("left", 0.0)));
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "on a path: {on_path}, in perspective");
    }
}

/// The type of a brush is named only on a page that shows one of its copies, not on one inside the
/// outline they follow, unless an effect moves the outline.
#[test]
fn scatter_brush_type_warns_on_the_page_that_shows_it() {
    for area_type in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
        let label = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
        s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [label]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
        let id = if area_type {
            type_on_brushed_path(&mut s, false, "Words")
        } else {
            let shape = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 200, "height": 100})).unwrap();
            let id = NodeId(shape["id"].as_u64().unwrap());
            s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ffffff"})).unwrap();
            s.execute("brush.apply", &json!({"name": "Words", "ids": [id.0]})).unwrap();
            id
        };
        let d = &s.doc().unwrap().doc;
        let n = d.node(id).unwrap();
        let frame = n.type_path_shape();
        let path = frame.as_ref().unwrap_or(n);
        let inside = path.geometric_bounds().unwrap().center();
        let pieces = vectorcraft_brush::node_pieces(d, path).unwrap();
        let piece = vectorcraft_render::painted_bounds(d, &pieces[0]).unwrap();
        let on_border = piece.center();
        let (width, height) = (piece.width(), piece.height());

        // One sheet is inside the outline, and the other is centered on a scatter copy.
        for (index, center) in [inside, on_border].into_iter().enumerate() {
            let board = json!({"index": index, "x": center.x - width / 2.0, "y": center.y - height / 2.0, "width": width, "height": height});
            s.execute("artboard.setProps", &board).unwrap();
        }
        let preview = |s: &mut Session, range| preview_fallback(s, json!({"artboards": "range", "range": range}));
        assert_eq!(preview(&mut s, "1").len(), 0, "area type: {area_type}, inside the outline");
        assert_eq!(preview(&mut s, "2").len(), 1, "area type: {area_type}, on a scatter copy");

        // Transform moves a scatter copy onto the interior sheet, with or without the original.
        let shift = inside - on_border;
        for copies in [0, 1] {
            let params = json!({"moveH": shift.x, "moveV": shift.y, "copies": copies});
            s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id.0], "item": null, "params": params})).unwrap();
            assert_eq!(preview(&mut s, "1").len(), 1, "area type: {area_type}, Transform copies: {copies}");
            s.execute("edit.undo", &json!({})).unwrap();
        }

        if area_type {
            // The shadow of the characters does not move the brush of the frame.
            s.edit("Add a fill with a shadow", |d, _| {
                let effects = vec![vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true }];
                let mut fill = vectorcraft_doc::Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0).items;
                fill.iter_mut().filter(|i| i.is_fill()).for_each(|i| *i.effects_mut() = effects.clone());
                d.node_mut(id).unwrap().appearance.items.extend(fill);
                Ok(())
            })
            .unwrap();
            assert_eq!(preview(&mut s, "1").len(), 0, "inside the frame with a shadow of the characters");
            assert_eq!(preview(&mut s, "2").len(), 1, "on a scatter copy with a shadow of the characters");
        }

        if !area_type {
            let n = s.doc().unwrap().doc.node(id).unwrap();
            let fill = n.appearance.items.iter().position(|i| i.is_fill()).unwrap();
            let params = json!({"moveH": 5});
            s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id.0], "item": fill, "params": params})).unwrap();
            assert_eq!(preview(&mut s, "1").len(), 0, "inside the outline with a fill effect");
        }
    }
}

/// A brush draws along the path as effects leave it, so the type of a brush whose first copy has room
/// only after an effect on the object, the type path or the stroke is named, and that of one whose
/// copies an effect leaves no room for is not.
#[test]
fn the_type_of_a_brush_is_named_where_effects_make_room_for_it() {
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let larger = [effect("path.offsetPath", json!({"offset": 500})), effect("distort.transform", json!({"scaleH": 1000, "scaleV": 1000}))];
    let smaller = effect("distort.transform", json!({"scaleH": 0.1, "scaleV": 0.1}));
    for area_type in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = if area_type { type_on_brushed_path(&mut s, false, "Words") } else { brushed_rectangle(&mut s, "Words") };
        let paint = |d: &mut Document, change: &dyn Fn(&mut vectorcraft_doc::Appearance)| {
            if area_type { change(type_path_paint(d, id)) } else { change(&mut d.node_mut(id).unwrap().appearance) }
        };
        let places = if area_type { &["object", "type path", "stroke"][..] } else { &["object", "stroke"] };
        // The copies of a brush grow with the weight of the stroke.
        for (weight, effects, named) in [(1.0, std::slice::from_ref(&smaller), [1, 0]), (200.0, &larger[..], [0, 1])] {
            s.edit("Change the weight", |d, _| {
                paint(d, &|a| a.stroke_mut().unwrap().width = weight);
                Ok(())
            })
            .unwrap();
            assert_eq!(preview_fallback(&mut s, json!({})).len(), named[0], "area type: {area_type}, weight: {weight}");
            for effect in effects {
                for &place in places {
                    s.edit("Add an effect", |d, _| {
                        match place {
                            "object" => d.node_mut(id).unwrap().appearance.effects.push(effect.clone()),
                            "type path" => paint(d, &|a| a.effects.push(effect.clone())),
                            _ => paint(d, &|a| a.stroke_mut().unwrap().effects.push(effect.clone())),
                        }
                        Ok(())
                    })
                    .unwrap();
                    let warnings = preview_fallback(&mut s, json!({}));
                    assert_eq!(warnings.len(), named[1], "area type: {area_type}, {} on the {place}: {warnings:?}", effect.id);
                    s.execute("edit.undo", &json!({})).unwrap();
                }
            }
        }
    }
}

/// Transform after Rasterize scales the image of a stroke, so a brush whose first copy has no room on
/// the path before it draws no type to name.
#[test]
fn a_transform_of_a_strokes_image_makes_no_room_for_its_brush() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = brushed_rectangle(&mut s, "Words");
    let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
    let rasterize = effect("rasterize", json!({}));
    let transform = effect("distort.transform", json!({"scaleH": 1000, "scaleV": 1000}));
    for (effects, named) in [(vec![transform.clone()], 1), (vec![rasterize, transform], 0)] {
        s.edit("Set the effects of the stroke", |d, _| {
            let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
            stroke.width = 200.0;
            stroke.effects = effects.clone();
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_fallback(&mut s, json!({})).len(), named, "{} effects", effects.len());
    }
}

/// The shadow of one brushed stroke can draw anywhere, so its type is named on a page without a copy,
/// but the copies of another stroke, and those of a stroke that a Transform effect moves, are still
/// named only on a page that shows one.
#[test]
fn an_effect_on_one_brushed_stroke_keeps_the_page_check_of_another() {
    for (effect, params, named) in [("stylize.dropShadow", json!({}), true), ("distort.transform", json!({"moveH": 5}), false)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "First", "Nonexistent Sans Probe");
        scatter_of_type(&mut s, "Second", "Nonexistent Serif Probe");
        let id = brushed_rectangle(&mut s, "First");
        s.edit("Add a stroke with an effect", |d, _| {
            let paint = &mut d.node_mut(id).unwrap().appearance;
            let mut second = paint.stroke().unwrap().clone();
            second.brush = Some("Second".into());
            second.effects.push(vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true });
            paint.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));
            Ok(())
        })
        .unwrap();
        // The page is inside the rectangle, away from the copies along its edges.
        s.execute("artboard.setProps", &json!({"index": 0, "x": 135, "y": 85, "width": 10, "height": 10})).unwrap();
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), usize::from(named), "{effect}: {warnings:?}");
        if let Some(warning) = warnings.first() {
            assert!(warning.contains("Nonexistent Serif Probe") && !warning.contains("Nonexistent Sans Probe"), "{effect}: {warning}");
        }
    }
}

/// The type of a brush on a member of a group or layer is named on the page that shows a copy where the
/// effect of the group or layer leaves the member, and not on the page where the member has it.
#[test]
fn an_effect_on_a_group_or_layer_names_the_type_of_a_members_brush_where_it_draws() {
    // Both effects take the top edge of the rectangle, at 40, to the middle of the second page.
    let effects = [("path.offsetPath", json!({"offset": 100}), -60), ("distort.transform", json!({"scaleH": 200, "scaleV": 200}), -10)];
    for (effect, params, top) in effects {
        for owner in ["group", "layer"] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
            scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
            let member = brushed_rectangle(&mut s, "Words");
            let id = match owner {
                "group" => NodeId(s.execute("object.group", &json!({"ids": [member.0]})).unwrap()["id"].as_u64().unwrap()),
                _ => s.doc().unwrap().doc.layers[0].id,
            };
            for (index, y) in [40, top].into_iter().enumerate() {
                let board = json!({"index": index, "x": 100, "y": y - 20, "width": 80, "height": 40});
                s.execute("artboard.setProps", &board).unwrap();
            }
            let mut named = || ["1", "2"].map(|range| preview_fallback(&mut s, json!({"artboards": "range", "range": range})).len());
            assert_eq!(named(), [1, 0], "{owner} without an effect");
            s.edit("Add an effect", |d, _| {
                let effect = vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true };
                d.node_mut(id).unwrap().appearance.effects.push(effect);
                Ok(())
            })
            .unwrap();
            let named = ["1", "2"].map(|range| preview_fallback(&mut s, json!({"artboards": "range", "range": range})).len());
            assert_eq!(named, [0, 1], "{owner} with {effect}");
        }
    }
}

/// The shadow of a group that also has a geometry effect draws the brushes of the members again, so their
/// type is named on a page that shows only the shadow.
#[test]
fn the_type_of_a_members_brush_is_named_on_a_page_with_only_the_shadow_of_its_group() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let member = brushed_rectangle(&mut s, "Words");
    let group = NodeId(s.execute("object.group", &json!({"ids": [member.0]})).unwrap()["id"].as_u64().unwrap());
    s.edit("Add effects", |d, _| {
        for (id, params) in [("path.offsetPath", json!({"offset": 10})), ("stylize.dropShadow", json!({"x": 400, "y": 0, "blur": 0}))] {
            d.node_mut(group).unwrap().appearance.effects.push(vectorcraft_doc::Effect { id: id.into(), params, visible: true });
        }
        Ok(())
    })
    .unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "x": 500, "y": 10, "width": 80, "height": 40})).unwrap();
    let warnings = preview_fallback(&mut s, json!({}));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
}

/// The type of a brush whose first copy has room on a member of a group only after the effect of the
/// group is named.
#[test]
fn the_type_of_a_members_brush_is_named_where_the_effect_of_its_group_makes_room_for_it() {
    for (effect, params) in [("path.offsetPath", json!({"offset": 500})), ("distort.transform", json!({"scaleH": 1000, "scaleV": 1000}))] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let member = brushed_rectangle(&mut s, "Words");
        let group = NodeId(s.execute("object.group", &json!({"ids": [member.0]})).unwrap()["id"].as_u64().unwrap());
        s.edit("Change the weight", |d, _| {
            d.node_mut(member).unwrap().appearance.stroke_mut().unwrap().width = 200.0;
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "no room without {effect}");
        s.edit("Add an effect", |d, _| {
            let effect = vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true };
            d.node_mut(group).unwrap().appearance.effects.push(effect);
            Ok(())
        })
        .unwrap();
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), 1, "{effect}: {warnings:?}");
        assert!(warnings[0].contains("Nonexistent Sans Probe"), "{effect}: {}", warnings[0]);
    }
}

/// Crop Marks draw the group beside its marks, and a 3D effect on a fill of a group draws nothing of its
/// own, so the type of a member's brush is still named where the effect of the group makes room for it.
#[test]
fn the_type_of_a_members_brush_is_named_in_a_group_with_crop_marks_or_a_solid_on_its_fill() {
    for other in ["crop marks", "solid on the fill"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let member = brushed_rectangle(&mut s, "Words");
        let group = NodeId(s.execute("object.group", &json!({"ids": [member.0]})).unwrap()["id"].as_u64().unwrap());
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        s.edit("Change the weight", |d, _| {
            d.node_mut(member).unwrap().appearance.stroke_mut().unwrap().width = 200.0;
            let paint = &mut d.node_mut(group).unwrap().appearance;
            if other == "crop marks" {
                paint.effects.push(effect("cropMarks", json!({})));
            } else {
                let mut fill = vectorcraft_doc::FillLayer::new(Paint::solid(Color::BLACK));
                fill.effects.push(effect("threeD.extrude", json!({"depth": 20})));
                paint.items.push(vectorcraft_doc::AppearanceItem::Fill(fill));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "{other}: no room without the effect");
        s.edit("Add an effect", |d, _| {
            d.node_mut(group).unwrap().appearance.effects.push(effect("path.offsetPath", json!({"offset": 500})));
            Ok(())
        })
        .unwrap();
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), 1, "{other}: {warnings:?}");
    }
}

/// An export that writes hidden art names the type of a brush when an enclosing layer's effect makes
/// room for it, including when the effect is on the hidden sublayer that holds the brush.
#[test]
fn an_export_with_hidden_art_names_the_type_of_a_brush_that_an_effect_makes_room_for() {
    let pdf = json!({"format": "pdf", "createLayers": true});
    let svg = json!({"format": "svg", "outlineText": true, "hiddenLayers": true});
    for hidden in ["object", "sublayer", "brushed sublayer", "effect on brushed sublayer"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let plain = NodeId(s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let member = brushed_rectangle(&mut s, "Words");
        let layer = s.doc().unwrap().doc.layers[0].id;
        let effect_owner = s
            .edit("Hide", |d, _| {
                d.node_mut(member).unwrap().appearance.stroke_mut().unwrap().width = 200.0;
                if hidden == "object" {
                    d.node_mut(plain).unwrap().visible = false;
                    return Ok(layer);
                }
                let moved = if hidden == "sublayer" { plain } else { member };
                let mut sublayer = vectorcraft_doc::Node::layer(d.alloc_id(), "Hidden", vectorcraft_doc::LayerColor::Preset(1));
                let effect_owner = if hidden == "effect on brushed sublayer" { sublayer.id } else { layer };
                sublayer.visible = false;
                let members = d.node_mut(layer).unwrap().children_mut().unwrap();
                let at = members.iter().position(|c| c.id == moved).unwrap();
                sublayer.children_mut().unwrap().push(members.remove(at));
                members.push(std::sync::Arc::new(sublayer));
                Ok(effect_owner)
            })
            .unwrap();
        let named = |s: &mut Session, settings: &Value| fallback_warnings(&s.execute("document.serialize", settings).unwrap()).len();
        assert_eq!([&pdf, &svg].map(|settings| named(&mut s, settings)), [0, 0], "{hidden}: no room without the effect");
        s.edit("Add an effect", |d, _| {
            let effect = vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 500}), visible: true };
            d.node_mut(effect_owner).unwrap().appearance.effects.push(effect);
            Ok(())
        })
        .unwrap();
        assert_eq!([&pdf, &svg].map(|settings| named(&mut s, settings)), [1, 1], "{hidden}");
    }
}

/// In a PDF that writes hidden layers, the brush of a visible member beside a hidden sublayer is named only
/// when the page shows it.
#[test]
fn a_layered_pdf_names_a_reshaped_brush_only_on_the_page_that_shows_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let shape = s.execute("shape.rectangle", &json!({"x": 1000, "y": 40, "width": 200, "height": 100})).unwrap();
    s.execute("brush.apply", &json!({"name": "Words", "ids": [shape["id"]]})).unwrap();
    let member = NodeId(shape["id"].as_u64().unwrap());
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.edit("Add a hidden sublayer and offset the layer", |d, _| {
        d.node_mut(member).unwrap().appearance.stroke_mut().unwrap().width = 1.0;
        let mut sublayer = vectorcraft_doc::Node::layer(d.alloc_id(), "Hidden", vectorcraft_doc::LayerColor::Preset(1));
        sublayer.visible = false;
        let layer = d.node_mut(layer).unwrap();
        layer.children_mut().unwrap().push(std::sync::Arc::new(sublayer));
        layer.appearance.effects.push(vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true });
        Ok(())
    })
    .unwrap();

    let pdf = json!({"format": "pdf", "createLayers": true});
    assert!(fallback_warnings(&s.execute("document.serialize", &pdf).unwrap()).is_empty());
    s.execute("artboard.setProps", &json!({"index": 0, "x": 950, "y": 0, "width": 300, "height": 200})).unwrap();
    assert_eq!(fallback_warnings(&s.execute("document.serialize", &pdf).unwrap()).len(), 1);
}

/// In a PDF that writes hidden layers, type in a layer whose Pathfinder effect leaves out a hidden sublayer is
/// named only when the page shows the type, also when the hidden sublayer is on the page.
#[test]
fn a_layered_pdf_names_pathfinder_type_only_on_the_page_that_shows_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    type_in(&mut s, 1000.0, 60.0, "Nonexistent Sans Probe");
    s.execute("shape.rectangle", &json!({"x": 1100, "y": 40, "width": 60, "height": 40})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 20, "y": 20, "width": 60, "height": 40})).unwrap();
    let id = NodeId(shape["id"].as_u64().unwrap());
    let layer = s.doc().unwrap().doc.layers[0].id;
    s.edit("Add a hidden sublayer and reshape the layer", |d, _| {
        let mut sublayer = vectorcraft_doc::Node::layer(d.alloc_id(), "Hidden", vectorcraft_doc::LayerColor::Preset(1));
        sublayer.visible = false;
        let layer = d.node_mut(layer).unwrap();
        let members = layer.children_mut().unwrap();
        let at = members.iter().position(|c| c.id == id).unwrap();
        sublayer.children_mut().unwrap().push(members.remove(at));
        members.push(std::sync::Arc::new(sublayer));
        layer.appearance.effects = vec![
            vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: json!({}), visible: true },
            vectorcraft_doc::Effect { id: "path.offsetPath".into(), params: json!({"offset": 10}), visible: true },
        ];
        Ok(())
    })
    .unwrap();

    let pdf = json!({"format": "pdf", "createLayers": true});
    assert!(fallback_warnings(&s.execute("document.serialize", &pdf).unwrap()).is_empty());
    s.execute("artboard.setProps", &json!({"index": 0, "x": 950, "y": 0, "width": 300, "height": 200})).unwrap();
    assert_eq!(fallback_warnings(&s.execute("document.serialize", &pdf).unwrap()).len(), 1);
}

#[test]
fn moving_one_strokes_rasterized_image_keeps_the_page_check_of_its_brushed_sibling() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = brushed_rectangle(&mut s, "Words");
    s.edit("Add a stroke with a moved rasterized image", |d, _| {
        let paint = &mut d.node_mut(id).unwrap().appearance;
        let mut second = paint.stroke().unwrap().clone();
        second.brush = None;
        second.effects = vec![
            vectorcraft_doc::Effect { id: "rasterize".into(), params: json!({}), visible: true },
            vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 300}), visible: true },
        ];
        paint.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(vectorcraft_render::effects::placed_image_group(d.node(id).unwrap()).is_some());
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
    // The page crosses the moved stroke's left edge, away from the brush copies.
    s.execute("artboard.setProps", &json!({"index": 0, "x": 335, "y": 70, "width": 10, "height": 30})).unwrap();
    assert!(preview_fallback(&mut s, json!({})).is_empty());
}

#[test]
fn a_dense_transparent_brush_row_leaves_the_visible_row_a_copy_budget() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let text = json!({"x": 0, "y": 15, "text": "Ab".repeat(100), "font": "Nonexistent Sans Probe"});
    let label = s.execute("text.create", &text).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [label]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
    let id = brushed_rectangle(&mut s, "Words");
    s.edit("Give the first brush row dense transparent copies", |d, _| {
        let brushes = vectorcraft_brush::BrushLookup::default();
        let brush = brushes.get(d, "Words").unwrap();
        let vectorcraft_brush::BrushKind::Scatter(scatter) = &brush.kind else { panic!("expected a scatter brush") };
        let width = vectorcraft_brush::scatter_art_width(scatter).unwrap();
        let paint = &mut d.node_mut(id).unwrap().appearance;
        let first = paint.stroke_mut().unwrap();
        let mut second = first.clone();
        // At 0.4 pt between copies, the rectangle carries over 200,000 bytes of transparent type.
        first.opacity = 0.0;
        first.width = 0.4 / width;
        second.width = 100.0 / width;
        paint.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));
        let params = json!({"moveH": 10, "copies": 1});
        paint.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    assert!(vectorcraft_render::effects::has_transform_art(d.node(id).unwrap()));
    let warnings = preview_fallback(&mut s, json!({}));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Nonexistent Sans Probe"), "{}", warnings[0]);
}

/// The copies that a Transform effect makes of a type frame with a dense scatter brush are not all
/// gone through: each shows the same art.
#[test]
fn copies_of_a_dense_brushed_type_frame_share_one_budget() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let text = json!({"x": 0, "y": 15, "text": "Ab".repeat(100), "font": "Nonexistent Sans Probe"});
    let label = s.execute("text.create", &text).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [label]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
    let id = type_on_brushed_path(&mut s, false, "Words");
    let brushes = vectorcraft_brush::BrushLookup::default();
    s.edit("Make separate copies of a densely brushed frame", |d, _| {
        let brush = brushes.get(d, "Words").unwrap();
        let vectorcraft_brush::BrushKind::Scatter(scatter) = &brush.kind else { panic!("expected a scatter brush") };
        let stroke = type_path_paint(d, id).stroke_mut().unwrap();
        stroke.width = 0.4 / vectorcraft_brush::scatter_art_width(scatter).unwrap();
        stroke.opacity = 0.5;
        d.node_mut(id).unwrap().appearance.effects.push(vectorcraft_doc::Effect {
            id: "distort.transform".into(),
            params: json!({"moveH": 10, "copies": 1}),
            visible: true,
        });
        Ok(())
    })
    .unwrap();
    let d = &s.doc().unwrap().doc;
    let n = d.node(id).unwrap();
    let art = vectorcraft_render::effects::reshape(Some(d), n, None).unwrap();
    let mut frames = 0;
    art.walk(&mut |piece| {
        if vectorcraft_brush::has_brush(piece) {
            frames += 1;
        }
    });
    assert_eq!(frames, 2);
    let mut sets = 0;
    vectorcraft_render::each_brushed_stroke(&brushes, d, n, None, &mut |_, _, _| sets += 1);
    assert_eq!(sets, 1);
}

/// Adds a black stroke with `brush` over the own fills and strokes of `id`.
fn add_brushed_stroke(s: &mut Session, id: NodeId, brush: &str, width: f64) {
    s.edit("Add a brushed stroke", |d, _| {
        let mut stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), width);
        stroke.brush = Some(brush.into());
        d.node_mut(id).unwrap().appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        Ok(())
    })
    .unwrap();
}

/// Type `text` of `size` in a font that is available, with its baseline at (20, 150).
fn plain_type(s: &mut Session, text: &str, size: f64) -> NodeId {
    let made = json!({"x": 20, "y": 150, "text": text, "size": size, "font": vectorcraft_text::FALLBACK_FAMILY, "style": "Regular"});
    NodeId(s.execute("text.create", &made).unwrap()["id"].as_u64().unwrap())
}

/// `owner` of a stroke that draws along other shapes than a path of its own: large type, or the group,
/// clip group or layer that holds a rectangle.
fn stroke_owner(s: &mut Session, owner: &str) -> NodeId {
    if owner == "type" {
        return plain_type(s, "H", 150.0);
    }
    let shape = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 200, "height": 100})).unwrap()["id"].clone();
    let made = match owner {
        "group" => s.execute("object.group", &json!({"ids": [shape]})),
        "clip group" => {
            let clip = s.execute("shape.rectangle", &json!({"x": 60, "y": 50, "width": 160, "height": 80})).unwrap()["id"].clone();
            s.execute("object.clippingMask.make", &json!({"ids": [shape, clip]}))
        }
        _ => return s.doc().unwrap().doc.layers[0].id,
    };
    NodeId(made.unwrap()["id"].as_u64().unwrap())
}

/// The strokes of the members of a group are not among its own, also when all of them have the id 0, as the
/// steps of a blend do.
#[test]
fn the_brushed_strokes_of_a_group_leave_out_those_of_members_with_its_id() {
    use vectorcraft_doc::{Appearance, AppearanceItem, Node, StrokeLayer};

    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let d = &s.doc().unwrap().doc;
    // The strokes of the group are 2 pt wide, and those of its members 1 pt.
    let brushed = |mut n: Node| {
        let width = if n.children().is_some() { 2.0 } else { 1.0 };
        let mut stroke = StrokeLayer::new(Paint::solid(Color::BLACK), width);
        stroke.brush = Some("Words".into());
        n.appearance = Appearance { items: vec![AppearanceItem::Stroke(stroke)], ..Default::default() }.into();
        n
    };
    let square = |id: u64, x: f64| {
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(x, 40.0, x + 50.0, 90.0));
        std::sync::Arc::new(brushed(Node::path(NodeId(id), shape, Appearance::default())))
    };
    let [apart, shared] = [[1, 2, 3], [0, 0, 0]].map(|ids| {
        let group = brushed(Node::group(NodeId(ids[0]), vec![square(ids[1], 40.0), square(ids[2], 140.0)]));
        let mut copies = vec![];
        vectorcraft_render::each_brushed_stroke(&Default::default(), d, &group, None, &mut |_, _, pieces| copies.push(pieces.len()));
        copies
    });
    assert!(apart.iter().sum::<usize>() > 0, "the own stroke of the group draws the brush");
    assert_eq!(shared, apart, "the copies along its own stroke alone");

    // A clip group among the members, with brushed art in it.
    for ids in [[1, 2, 3, 4, 5], [0; 5]] {
        let shape = craft_geom::shapes::rectangle(craft_geom::Rect::new(30.0, 30.0, 100.0, 100.0));
        let mut clip = Node::path(NodeId(ids[2]), shape, Appearance::default());
        clip.set_clipping_path(true);
        let mut clipped = Node::group(NodeId(ids[1]), vec![std::sync::Arc::new(clip), square(ids[3], 40.0)]);
        clipped.set_clips(true);
        let group = brushed(Node::group(NodeId(ids[0]), vec![std::sync::Arc::new(clipped), square(ids[4], 140.0)]));
        let mut widths = vec![];
        vectorcraft_render::each_brushed_stroke(&Default::default(), d, &group, None, &mut |stroke, _, _| widths.push(stroke.width));
        widths.dedup();
        assert_eq!(widths, [2.0], "ids {ids:?}: only the own stroke of the group");
    }
}

/// The type of a brush on the own stroke of type, a group or a layer is named on a page that shows one
/// of its copies, and not on one between them.
#[test]
fn the_type_of_a_brush_on_characters_groups_and_layers_is_named_where_it_shows() {
    for owner in ["type", "group", "clip group", "layer"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = stroke_owner(&mut s, owner);
        add_brushed_stroke(&mut s, id, "Words", 1.0);

        let d = &s.doc().unwrap().doc;
        let mut copies: Vec<craft_geom::Rect> = vec![];
        vectorcraft_render::each_brushed_stroke(&Default::default(), d, d.node(id).unwrap(), None, &mut |_, place, pieces| {
            assert_eq!(place, vectorcraft_render::BrushPlace::OnPieces, "{owner}: no effect moves the stroke");
            copies.extend(pieces.iter().filter_map(|piece| vectorcraft_render::painted_bounds(d, piece)));
        });
        let on = copies.first().unwrap_or_else(|| panic!("{owner}: the brush draws no copies")).center();
        let all = copies.iter().copied().reduce(|a, b| a.union(b)).unwrap();
        // A 6 pt sheet around `off` and 1 pt more on each side show none of the copies.
        let clear = |p: &craft_geom::Point| {
            let sheet = craft_geom::Rect::from_center_size(*p, (8.0, 8.0));
            !copies.iter().any(|copy| copy.overlaps(sheet))
        };
        let across = |step: i32| all.x0 + f64::from(step) * all.width() / 40.0;
        let down = |step: i32| all.y0 + f64::from(step) * all.height() / 40.0;
        let off = (1..40).flat_map(|x| (1..40).map(move |y| (x, y))).map(|(x, y)| craft_geom::Point::new(across(x), down(y))).find(clear);
        let off = off.unwrap_or_else(|| panic!("{owner}: the copies leave no room between them"));

        for (index, center) in [off, on].into_iter().enumerate() {
            let board = json!({"index": index, "x": center.x - 3.0, "y": center.y - 3.0, "width": 6, "height": 6});
            s.execute("artboard.setProps", &board).unwrap();
        }
        let named = ["1", "2"].map(|range| preview_fallback(&mut s, json!({"artboards": "range", "range": range})));
        assert_eq!(named[0], Vec::<String>::new(), "{owner}: between the copies");
        assert_eq!(named[1].len(), 1, "{owner}: on a copy: {named:?}");
        assert!(named[1][0].contains("Nonexistent Sans Probe"), "{owner}: {}", named[1][0]);
    }
}

/// An effect that moves the clipping path of a clip group moves the group's own brushed stroke, and its
/// type is named on the page at the new place only.
#[test]
fn a_clip_groups_own_brush_names_type_at_the_moved_clip() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = stroke_owner(&mut s, "clip group");
    add_brushed_stroke(&mut s, id, "Words", 1.0);
    s.edit("Move the clipping path", |d, _| {
        let clip = d.node(id).unwrap().clipping_path().unwrap().id;
        let effect = vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 300}), visible: true };
        d.node_mut(clip).unwrap().appearance.effects.push(effect);
        Ok(())
    })
    .unwrap();

    for (index, x) in [50, 350].into_iter().enumerate() {
        s.execute("artboard.setProps", &json!({"index": index, "x": x, "y": 40, "width": 180, "height": 100})).unwrap();
    }
    let original = preview_fallback(&mut s, json!({"artboards": "range", "range": "1"}));
    let moved = preview_fallback(&mut s, json!({"artboards": "range", "range": "2"}));
    assert!(original.is_empty(), "at the original clip: {original:?}");
    assert_eq!(moved.len(), 1, "at the moved clip: {moved:?}");
    assert!(moved[0].contains("Nonexistent Sans Probe"), "{}", moved[0]);
}

/// The bounds of the brush copies along the own strokes of `id`.
fn brush_copies(s: &Session, id: NodeId) -> Vec<craft_geom::Rect> {
    let d = &s.doc().unwrap().doc;
    let mut copies = vec![];
    vectorcraft_render::each_brushed_stroke(&Default::default(), d, d.node(id).unwrap(), None, &mut |_, _, pieces| {
        copies.extend(pieces.iter().filter_map(|piece| vectorcraft_render::painted_bounds(d, piece)));
    });
    copies
}

/// The own stroke of a clip group draws inside the clipping path, so the type of a brush whose scatter
/// puts every copy outside it is not named on a page that shows the whole group and all those places.
#[test]
fn a_clip_groups_own_brush_names_no_type_outside_the_clip() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s.execute("artboard.setProps", &json!({"index": 0, "x": -150, "y": -110, "width": 600, "height": 400})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = stroke_owner(&mut s, "clip group");
    add_brushed_stroke(&mut s, id, "Words", 1.0);
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1, "on the clipping path");

    let (clip, page) = (craft_geom::Rect::new(60.0, 50.0, 220.0, 130.0), craft_geom::Rect::new(-150.0, -110.0, 450.0, 290.0));
    // The direction of the outline gives the sign that scatters away from the clip.
    let outside = [600, -600].into_iter().any(|scatter| {
        s.execute("brush.options", &json!({"name": "Words", "params": {"scatter": [scatter, scatter]}})).unwrap();
        let copies = brush_copies(&s, id);
        !copies.is_empty() && !copies.iter().any(|copy| copy.overlaps(clip) || !page.contains_rect(*copy))
    });
    assert!(outside, "every copy is on the page and outside the clip");
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "outside the clipping path");
}

/// An effect on the own stroke of a clip group moves the stroke and not the clipping path, so the type
/// of its brush is named only while some of the copies stay inside that path. The page shows them all.
/// A shadow of the stroke reaches a few points around the copies, so it does not change this.
#[test]
fn a_clip_groups_own_brush_that_an_effect_moves_out_of_the_clip_names_no_type() {
    for (distance, shadow, named) in [(20, false, 1), (400, false, 0), (20, true, 1), (400, true, 0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        s.execute("artboard.setProps", &json!({"index": 0, "x": 0, "y": 0, "width": 800, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = stroke_owner(&mut s, "clip group");
        add_brushed_stroke(&mut s, id, "Words", 1.0);
        s.edit("Move the stroke", |d, _| {
            let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
            let params = json!({"moveH": distance});
            stroke.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
            if shadow {
                stroke.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params: json!({}), visible: true });
            }
            Ok(())
        })
        .unwrap();
        let clip = craft_geom::Rect::new(60.0, 50.0, 220.0, 130.0);
        let copies = brush_copies(&s, id);
        let what = format!("moved by {distance}, shadow: {shadow}");
        assert!(!copies.is_empty(), "{what}: the brush draws copies");
        assert_eq!(copies.iter().any(|copy| copy.overlaps(clip)), named == 1, "{what}: {copies:?}");
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), named, "{what}: {warnings:?}");
    }
}

/// The own stroke of a clip group whose clipping path is type with a stroke of its own names the type of
/// its brush.
#[test]
fn a_brush_inside_clipping_type_with_a_stroke_names_its_type() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let shape = s.execute("shape.rectangle", &json!({"x": 40, "y": 40, "width": 200, "height": 100})).unwrap()["id"].clone();
    let clip = plain_type(&mut s, "H", 150.0);
    let group = s.execute("object.clippingMask.make", &json!({"ids": [shape, clip.0]})).unwrap();
    let id = NodeId(group["id"].as_u64().unwrap());
    s.edit("Stroke the clipping type", |d, _| {
        let stroke = vectorcraft_doc::StrokeLayer::new(Paint::solid(Color::BLACK), 2.0);
        d.node_mut(clip).unwrap().appearance.items.push(vectorcraft_doc::AppearanceItem::Stroke(stroke));
        Ok(())
    })
    .unwrap();
    assert!(s.doc().unwrap().doc.node(clip).unwrap().clip_paint().stroke.is_some(), "the clipping type paints its stroke");
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "without the brush");
    add_brushed_stroke(&mut s, id, "Words", 1.0);
    assert!(!brush_copies(&s, id).is_empty(), "the brush draws copies");
    let warnings = preview_fallback(&mut s, json!({}));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Nonexistent Sans Probe"), "{}", warnings[0]);
}

/// Type with one brush on its characters and another on its frame names the type of both.
#[test]
fn type_with_brushes_on_its_characters_and_its_frame_names_the_type_of_both() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    scatter_of_type(&mut s, "Frame", "Nonexistent Serif Probe");
    let id = type_on_brushed_path(&mut s, false, "Frame");
    let named = |s: &mut Session| {
        let warnings = preview_fallback(s, json!({}));
        ["Nonexistent Sans Probe", "Nonexistent Serif Probe"].map(|font| warnings.iter().filter(|w| w.contains(font)).count())
    };
    assert_eq!(named(&mut s), [0, 1], "the frame alone");
    add_brushed_stroke(&mut s, id, "Words", 1.0);
    assert_eq!(named(&mut s), [1, 1], "the characters and the frame");
}

/// A Transform effect that copies a group with its shadow copies the brush of the group's own stroke.
#[test]
fn the_copies_of_a_group_with_a_shadow_draw_the_brush_of_its_own_stroke() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = stroke_owner(&mut s, "group");
    add_brushed_stroke(&mut s, id, "Words", 1.0);
    s.edit("Copy the group with its shadow", |d, _| {
        let effect = |id: &str, params: Value| vectorcraft_doc::Effect { id: id.into(), params, visible: true };
        let effects = &mut d.node_mut(id).unwrap().appearance.effects;
        effects.push(effect("stylize.dropShadow", json!({})));
        effects.push(effect("distort.transform", json!({"moveH": 300, "copies": 1})));
        Ok(())
    })
    .unwrap();
    // The group holds a rectangle from 40 to 240 pt across.
    let copies = brush_copies(&s, id);
    let near = copies.iter().filter(|copy| copy.center().x < 290.0).count();
    assert!(near > 0 && near < copies.len(), "{near} of {} copies are at the group's own place", copies.len());
}

/// A damaged image in the brush on the own stroke of type, a group, a clip group or a layer is noted.
#[test]
fn a_damaged_image_in_the_brush_of_characters_groups_and_layers_is_named() {
    let [live, ..] = print_jobs();
    for owner in ["type", "group", "clip group", "layer"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        paper_white_brushes(&mut s);
        let id = stroke_owner(&mut s, owner);
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [0; 2], "{owner}, without the stroke");
        add_brushed_stroke(&mut s, id, "Knocks Out", 1.0);
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [1; 2], "{owner}");
    }
}

/// The faces of a 3D effect draw a stroke without its brush. A stroke beside a fill with the effect
/// keeps its brush.
#[test]
fn a_3d_effect_names_the_type_of_a_brush_only_where_it_draws_the_brush() {
    for (place, named) in [("object", 0), ("stroke", 0), ("fill", 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = brushed_rectangle(&mut s, "Words");
        s.execute("paint.setFill", &json!({"ids": [id.0], "color": "#ffffff"})).unwrap();
        s.edit("Extrude", |d, _| {
            let extrude = vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true };
            let paint = &mut d.node_mut(id).unwrap().appearance;
            match place {
                "object" => paint.effects.push(extrude),
                "stroke" => paint.stroke_mut().unwrap().effects.push(extrude),
                _ => paint.fill_mut().unwrap().effects.push(extrude),
            }
            Ok(())
        })
        .unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(vectorcraft_render::effects::solid_art_in(Some(d), d.node(id).unwrap()).is_some(), "{place}: the effect builds a solid");
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), named, "{place}: {warnings:?}");
    }
}

/// A `kind` of object with a stroke that has the brush Words, or with a member or a symbol that has one.
fn brushed_art(s: &mut Session, kind: &str) -> NodeId {
    if kind == "type" {
        let id = plain_type(s, "H", 150.0);
        add_brushed_stroke(s, id, "Words", 1.0);
        return id;
    }
    let id = brushed_rectangle(s, "Words");
    let made = match kind {
        "clip group" => {
            let clip = s.execute("shape.rectangle", &json!({"x": 30, "y": 30, "width": 200, "height": 120})).unwrap();
            s.execute("object.clippingMask.make", &json!({"ids": [id.0, clip["id"]]}))
        }
        "symbol" => s.execute("symbol.new", &json!({"name": "Brushed Rectangle", "ids": [id.0]})),
        "inline graphic" => {
            let instance = s.execute("symbol.new", &json!({"name": "Brushed Rectangle", "ids": [id.0]})).unwrap();
            s.execute("edit.clear", &json!({"ids": [instance["id"]]})).unwrap();
            let text = plain_type(s, "H", 60.0);
            s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Brushed Rectangle"})).unwrap();
            return text;
        }
        "blend" => {
            let key = s.execute("shape.rectangle", &json!({"x": 50, "y": 155, "width": 150, "height": 30})).unwrap();
            s.execute("brush.apply", &json!({"name": "Words", "ids": [key["id"]]})).unwrap();
            s.execute("object.blend.make", &json!({"ids": [id.0, key["id"]], "steps": 1}))
        }
        "envelope" => s.execute("object.envelope.makeWithWarp", &json!({"ids": [id.0], "style": "arc", "bend": 20})),
        "repeat" => s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 2})),
        _ => return id,
    };
    NodeId(made.unwrap()["id"].as_u64().unwrap())
}

/// An object that draws a solid, or that is in a group that draws one, names no type of the brushes in
/// it. With a shadow in place of the 3D effect, and in a flat symbol instance beside the solid, the
/// brushes are drawn and their type is named.
#[test]
fn a_solid_names_no_type_of_the_brushes_in_it() {
    for (effect, params, named) in [("threeD.extrude", json!({"depth": 20}), 0), ("stylize.dropShadow", json!({}), 1)] {
        for kind in ["path", "type", "clip group", "symbol", "inline graphic", "blend", "envelope", "repeat"] {
            for grouped in [true, false] {
                let what = format!("{effect}, {kind}, in a group: {grouped}");
                let mut s = Session::new();
                s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
                scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
                let mut id = brushed_art(&mut s, kind);
                if grouped {
                    id = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
                }
                s.edit("Add an effect", |d, _| {
                    let effect = vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true };
                    d.node_mut(id).unwrap().appearance.effects.push(effect);
                    Ok(())
                })
                .unwrap();
                let d = &s.doc().unwrap().doc;
                assert_eq!(vectorcraft_render::solid_hides_brushes(d, d.node(id).unwrap()), named == 0, "{what}");
                let warnings = preview_fallback(&mut s, json!({}));
                assert_eq!(warnings.len(), named, "{what}: {warnings:?}");
                if named == 0 && kind == "symbol" {
                    s.execute("symbol.place", &json!({"name": "Brushed Rectangle", "x": 160, "y": 100})).unwrap();
                    let warnings = preview_fallback(&mut s, json!({}));
                    assert_eq!(warnings.len(), 1, "flat instance beside the solid: {warnings:?}");
                    assert!(warnings[0].contains("Nonexistent Sans Probe"), "{}", warnings[0]);
                }
            }
        }
    }
}

/// A 3D effect leaves an inline graphic that holds an image out of the solid, also when the effect is on an
/// object that shows the type. The type and the damaged image of the graphic are named only without it.
#[test]
fn a_solid_names_no_type_or_image_of_the_inline_graphics_in_it() {
    let [live, ..] = print_jobs();
    for kind in ["type", "group", "symbol", "blend", "repeat"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let label = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
        let image = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
        let instance = s.execute("symbol.new", &json!({"name": "Graphic", "ids": [label, image.0]})).unwrap()["id"].clone();
        s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
        let text = plain_type(&mut s, "H", 60.0);
        s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Graphic"})).unwrap();
        let made = match kind {
            "group" => s.execute("object.group", &json!({"ids": [text.0]})),
            "symbol" => s.execute("symbol.new", &json!({"name": "Type", "ids": [text.0]})),
            "blend" => {
                let key = s.execute("shape.rectangle", &json!({"x": 180, "y": 100, "width": 60, "height": 40})).unwrap()["id"].clone();
                s.execute("object.blend.make", &json!({"ids": [text.0, key], "steps": 1}))
            }
            "repeat" => s.execute("object.repeat.grid", &json!({"ids": [text.0], "rows": 1, "cols": 2})),
            _ => Ok(json!({"id": text.0})),
        };
        let id = NodeId(made.unwrap()["id"].as_u64().unwrap());
        for (solid, named) in [(false, 1), (true, 0)] {
            if solid {
                s.edit("Add an effect", |d, _| {
                    let effect = vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true };
                    d.node_mut(id).unwrap().appearance.effects.push(effect);
                    Ok(())
                })
                .unwrap();
            }
            let warnings = preview_fallback(&mut s, json!({}));
            assert_eq!(warnings.len(), named, "{kind}, solid: {solid}: {warnings:?}");
            assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [named; 2], "{kind}, solid: {solid}");
        }
    }
}

/// A clipping path that hides the image of an inline graphic lets a solid show the type in the graphic, which is
/// named. One that shows the image leaves the graphic and its type out of the solid. The effect is on the clipping
/// group or on a group around it.
#[test]
fn a_solid_names_the_type_of_a_graphic_whose_image_is_clipped_away() {
    for (around, cut) in [(false, 30.0), (true, 30.0), (false, 0.0), (true, 0.0)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let label = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
        let image = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
        s.edit("Move the image", |d, _| {
            let NodeKind::Image(image) = &mut d.node_mut(image).unwrap().kind else { panic!("an image") };
            image.xf = craft_geom::Affine::translate((120.0, 0.0));
            Ok(())
        })
        .unwrap();
        let instance = s.execute("symbol.new", &json!({"name": "Graphic", "ids": [label, image.0]})).unwrap()["id"].clone();
        s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
        let text = plain_type(&mut s, "H", 60.0);
        s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Graphic"})).unwrap();
        // The image is the last 16 points of the line.
        let shown = s.doc().unwrap().doc.node(text).unwrap().geometric_bounds().unwrap();
        let clip = json!({"x": shown.x0, "y": shown.y0, "width": shown.width() - cut, "height": shown.height()});
        let clip = NodeId(s.execute("shape.rectangle", &clip).unwrap()["id"].as_u64().unwrap());
        let mut id = clip_group(&mut s, [clip, text], true);
        if around {
            id = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
        }
        s.edit("Add an effect", |d, _| {
            let effect = vectorcraft_doc::Effect { id: "threeD.extrude".into(), params: json!({"depth": 20}), visible: true };
            d.node_mut(id).unwrap().appearance.effects.push(effect);
            Ok(())
        })
        .unwrap();
        let doc = &s.doc().unwrap().doc;
        let left_out = vectorcraft_render::effects::left_out_graphics(doc, doc.node(id).unwrap());
        let clipped = cut > 0.0;
        assert_eq!(left_out.is_none(), clipped, "in a group: {around}, cut by {cut}: {left_out:?}");
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), usize::from(clipped), "in a group: {around}, cut by {cut}: {warnings:?}");
    }
}

/// A Vector Bevel after a 3D effect draws the object with its brushes, so their type is named. The solid
/// leaves out the brushes, and shows an inline graphic of type, whose type is named with and without the bevel.
#[test]
fn a_vector_bevel_after_a_3d_effect_names_the_type_that_the_solid_leaves_out() {
    for kind in ["path", "group", "inline graphic"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let id = if kind == "inline graphic" {
            let label = type_in(&mut s, 0.0, 15.0, "Nonexistent Sans Probe");
            let instance = s.execute("symbol.new", &json!({"name": "Graphic", "ids": [label]})).unwrap()["id"].clone();
            s.execute("edit.clear", &json!({"ids": [instance]})).unwrap();
            let text = plain_type(&mut s, "H", 60.0);
            s.execute("text.insertInline", &json!({"id": text.0, "at": 1, "symbol": "Graphic"})).unwrap();
            text
        } else {
            scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
            let path = brushed_rectangle(&mut s, "Words");
            match kind {
                "group" => NodeId(s.execute("object.group", &json!({"ids": [path.0]})).unwrap()["id"].as_u64().unwrap()),
                _ => path,
            }
        };
        let in_solid = usize::from(kind == "inline graphic");
        for (effect, params, named) in [("threeD.extrude", json!({"depth": 20}), in_solid), ("stylize.vectorBevel", json!({}), 1)] {
            s.edit("Add an effect", |d, _| {
                let effect = vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true };
                d.node_mut(id).unwrap().appearance.effects.push(effect);
                Ok(())
            })
            .unwrap();
            let warnings = preview_fallback(&mut s, json!({}));
            assert_eq!(warnings.len(), named, "{kind}, {effect}: {warnings:?}");
        }
    }
}

/// A 3D effect listed after a Vector Bevel builds a solid of the bevel's art, which has no brushes, so
/// their type is named only before the 3D effect is added.
#[test]
fn a_3d_effect_after_a_vector_bevel_names_no_type_of_the_brushes() {
    for grouped in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let mut id = brushed_rectangle(&mut s, "Words");
        if grouped {
            id = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
        }
        for (effect, params, named) in [("stylize.vectorBevel", json!({}), 1), ("threeD.extrude", json!({"depth": 20}), 0)] {
            s.edit("Add an effect", |d, _| {
                let effect = vectorcraft_doc::Effect { id: effect.into(), params: params.clone(), visible: true };
                d.node_mut(id).unwrap().appearance.effects.push(effect);
                Ok(())
            })
            .unwrap();
            let warnings = preview_fallback(&mut s, json!({}));
            assert_eq!(warnings.len(), named, "in a group: {grouped}, {effect}: {warnings:?}");
        }
    }
}

/// The brushes in a blend, envelope, repeat, Intertwine or symbol instance draw where the object draws
/// its art, so their type is named on a page with drawn copies, and not on a page inside a drawn
/// rectangle. An effect that moves the art moves them, and a repeat of an instance shows its art again.
#[test]
fn the_type_of_brushes_in_live_objects_and_instances_is_named_where_it_shows() {
    // The left edge of a page that shows art the object makes: beside the rectangle, or around it.
    for (kind, left) in
        [("repeat", 300), ("moved repeat", 300), ("blend", 300), ("symbol", 300), ("repeated symbol", 300), ("envelope", -60), ("intertwine", -60)]
    {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = brushed_rectangle(&mut s, "Words");
        match kind {
            "repeat" => s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 2, "hSpacing": 100})),
            "blend" => {
                // The step between the two is at x 340 to 540.
                let key = s.execute("shape.rectangle", &json!({"x": 640, "y": 40, "width": 200, "height": 100})).unwrap()["id"].clone();
                s.execute("brush.apply", &json!({"name": "Words", "ids": [key]})).unwrap();
                s.execute("object.blend.make", &json!({"ids": [id.0, key], "steps": 1}))
            }
            "symbol" => {
                s.execute("symbol.new", &json!({"name": "Brushed Rectangle", "ids": [id.0]})).unwrap();
                s.execute("symbol.place", &json!({"name": "Brushed Rectangle", "x": 440, "y": 90}))
            }
            "repeated symbol" => {
                s.execute("symbol.new", &json!({"name": "Brushed Rectangle", "ids": [id.0]})).unwrap();
                // Over the instance that the symbol leaves in place of the rectangle.
                let placed = s.execute("symbol.place", &json!({"name": "Brushed Rectangle", "x": 140, "y": 90})).unwrap()["id"].clone();
                s.execute("object.repeat.grid", &json!({"ids": [placed], "rows": 1, "cols": 2, "hSpacing": 100}))
            }
            "moved repeat" => {
                let repeat = s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 1, "cols": 2, "hSpacing": 100})).unwrap()["id"].clone();
                s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [repeat], "item": null, "params": {"moveV": 400}}))
            }
            "intertwine" => {
                let over = s.execute("shape.rectangle", &json!({"x": 100, "y": 60, "width": 200, "height": 100})).unwrap()["id"].clone();
                s.execute("object.intertwine.make", &json!({"ids": [id.0, over]}))
            }
            _ => s.execute("object.envelope.makeWithWarp", &json!({"ids": [id.0], "style": "arc", "bend": 20})),
        }
        .unwrap();
        // Both pages are where the effect moves the art, clear of the place it leaves.
        let down = if kind == "moved repeat" { 400 } else { 0 };
        for board in [
            json!({"index": 0, "x": 137, "y": 87 + down, "width": 6, "height": 6}),
            json!({"index": 1, "x": left, "y": down - 100, "width": 300, "height": 400}),
        ] {
            s.execute("artboard.setProps", &board).unwrap();
        }
        let named = ["1", "2"].map(|range| preview_fallback(&mut s, json!({"artboards": "range", "range": range})));
        assert_eq!(named[0], Vec::<String>::new(), "{kind}: inside the rectangle");
        assert_eq!(named[1].len(), 1, "{kind}: on its art: {named:?}");
        assert!(named[1][0].contains("Nonexistent Sans Probe"), "{kind}: {}", named[1][0]);
    }
}

/// How many fallback font warnings the pages of two artboards give: `inside`, and one around `outside`.
fn named_on(s: &mut Session, inside: (f64, f64), outside: craft_geom::Rect) -> [usize; 2] {
    for board in [
        json!({"index": 0, "x": inside.0 - 3.0, "y": inside.1 - 3.0, "width": 6, "height": 6}),
        json!({"index": 1, "x": outside.x0, "y": outside.y0, "width": outside.width(), "height": outside.height()}),
    ] {
        s.execute("artboard.setProps", &board).unwrap();
    }
    ["1", "2"].map(|range| preview_fallback(s, json!({"artboards": "range", "range": range})).len())
}

/// A raster effect, color adjustment or Vector Halftone draws the brushes in an object again near where
/// they are, and a Vector Bevel draws them on the strokes it keeps. Their type is named on a page with
/// the copies and not on a page inside the brushed rectangle, away from them. A Radial Blur can move the
/// copies and Crystallize spreads their colors, so there the type is named on both pages.
#[test]
fn the_type_of_brushes_beneath_kept_effects_is_named_near_the_brushes() {
    let shadow = ("stylize.dropShadow", json!({"x": 0, "y": 10, "blur": 0}), 0);
    let bevel = ("stylize.vectorBevel", json!({}), 0);
    let cases = [
        ("path", vec![shadow.clone(), bevel.clone()]),
        ("compound path", vec![bevel.clone()]),
        ("symbol", vec![shadow.clone()]),
        ("repeat", vec![shadow.clone()]),
        (
            "group",
            vec![
                shadow,
                ("adjust.brightnessContrast", json!({"brightness": 10}), 0),
                ("addon.color.halftone", json!({"frequency": 20}), 0),
                bevel,
                ("blur.radial", json!({}), 1),
                ("pixelate.crystallize", json!({"cellSize": 10}), 1),
            ],
        ),
    ];
    for (kind, effects) in cases {
        for (effect, params, inside) in effects {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
            scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
            let mut id = brushed_art(&mut s, kind);
            if kind == "group" {
                id = NodeId(s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].as_u64().unwrap());
            } else if kind == "compound path" {
                let beside = s.execute("shape.rectangle", &json!({"x": 250, "y": 60, "width": 20, "height": 60})).unwrap()["id"].clone();
                let made = s.execute("object.compoundPath.make", &json!({"ids": [id.0, beside]})).unwrap();
                s.execute("brush.apply", &json!({"name": "Words", "ids": [made["id"]]})).unwrap();
                id = NodeId(made["id"].as_u64().unwrap());
            }
            s.edit("Add an effect", |d, _| {
                let effect = vectorcraft_doc::Effect { id: effect.into(), params, visible: true };
                d.node_mut(id).unwrap().appearance.effects.push(effect);
                Ok(())
            })
            .unwrap();
            let named = named_on(&mut s, (140.0, 90.0), craft_geom::Rect::new(20.0, 20.0, 260.0, 160.0));
            assert_eq!(named, [inside, 1], "{kind} with {effect}");
        }
    }
}

/// The brushes in a placed file draw along the paths of the file where the document places them, also
/// when the document scales the file, and with a shadow of the placed file. A clipping path inside the
/// brushed rectangle of the file leaves the type out of every page.
#[test]
fn the_type_of_brushes_in_a_placed_file_is_named_where_it_shows() {
    let mut src = Session::new();
    src.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut src, "Words", "Nonexistent Sans Probe");
    brushed_rectangle(&mut src, "Words");
    let folder = crate::tests_links::Folder::new("brushes-of-a-placed-file");
    let path = folder.file("brushed.vectorcraft");
    crate::tests_links::save(&mut src, &path);
    for (scale, shadow, clipped) in [(1.0, false, false), (2.0, false, false), (1.0, true, false), (1.0, false, true)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200, "artboards": 2})).unwrap();
        let id = NodeId(s.execute("file.place", &json!({"path": path, "at": [150, 100]})).unwrap()["ids"][0].as_u64().unwrap());
        let mut placed = craft_geom::Rect::ZERO;
        s.edit("Scale the file", |d, _| {
            let n = d.node_mut(id).unwrap();
            if shadow {
                let params = json!({"x": 0, "y": 10, "blur": 0});
                n.appearance.effects.push(vectorcraft_doc::Effect { id: "stylize.dropShadow".into(), params, visible: true });
            }
            let NodeKind::PlacedDocument(p) = &mut n.kind else { panic!("the file is placed") };
            p.xf = craft_geom::Affine::scale(scale) * p.xf;
            placed = p.bounds();
            Ok(())
        })
        .unwrap();
        // The center of the rectangle in the file, 300 by 200 pt.
        let inside = (placed.x0 + placed.width() * 140.0 / 300.0, placed.y0 + placed.height() * 90.0 / 200.0);
        if clipped {
            let clip = json!({"x": inside.0 - 20.0, "y": inside.1 - 10.0, "width": 40, "height": 20});
            let clip = s.execute("shape.rectangle", &clip).unwrap()["id"].clone();
            s.execute("object.clippingMask.make", &json!({"ids": [id.0, clip]})).unwrap();
        }
        let named = named_on(&mut s, inside, placed);
        assert_eq!(named, [0, usize::from(!clipped)], "scaled by {scale}, with a shadow: {shadow}, clipped: {clipped}");
    }
}

/// The art that a symbol instance in perspective draws has its brushed stroke on the plane.
#[test]
fn the_brush_art_of_an_instance_in_perspective_is_on_its_plane() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = brushed_art(&mut s, "symbol");
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    let d = &s.doc().unwrap().doc;
    let instance = d.node(id).unwrap();
    assert!(instance.projection().is_some(), "the instance is on a plane");
    let art = vectorcraft_render::live_brush_art(&d.symbol_boxes(), instance, &mut 1000).unwrap();
    let mut brushed = vec![];
    art.walk(&mut |n| {
        if n.appearance.items.iter().any(|i| matches!(i, vectorcraft_doc::AppearanceItem::Stroke(s) if s.brush.as_deref() == Some("Words"))) {
            brushed.extend(n.geometric_bounds());
        }
    });
    let plane = instance.geometric_bounds_with(&d.symbol_boxes()).unwrap();
    assert_eq!(brushed.len(), 1, "one brushed rectangle");
    assert!(plane.inflate(2.0, 2.0).contains_rect(brushed[0]), "{:?} on the plane in {plane:?}", brushed[0]);
    assert_ne!(brushed[0], craft_geom::Rect::new(40.0, 40.0, 240.0, 140.0), "as flat art");
}

/// The art of a live object or symbol instance is made while the objects in it fit in what is left, and
/// each object made comes off that.
#[test]
fn the_brush_art_of_live_objects_stays_within_its_limit() {
    for kind in ["repeat", "symbol"] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = brushed_rectangle(&mut s, "Words");
        let made = match kind {
            "repeat" => s.execute("object.repeat.grid", &json!({"ids": [id.0], "rows": 2, "cols": 3})),
            _ => {
                let more = s.execute("shape.rectangle", &json!({"x": 60, "y": 60, "width": 20, "height": 20})).unwrap()["id"].clone();
                s.execute("symbol.new", &json!({"name": "Two Rectangles", "ids": [id.0, more]})).unwrap();
                s.execute("symbol.place", &json!({"name": "Two Rectangles", "x": 440, "y": 90}))
            }
        };
        let id = NodeId(made.unwrap()["id"].as_u64().unwrap());
        let d = &s.doc().unwrap().doc;
        let made = [1, 1000].map(|limit| {
            let mut left = limit;
            let art = vectorcraft_render::live_brush_art(&d.symbol_boxes(), d.node(id).unwrap(), &mut left);
            let objects = art.map_or(0, |art| art.count_with_masks());
            (objects > 1, objects <= limit - left)
        });
        assert_eq!(made, [(false, true), (true, true)], "{kind}: over the limit and within it");
    }
}

/// A document with a pattern brush whose side tile has about 4,096 anchors and that has an end tile, and
/// the look of a stroke with it.
fn dense_pattern_brush() -> (Document, vectorcraft_doc::Appearance) {
    use craft_geom::{PathData, Point, Rect, SubPath, shapes};
    use vectorcraft_brush::{Brush, BrushKind, PatternBrush};
    use vectorcraft_doc::{Appearance, Node};

    let fill = Appearance::basic(Paint::solid(Color::BLACK), Paint::None, 0.0);
    let mut points: Vec<_> = (0..4094).map(|i| Point::new(f64::from(i) * 10.0 / 4093.0, f64::from(i % 2))).collect();
    points.extend([Point::new(10.0, 2.0), Point::new(0.0, 2.0)]);
    let side = Node::path(NodeId(1), PathData::new(vec![SubPath::polyline(&points, true)]), fill.clone());
    let end = Node::path(NodeId(2), shapes::rectangle(Rect::new(0.0, 0.0, 10.0, 2.0)), fill);
    let kind = BrushKind::Pattern(PatternBrush { side, end: Some(end), ..Default::default() });
    let mut doc = Document::new(600.0, 100.0);
    vectorcraft_brush::store(&mut doc, &[Brush { name: "Pattern".into(), kind }]);

    let mut stroke = Appearance::basic(Paint::None, Paint::solid(Color::BLACK), 1.0);
    stroke.stroke_mut().unwrap().brush = Some("Pattern".into());
    (doc, stroke)
}

/// The copies that a Transform effect makes of an object share the limit of its pattern brush. The brush
/// gives its pieces along the first copy, and each used tile once along the copies past the limit.
#[test]
fn pattern_brush_copies_of_one_object_share_a_limit() {
    use craft_geom::{Point, shapes};
    use vectorcraft_doc::{Effect, Node};
    use vectorcraft_render::BrushPlace;

    let (doc, mut stroke) = dense_pattern_brush();
    // Scale Strokes & Effects makes each copy an object of its own.
    let params = json!({"moveV": 5, "copies": 2, "strokes": true});
    stroke.effects.push(Effect { id: "distort.transform".into(), params, visible: true });
    let draw = |length| {
        let line = Node::path(NodeId(3), shapes::line(Point::ZERO, Point::new(length, 0.0)), stroke.clone());
        let mut drawn = vec![];
        vectorcraft_render::each_brushed_stroke(&Default::default(), &doc, &line, None, &mut |_, place, pieces| drawn.push((place, pieces.len())));
        drawn
    };
    assert_eq!(draw(30.0), [(BrushPlace::OnPieces, 3); 3], "within the limit: an end and two sides along each");
    let long = draw(1010.0);
    let [(BrushPlace::OnPieces, pieces), past @ ..] = &long[..] else { panic!("no pieces along the first copy: {long:?}") };
    assert!(*pieces > 50, "{pieces} pieces along the first copy");
    assert_eq!(past, [(BrushPlace::Anywhere, 2); 2], "past the limit: each tile once");
}

/// A pattern brush that uses up the shared room gives each used tile once. A short stroke with
/// fresh room gives the pieces where they lie along its path.
#[test]
fn pattern_brush_art_falls_back_to_tiles_when_it_uses_up_shared_room() {
    use craft_geom::{Point, shapes};
    use vectorcraft_brush::BrushLookup;
    use vectorcraft_doc::Node;
    use vectorcraft_render::{BrushPlace, BrushRoom, each_brushed_stroke_in_art};

    let (doc, stroke) = dense_pattern_brush();
    let brushes = BrushLookup::default();
    let draw = |length, room: &BrushRoom| {
        let line = Node::path(NodeId(3), shapes::line(Point::ZERO, Point::new(length, 0.0)), stroke.clone());
        let mut drawn = vec![];
        each_brushed_stroke_in_art(&brushes, &doc, &line, None, room, &mut |_, place, pieces| drawn.push((place, pieces.len())));
        drawn
    };

    // The long line fits 100 side pieces of about 4,096 anchors and one end piece. The 200,000 units
    // run out well below the brush's own anchor and tile limits.
    let room = BrushRoom::default();
    assert_eq!(draw(1010.0, &room), [(BrushPlace::Anywhere, 2)], "past the room: each tile once");
    assert_eq!(draw(30.0, &room), [(BrushPlace::Anywhere, 2)], "with no room left: each tile once");
    assert_eq!(draw(30.0, &BrushRoom::default()), [(BrushPlace::OnPieces, 3)], "within the room: an end and two sides");
}

/// A shadow of a brushed stroke draws around the pieces of its brush. A Radial Blur turns a piece about
/// the center of all of them, and an SVG filter can offset it, so those can draw it elsewhere.
#[test]
fn raster_effects_that_move_a_brushed_stroke_leave_its_place_open() {
    use vectorcraft_render::BrushPlace;
    let offset = json!({"xml": r#"<filter id="Offset"><feOffset dx="40"/></filter>"#});
    for (effect, params, want) in [
        ("stylize.dropShadow", json!({}), BrushPlace::Around),
        ("blur.radial", json!({"amount": 10}), BrushPlace::Anywhere),
        (vectorcraft_render::effects::SVG_FILTER, offset, BrushPlace::Anywhere),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = brushed_rectangle(&mut s, "Words");
        s.edit("Add an effect to the stroke", |d, _| {
            let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
            stroke.effects.push(vectorcraft_doc::Effect { id: effect.into(), params, visible: true });
            Ok(())
        })
        .unwrap();
        let d = &s.doc().unwrap().doc;
        let mut places = vec![];
        vectorcraft_render::each_brushed_stroke(&Default::default(), d, d.node(id).unwrap(), None, &mut |_, place, _| places.push(place));
        assert_eq!(places, [want], "{effect}");
    }
}

/// A clip group in the art of a symbol cuts the brushes in it where an instance draws them, so a brush
/// along edges that lie outside the clipping path names no type.
#[test]
fn a_clip_group_in_a_symbol_names_no_type_of_a_brush_outside_the_clip() {
    for (clip, named) in [(json!({"x": 80, "y": 70, "width": 120, "height": 40}), 0), (json!({"x": 80, "y": 20, "width": 120, "height": 90}), 1)] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
        let id = brushed_rectangle(&mut s, "Words");
        let shape = s.execute("shape.rectangle", &clip).unwrap()["id"].clone();
        let group = s.execute("object.clippingMask.make", &json!({"ids": [id.0, shape]})).unwrap()["id"].clone();
        s.execute("symbol.new", &json!({"name": "Clipped", "ids": [group]})).unwrap();
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), named, "clip {clip}: {warnings:?}");
    }
}

/// A compound shape draws the area of its members in its own fills and strokes, so the brush of a member
/// names no type.
#[test]
fn a_compound_shape_names_no_type_of_the_brushes_of_its_members() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = brushed_rectangle(&mut s, "Words");
    // The topmost member, whose fill and stroke the compound shape takes.
    let top = s.execute("shape.rectangle", &json!({"x": 100, "y": 60, "width": 100, "height": 50})).unwrap()["id"].clone();
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1, "apart");
    s.execute("object.compoundShape.make", &json!({"ids": [id.0, top]})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "in a compound shape");
}

/// The copies of a dense scatter brush along the characters of long type are gone through up to the
/// limit, and its type is still named.
#[test]
fn the_dense_brush_of_long_type_stays_within_the_copy_limit() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    // 200 bytes of type in each copy.
    let text = json!({"x": 0, "y": 15, "text": "Ab".repeat(100), "font": "Nonexistent Sans Probe"});
    let label = s.execute("text.create", &text).unwrap()["id"].clone();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Words", "ids": [label]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
    let id = plain_type(&mut s, &"HE".repeat(20), 12.0);
    let brushes = vectorcraft_brush::BrushLookup::default();
    let brush = brushes.get(&s.doc().unwrap().doc, "Words").unwrap();
    let vectorcraft_brush::BrushKind::Scatter(scatter) = &brush.kind else { panic!("expected a scatter brush") };
    // The copies are 0.4 pt apart, so the outlines of 40 characters have room for over 1,000.
    add_brushed_stroke(&mut s, id, "Words", 0.4 / vectorcraft_brush::scatter_art_width(scatter).unwrap());
    let d = &s.doc().unwrap().doc;
    let mut given = vec![];
    vectorcraft_render::each_brushed_stroke(&brushes, d, d.node(id).unwrap(), None, &mut |_, place, pieces| given.push((place, pieces.len())));
    let [(place, copies)] = given[..] else { panic!("one stroke: {given:?}") };
    assert_eq!(place, vectorcraft_render::BrushPlace::Anywhere, "the copies past the limit can draw elsewhere");
    assert!((1..=1000).contains(&copies), "{copies} copies hold over 200,000 bytes of type");
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
}

/// A check that has the layout of area type does not lay it out again for the brush on its characters.
#[test]
fn the_brush_of_laid_out_type_takes_its_layout() {
    use vectorcraft_text::test_fonts::layouts_on_this_thread;
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = NodeId(
        s.execute("text.create", &json!({"x": 40, "y": 40, "text": "Hi", "size": 40, "area": {"width": 200, "height": 100}})).unwrap()["id"]
            .as_u64()
            .unwrap(),
    );
    add_brushed_stroke(&mut s, id, "Words", 1.0);
    let d = &s.doc().unwrap().doc;
    let n = d.node(id).unwrap();
    let NodeKind::Text(t) = &n.kind else { panic!("expected type") };
    let layout = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let brushes = vectorcraft_brush::BrushLookup::default();
    let _fonts = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    // The first check also lays out the type in the art of the brush, whose width is then kept: it is not counted.
    let [_, given, own] = [Some(&layout), Some(&layout), None].map(|layout| {
        let (before, mut copies) = (layouts_on_this_thread(), 0);
        vectorcraft_render::each_brushed_stroke(&brushes, d, n, layout, &mut |_, _, pieces| copies += pieces.len());
        assert!(copies > 0, "the brush draws along the characters");
        layouts_on_this_thread() - before
    });
    assert_eq!((given, own), (0, 1), "the layouts of a check that has the layout, and of one that does not");
}

#[test]
fn print_preview_ignores_the_brush_art_of_a_transparent_effect_piece() {
    const ID: &str = "test.printpreview.brush.opacity";
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = brushed_rectangle(&mut s, "Words");
    let NodeKind::Path { path, .. } = &s.doc().unwrap().doc.node(id).unwrap().kind else { panic!("expected a path") };
    let path = path.clone();
    let paint = vectorcraft_color::Paint::solid(vectorcraft_color::Color::BLACK);
    let manifest = format!(
        r#"{{"id":"{ID}","name":"Brush opacity","version":"1","kind":"effect","api":3,"paintOutput":true,"appearanceOutput":true,"params":{{}}}}"#
    );
    s.edit("Add a painted effect to the brushed stroke", |d, _| {
        let stroke = d.node_mut(id).unwrap().appearance.stroke_mut().unwrap();
        stroke.effects.push(vectorcraft_doc::Effect { id: format!("plugin.{ID}"), params: json!({}), visible: true });
        Ok(())
    })
    .unwrap();
    for effects in [json!([]), json!([{"id": "path.offsetPath", "params": {"offset": 1.0}}])] {
        for (opacity, named) in [(0.5, 1), (0.0, 0)] {
            let output = json!({"objects": [{
                "path": path, "strokes": [{"paint": paint, "width": 1.0}], "opacity": opacity, "effects": effects,
            }]});
            let module = wat::parse_str(vectorcraft_plugins::wat::returning(&manifest, &output.to_string())).unwrap();
            vectorcraft_plugins::registry::install_bytes(&module).unwrap();
            let warnings = preview_fallback(&mut s, json!({}));
            vectorcraft_plugins::registry::remove(ID);
            assert_eq!(warnings.len(), named, "opacity: {opacity}, effects: {effects}, warnings: {warnings:?}");
        }
    }
}

/// Production Preflight and Print find the missing font, the overset type and the image in the brush
/// on a type path, once each however many copies the brush draws, and Preflight lists the type.
#[test]
fn the_art_of_a_type_paths_brush_is_checked_once() {
    for on_path in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let area = json!({"width": 50, "height": 20});
        let label = json!({"x": 10, "y": 10, "text": "Ab\nCd\nEf\nGh", "font": "Nonexistent Sans Probe", "size": 12, "area": area});
        let label = s.execute("text.create", &label).unwrap()["id"].clone();
        let image = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
        move_to(&mut s, image, 10.0, 32.0);
        s.execute("brush.new", &json!({"type": "scatter", "name": "Labels", "ids": [label, image.0]})).unwrap();
        s.execute("edit.clear", &json!({"ids": [label, image.0]})).unwrap();
        let id = type_on_brushed_path(&mut s, on_path, "Labels");
        for output in ["print", "pdf"] {
            let report = s.execute("document.preflight", &json!({"output": output})).unwrap();
            let found: Vec<_> = report["findings"].as_array().unwrap().iter().map(|f| (f["code"].clone(), f["ids"].clone())).collect();
            let expected = [(json!("missingFont"), json!([id.0])), (json!("overflow"), json!([id.0]))];
            assert_eq!(found, expected, "on a path: {on_path}, {output}");
            let resolution = report["checks"].as_array().unwrap().iter().find(|c| c["kind"] == "resolution").unwrap();
            assert_eq!(resolution["notChecked"], 1, "on a path: {on_path}, {output}: {report}");
        }
        assert_eq!(preview_and_print_notes(&mut s, &json!({"format": "pdf"}), &json!({})), [1, 1], "on a path: {on_path}");
        s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
        s.execute("stroke.setAdvanced", &json!({"brush": null})).unwrap();
        let report = s.execute("document.preflight", &json!({"output": "print"})).unwrap();
        assert_eq!(report["findings"], json!([]), "on a path: {on_path}, without the brush");
        assert_eq!(preview_and_print_notes(&mut s, &json!({"format": "pdf"}), &json!({})), [0, 0], "on a path: {on_path}, without the brush");
    }
}

/// Scatter brushes "Overprints" and "Knocks Out" of a damaged image in paper white, which overprints
/// in the first.
fn paper_white_brushes(s: &mut Session) {
    let image = crate::tests_menucmds::place_undecodable_png_sized(s, 16, 8);
    for (name, overprint) in [("Overprints", true), ("Knocks Out", false)] {
        s.edit("Colorize the image", |d, _| {
            let mut extras = d.node_mut(image).unwrap().extras_mut();
            extras.colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 255, 255))));
            extras.colorize_overprint = overprint;
            Ok(())
        })
        .unwrap();
        s.execute("brush.new", &json!({"type": "scatter", "name": name, "ids": [image.0]})).unwrap();
    }
    s.execute("edit.clear", &json!({"ids": [image.0]})).unwrap();
}

/// A PDF that keeps overprints draws no paper white image that overprints, also in the brush on a
/// type frame or a rectangle, so a damaged one is noted only when it knocks out or Discard White
/// Overprint is on.
#[test]
fn a_paper_white_image_in_a_brush_is_named_only_where_it_paints() {
    let [live, ..] = print_jobs();
    for area_type in [true, false] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        paper_white_brushes(&mut s);
        let id = if area_type { type_on_brushed_path(&mut s, false, "Overprints") } else { brushed_rectangle(&mut s, "Overprints") };
        for (name, overprint) in [("Overprints", true), ("Knocks Out", false)] {
            if area_type {
                s.execute("select.typePath", &json!({"ids": [id.0]})).unwrap();
                s.execute("stroke.setAdvanced", &json!({"brush": name})).unwrap();
            } else {
                s.execute("brush.apply", &json!({"name": name, "ids": [id.0]})).unwrap();
            }
            for discard in [false, true] {
                s.edit("Set Discard White Overprint", |d, _| {
                    d.setup.discard_white_overprint = discard;
                    Ok(())
                })
                .unwrap();
                let notes = usize::from(discard || !overprint);
                let found = preview_and_print_notes(&mut s, &live, &json!({}));
                assert_eq!(found, [notes; 2], "area type: {area_type}, {name}, discard: {discard}");
            }
        }
    }
}

/// The type in a brush is named when it is on the root object of a symbol that instances show, also a
/// hidden root, whose copies a Transform effect makes as separate objects.
#[test]
fn the_type_in_the_brush_of_a_symbols_hidden_root_is_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "Words", "Nonexistent Sans Probe");
    let id = brushed_rectangle(&mut s, "Words");
    let params = json!({"moveH": 5, "copies": 1});
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [id.0], "item": null, "params": params})).unwrap();
    s.execute("symbol.new", &json!({"name": "Sign"})).unwrap();
    for visible in [true, false] {
        s.edit("Show or hide the root", |d, _| {
            let root = std::sync::Arc::make_mut(&mut d.symbols[0].art);
            assert!(vectorcraft_render::effects::has_transform_art(root));
            root.visible = visible;
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_fallback(&mut s, json!({})).len(), 1, "visible: {visible}");
    }
}

/// A raster effect on one stroke draws only that stroke as an image, so the paper white image that
/// overprints in the brush of another stroke is still left out of a PDF and not noted. One on a
/// stroke without a width draws the whole object as an image.
#[test]
fn a_raster_effect_on_one_stroke_leaves_the_brush_of_another_alone() {
    let [live, ..] = print_jobs();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    // A new document has Discard White Overprint on, which would draw both images.
    s.edit("Keep white overprints", |d, _| {
        d.setup.discard_white_overprint = false;
        Ok(())
    })
    .unwrap();
    paper_white_brushes(&mut s);
    for (brush, width, notes) in [("Overprints", 2.0, 0), ("Overprints", 0.0, 1), ("Knocks Out", 2.0, 1)] {
        let id = brushed_rectangle(&mut s, brush);
        s.edit("Add a blurred stroke", |d, _| {
            let paint = &mut d.node_mut(id).unwrap().appearance;
            // The brushed stroke is the only fill or stroke that paints beside the blurred one.
            paint.items.retain(|i| !i.is_fill());
            let mut blurred = paint.stroke().unwrap().clone();
            blurred.brush = None;
            blurred.width = width;
            blurred.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
            paint.items.push(vectorcraft_doc::AppearanceItem::Stroke(blurred));
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [notes; 2], "{brush}, blurred width: {width}");
        s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    }
}

/// A stroke whose image from Rasterize a Transform effect moves is drawn beside the other strokes, so the
/// paper white image that overprints in the brush of a plain stroke is left out of a PDF and not noted.
/// In the brush of the rasterized stroke, the image is noted.
#[test]
fn a_moved_image_of_one_stroke_leaves_the_brush_of_a_plain_one_alone() {
    let [live, ..] = print_jobs();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    // A new document has Discard White Overprint on, which would draw the image in both brushes.
    s.edit("Keep white overprints", |d, _| {
        d.setup.discard_white_overprint = false;
        Ok(())
    })
    .unwrap();
    paper_white_brushes(&mut s);
    for (brush, rasterized, notes) in [("Overprints", false, 0), ("Overprints", true, 1), ("Knocks Out", false, 1)] {
        let id = brushed_rectangle(&mut s, brush);
        s.edit("Add a stroke and rasterize one", |d, _| {
            let paint = &mut d.node_mut(id).unwrap().appearance;
            paint.items.retain(|i| !i.is_fill());
            let mut brushed = paint.stroke().unwrap().clone();
            let mut other = vectorcraft_doc::StrokeLayer { brush: None, width: 2.0, ..brushed.clone() };
            let moved = if rasterized { &mut brushed } else { &mut other };
            moved.effects = vec![
                vectorcraft_doc::Effect { id: "rasterize".into(), params: json!({}), visible: true },
                vectorcraft_doc::Effect { id: "distort.transform".into(), params: json!({"moveH": 9}), visible: true },
            ];
            paint.items = vec![vectorcraft_doc::AppearanceItem::Stroke(brushed), vectorcraft_doc::AppearanceItem::Stroke(other)];
            Ok(())
        })
        .unwrap();
        let d = &s.doc().unwrap().doc;
        assert!(vectorcraft_render::effects::placed_image_group(d.node(id).unwrap()).is_some(), "{brush}, rasterized: {rasterized}");
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [notes; 2], "{brush}, rasterized: {rasterized}");
        s.execute("edit.clear", &json!({"ids": [id.0]})).unwrap();
    }
}

/// An export that turns type into an image says once that its frame's brush left ruby out.
#[test]
fn exports_report_ruby_left_out_in_a_type_frames_brush() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let label = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "A\nB\nC\nD"})).unwrap()["id"].as_u64().unwrap();
    s.edit("Add more ruby than a layout sets", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(NodeId(label)).unwrap().kind else { panic!("not type") };
        t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 7, "abcd"); 18];
        assert!(vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).ruby_omitted);
        Ok(())
    })
    .unwrap();
    s.execute("brush.new", &json!({"type": "scatter", "name": "Readings", "ids": [label]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [label]})).unwrap();
    let id = type_on_brushed_path(&mut s, false, "Readings");
    let blur = json!({"ids": [id.0], "item": null, "effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("effect.apply", &blur).unwrap();
    for format in ["svg", "pdf", "eps"] {
        let v = s.execute("document.export", &json!({"format": format})).unwrap();
        let ruby = v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("Ruby readings were omitted")).count();
        assert_eq!(ruby, 1, "{format}: {}", v["warnings"]);
    }
}

/// An export that keeps type on a hidden layer as an image says once that the type left ruby out.
#[test]
fn exports_that_keep_a_hidden_layer_report_ruby_left_out_in_its_images() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let layer = s.execute("layer.new", &json!({})).unwrap()["id"].as_u64().unwrap();
    let label = s.execute("text.create", &json!({"x": 10, "y": 20, "text": "A\nB\nC\nD"})).unwrap()["id"].as_u64().unwrap();
    let blur = json!({"ids": [label], "item": null, "effect": "blur.radial", "params": {"amount": 4, "quality": "draft"}});
    s.execute("effect.apply", &blur).unwrap();
    s.edit("Add more ruby than a layout sets", |d, _| {
        let NodeKind::Text(t) = &mut d.node_mut(NodeId(label)).unwrap().kind else { panic!("not type") };
        t.ruby = vec![vectorcraft_doc::RubySpan::new(0, 7, "abcd"); 18];
        d.node_mut(NodeId(layer)).unwrap().visible = false;
        Ok(())
    })
    .unwrap();
    for (format, option) in [("svg", "hiddenLayers"), ("pdf", "createLayers")] {
        for (keeps, reported) in [(false, 0), (true, 1)] {
            let v = s.execute("document.export", &json!({"format": format, option: keeps})).unwrap();
            let ruby = v["warnings"].as_array().unwrap().iter().filter(|w| w.as_str().unwrap().contains("Ruby readings were omitted")).count();
            assert_eq!(ruby, reported, "{format}, {option} {keeps}: {}", v["warnings"]);
        }
    }
}

#[test]
fn type_in_an_opacity_mask_prints_and_type_clipped_away_does_not() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 200, "height": 100})).unwrap()["id"].clone();
    let mask = type_in(&mut s, 20.0, 60.0, "Nonexistent Sans Probe");
    s.execute("transparency.makeOpacityMask", &json!({"ids": [shape, mask]})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1, "the mask's type");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = type_in(&mut s, 10.0, 150.0, "Nonexistent Sans Probe");
    assert_eq!(preview_fallback(&mut s, json!({})).len(), 1);
    let clip = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 100, "height": 50})).unwrap()["id"].clone();
    s.execute("select.set", &json!({"ids": [id, clip]})).unwrap();
    let group = s.execute("object.clippingMask.make", &json!({})).unwrap()["id"].clone();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "outside its clipping path");
    // Also in a symbol's art.
    s.execute("symbol.new", &json!({"name": "Clipped", "ids": [group]})).unwrap();
    assert_eq!(preview_fallback(&mut s, json!({})), Vec::<String>::new(), "outside its clipping path in a symbol");
}

/// How many warnings of `reply` say that an image couldn't be decoded.
fn undecoded_notes(reply: &Value) -> usize {
    let note = "an image couldn't be decoded and is missing from the picture";
    reply["warnings"].as_array().unwrap().iter().filter(|w| w.as_str() == Some(note)).count()
}

/// The jobs whose art reaches the page by a different route each: live in a PDF, through the
/// flattener, as one bitmap and in PostScript.
fn print_jobs() -> [Value; 4] {
    [
        json!({"format": "pdf"}),
        json!({"format": "pdf", "settings": {"advanced": {"flattenerPreset": "High Resolution"}}}),
        json!({"format": "pdf", "settings": {"advanced": {"printAsBitmap": true}}}),
        json!({"format": "postscript"}),
    ]
}

/// How many times `print.preview` and `file.print` note an undecoded image for `job` with
/// `settings` over it.
fn preview_and_print_notes(s: &mut Session, job: &Value, settings: &Value) -> [usize; 2] {
    let mut p = job.clone();
    for (key, value) in settings.as_object().unwrap() {
        p["settings"][key] = value.clone();
    }
    ["print.preview", "file.print"].map(|command| undecoded_notes(&s.execute(command, &p).unwrap_or_else(|e| panic!("{command} {p}: {e}"))))
}

/// Move object `id` so that its bounds start at (x, y).
fn move_to(s: &mut Session, id: NodeId, x: f64, y: f64) {
    let at = s.doc().unwrap().doc.node(id).and_then(|n| n.geometric_bounds()).unwrap();
    s.execute("object.move", &json!({"ids": [id.0], "dx": x - at.x0, "dy": y - at.y0})).unwrap();
}

/// A damaged image under a see-through rectangle on the second artboard is named once, only when
/// that artboard prints and only on a layer that prints.
#[test]
fn an_image_that_cant_be_decoded_is_named_where_it_prints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    s.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 10.0, "width": 20, "height": 20})).unwrap();
    for job in print_jobs() {
        assert_eq!(preview_and_print_notes(&mut s, &job, &json!({})), [0, 0], "{job} without images");
    }
    let layer = s.execute("layer.new", &json!({"top": true})).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, cut, boards[1].x0 + 20.0, boards[1].y0 + 20.0);
    let over = s.execute("shape.rectangle", &json!({"x": boards[1].x0 + 10.0, "y": boards[1].y0 + 10.0, "width": 40, "height": 30})).unwrap();
    s.execute("object.setProps", &json!({"ids": [over["id"]], "opacity": 50})).unwrap();
    for job in print_jobs() {
        for (range, notes) in [("1", 0), ("2", 1), ("1-2", 1)] {
            let settings = json!({"artboards": "range", "range": range});
            assert_eq!(preview_and_print_notes(&mut s, &job, &settings), [notes; 2], "{job} artboards {range}");
        }
    }
    s.execute("layer.setProps", &json!({"id": layer, "visible": false})).unwrap();
    for job in print_jobs() {
        assert_eq!(preview_and_print_notes(&mut s, &job, &json!({})), [0, 0], "{job} on a hidden layer");
    }
}

/// Separations are refused when a raster effect or the flattener drew its picture without a CMYK image
/// for want of memory for its inks: the plates would lack the image. A composite job names it instead,
/// and an image on a hidden layer stops nothing.
#[test]
fn separations_of_a_picture_without_a_cmyk_images_inks_are_refused() {
    use vectorcraft_doc::cmyk::{Inks, with_image_room};
    let flattener = json!({"flattenerPreset": "High Resolution"});
    let jobs = [
        ("effect", "pdf", "separations", json!({})),
        ("effect", "postscript", "separations", json!({})),
        ("effect", "pdf", "inRipSeparations", json!({})),
        ("effect", "postscript", "inRipSeparations", json!({})),
        ("flattener", "pdf", "separations", flattener.clone()),
        ("flattener", "postscript", "separations", flattener),
    ];
    for (i, (what, format, mode, advanced)) in (0u8..).zip(jobs) {
        let mut s = Session::new();
        // The pictures of an RGB document hold no inks, so the writer needs no memory for theirs.
        s.execute("file.new", &json!({"width": 100, "height": 80, "colorMode": "rgb"})).unwrap();
        // Each job draws an image that nothing has decoded.
        let blob = vectorcraft_doc::ImageBlob::cmyk_tiff(&Inks::new(4, 4, [187, 83, 29, 40 + i].repeat(16)).unwrap()).unwrap();
        let layer = s
            .edit("Place", |d, _| {
                d.images.insert("inks".into(), blob);
                let (id, xf) = (d.alloc_id(), craft_geom::Affine::translate((20.0, 20.0)) * craft_geom::Affine::scale(10.0));
                let placement = Default::default();
                let im = vectorcraft_doc::ImageObject { key: "inks".into(), width: 4, height: 4, xf, link: None, placement, pixels: None };
                let mut n = vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Image(Box::new(im)));
                if what == "effect" {
                    n.appearance.effects.push(vectorcraft_doc::Effect { id: "blur.radial".into(), params: json!({"amount": 10}), visible: true });
                }
                let layer = d.default_layer();
                d.insert(layer, usize::MAX, n)?;
                Ok(layer)
            })
            .unwrap()
            .expect("a new document has a layer");
        if what == "flattener" {
            let over = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 60})).unwrap();
            s.execute("object.setProps", &json!({"ids": [over["id"]], "opacity": 50})).unwrap();
        }
        let job = |mode: &str| json!({"format": format, "settings": {"output": {"mode": mode}, "advanced": advanced.clone()}});
        let case = format!("{what}, {format}, {mode}");
        let refused = with_image_room(1, || s.execute("file.print", &job(mode))).unwrap_err().to_string();
        assert!(refused.contains("there isn't enough memory for the ink plates of an image"), "{case}: {refused}");
        let composite = with_image_room(1, || s.execute("file.print", &job("composite"))).unwrap();
        assert_eq!(undecoded_notes(&composite), 1, "{case}: {composite}");
        s.execute("layer.setProps", &json!({"id": layer.0, "visible": false})).unwrap();
        with_image_room(1, || s.execute("file.print", &job(mode))).unwrap_or_else(|e| panic!("{case}, hidden: {e}"));
        s.execute("layer.setProps", &json!({"id": layer.0, "visible": true})).unwrap();
        let whole = s.execute("file.print", &job(mode)).unwrap_or_else(|e| panic!("{case}: {e}"));
        assert_eq!(undecoded_notes(&whole), 0, "{case}: {whole}");
    }
}

/// No job draws a hidden object of a pattern's tile, so its damaged image is named only while the
/// object shows.
#[test]
fn a_damaged_image_in_a_pattern_tile_is_named_only_while_it_shows() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let id = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Tile", "width": 40, "height": 40, "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let shape = s.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 60, "height": 50})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [shape], "swatch": "Tile"})).unwrap();
    for (visible, notes) in [(true, 1), (false, 0)] {
        let state = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        for art in &mut doc.pattern_mut("Tile").unwrap().art {
            std::sync::Arc::make_mut(art).visible = visible;
        }
        state.revision += 1;
        for job in print_jobs() {
            assert_eq!(preview_and_print_notes(&mut s, &job, &json!({})), [notes; 2], "{job}, visible: {visible}");
        }
    }
}

/// A hidden repeat used as a clipping path clips to the frames of its images, so a damaged one
/// among them is not missing from the page.
#[test]
fn a_damaged_image_in_a_hidden_clipping_path_is_not_named() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let rect = json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70});
    let rect = NodeId(s.execute("shape.rectangle", &rect).unwrap()["id"].as_u64().unwrap());
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, cut, board.x0 + 20.0, board.y0 + 20.0);
    let repeat = s.execute("object.repeat.grid", &json!({"ids": [cut.0], "rows": 1, "cols": 2})).unwrap()["id"].as_u64().unwrap();
    let [live, ..] = print_jobs();
    assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [1, 1], "the repeat prints");
    s.edit("Make Live Clipping Path", |d, _| {
        let id = d.alloc_id();
        d.node_mut(NodeId(repeat)).unwrap().visible = false;
        d.wrap(&[NodeId(repeat), rect], |children| vectorcraft_doc::Node::new(id, vectorcraft_doc::NodeKind::Group { children, clip: true }))?;
        Ok(())
    })
    .unwrap();
    assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [0, 0], "the repeat clips");
}

fn clip_group(s: &mut Session, [path, art]: [NodeId; 2], visible: bool) -> NodeId {
    s.edit("Make Clipping Group", |d, _| {
        let id = d.alloc_id();
        d.node_mut(path).unwrap().visible = visible;
        Ok(d.wrap(&[path, art], |children| vectorcraft_doc::Node::new(id, NodeKind::Group { children, clip: true }))?)
    })
    .unwrap()
}

fn add_pathfinder_union(s: &mut Session, group: NodeId) {
    s.edit("Add", |d, _| {
        let add = vectorcraft_doc::Effect { id: "pathfinder.add".into(), params: json!({}), visible: true };
        d.node_mut(group).unwrap().appearance.effects.push(add);
        Ok(())
    })
    .unwrap();
}

/// A Repeat, Repeater, or group holding type in a missing font.
fn repeated_type(s: &mut Session, kind: &str) -> NodeId {
    let made = |v: Value| NodeId(v["id"].as_u64().unwrap());
    let text = NodeId(type_in(s, 20.0, 50.0, "Nonexistent Sans Probe"));
    let text_boundary = matches!(kind, "boundary" | "open boundary");
    let size = if text_boundary { 2 } else { 80 };
    let rect = made(s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": size, "height": size})).unwrap());
    let art = match kind {
        "clipped Repeater" | "clipped Repeater in an operation" | "open Repeater" | "boundary" | "open boundary" => {
            let boundary = if text_boundary { text } else { rect };
            let clipped = !matches!(kind, "open Repeater" | "open boundary");
            let options = json!({"ids": [text.0, rect.0], "boundary": boundary.0, "clipped": clipped});
            let repeater = made(s.execute("object.repeater.make", &options).unwrap());
            if kind == "clipped Repeater in an operation" {
                let group = made(s.execute("object.group", &json!({"ids": [repeater.0]})).unwrap());
                add_pathfinder_union(s, group);
                return group;
            }
            return repeater;
        }
        "symbol" => {
            let instance = made(s.execute("symbol.new", &json!({"name": "Word", "ids": [text.0]})).unwrap());
            made(s.execute("object.group", &json!({"ids": [instance.0, rect.0]})).unwrap())
        }
        "inline graphic" => {
            let instance = made(s.execute("symbol.new", &json!({"name": "Word", "ids": [text.0]})).unwrap());
            s.execute("edit.clear", &json!({"ids": [instance.0]})).unwrap();
            let plain = type_in(s, 20.0, 50.0, vectorcraft_text::FALLBACK_FAMILY);
            s.execute("text.insertInline", &json!({"id": plain, "at": 1, "symbol": "Word"})).unwrap();
            NodeId(plain)
        }
        "transparent" => {
            s.execute("transparency.set", &json!({"ids": [text.0], "opacity": 0})).unwrap();
            text
        }
        "clipped by a nested group" | "clipped in an operation" | "unrepeated operation" | "clipping path" | "hidden clipping path" => {
            let clips = kind.ends_with("clipping path");
            let order = if clips { [text, rect] } else { [rect, text] };
            let nested = clip_group(s, order, kind != "hidden clipping path");
            if !kind.contains("operation") {
                nested
            } else {
                let group = made(s.execute("object.group", &json!({"ids": [nested.0]})).unwrap());
                add_pathfinder_union(s, group);
                group
            }
        }
        _ => panic!("unknown repeated type kind: {kind}"),
    };
    if kind == "unrepeated operation" {
        return art;
    }
    made(s.execute("object.repeat.grid", &json!({"ids": [art.0], "rows": 1, "cols": 2})).unwrap())
}

/// Checks that live clipping paths warn about type that shapes the region and that printed repeats
/// warn about type they draw. Transparent type shapes the region even when the repeat is visible.
#[test]
fn a_live_clipping_path_names_only_the_type_that_shapes_its_region() {
    for (kind, printed, clipping) in [
        ("symbol", 1, 0),
        ("inline graphic", 1, 0),
        ("clipped by a nested group", 1, 0),
        ("clipped in an operation", 1, 1),
        ("unrepeated operation", 1, 1),
        ("clipping path", 1, 1),
        ("hidden clipping path", 1, 1),
        ("clipped Repeater", 1, 0),
        ("clipped Repeater in an operation", 1, 1),
        ("open Repeater", 1, 1),
        ("boundary", 1, 1),
        ("open boundary", 1, 0),
        ("transparent", 0, 1),
    ] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let repeat = repeated_type(&mut s, kind);
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), printed, "{kind}, printed: {warnings:?}");
        let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 300, "height": 200})).unwrap();
        let art = NodeId(art["id"].as_u64().unwrap());
        clip_group(&mut s, [repeat, art], false);
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), clipping, "{kind}, clipping: {warnings:?}");
        if kind == "transparent" {
            s.edit("Show Live Clipping Path", |d, _| {
                d.node_mut(repeat).unwrap().visible = true;
                Ok(())
            })
            .unwrap();
            let warnings = preview_fallback(&mut s, json!({}));
            assert_eq!(warnings.len(), 1, "{kind}, visible clipping path: {warnings:?}");
        }
    }
}

#[test]
fn a_visible_clipping_path_names_transparent_clipped_type_inside_an_operation() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let text = type_in(&mut s, 20.0, 50.0, "Nonexistent Sans Probe");
    s.execute("transparency.set", &json!({"ids": [text], "opacity": 0})).unwrap();
    let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 80, "height": 80})).unwrap();
    let nested = clip_group(&mut s, [NodeId(rect["id"].as_u64().unwrap()), NodeId(text)], true);
    let group = s.execute("object.group", &json!({"ids": [nested.0]})).unwrap();
    let path = NodeId(group["id"].as_u64().unwrap());
    let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 300, "height": 200})).unwrap();
    clip_group(&mut s, [path, NodeId(art["id"].as_u64().unwrap())], true);

    assert!(preview_fallback(&mut s, json!({})).is_empty());
    add_pathfinder_union(&mut s, path);
    let warnings = preview_fallback(&mut s, json!({}));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Nonexistent Sans Probe"), "{warnings:?}");
}

/// Opaque type outside a nested clip still shapes the region when a Pathfinder operation takes it or
/// a clipping layer holds it, in a visible clipping path as in a hidden one.
#[test]
fn a_clipping_path_names_opaque_type_outside_a_nested_clip() {
    for (kind, layer, operation, repeated, expected) in [
        ("a clip group", false, false, false, 0),
        ("a clip group in a union", false, true, false, 1),
        ("a repeated clip group", false, false, true, 0),
        ("a repeated clip group in a union", false, true, true, 1),
        ("a clipping layer", true, false, false, 1),
        ("a clipping layer in a union", true, true, false, 1),
    ] {
        for visible in [true, false] {
            let mut s = Session::new();
            s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
            let rect = |s: &mut Session, [x, y, w, h]: [i32; 4]| {
                let made = s.execute("shape.rectangle", &json!({"x": x, "y": y, "width": w, "height": h})).unwrap();
                NodeId(made["id"].as_u64().unwrap())
            };
            // The nested clip shows nothing of the type. The wide rectangle holds the region over it.
            let clip = rect(&mut s, [200, 150, 20, 20]);
            let text = NodeId(type_in(&mut s, 20.0, 50.0, "Nonexistent Sans Probe"));
            let wide = rect(&mut s, [5, 5, 280, 180]);
            let mut path = s
                .edit("Nest Clip", |d, _| {
                    let id = d.alloc_id();
                    let nested = d.wrap(&[clip, text], |children| {
                        if !layer {
                            return vectorcraft_doc::Node::new(id, NodeKind::Group { children, clip: true });
                        }
                        let mut layer = vectorcraft_doc::Node::layer(id, "Clip", vectorcraft_doc::LayerColor::Preset(1));
                        layer.set_clips(true);
                        *layer.children_mut().unwrap() = children;
                        layer
                    })?;
                    let id = d.alloc_id();
                    Ok(d.wrap(&[nested, wide], |children| vectorcraft_doc::Node::group(id, children))?)
                })
                .unwrap();
            if operation {
                add_pathfinder_union(&mut s, path);
            }
            if repeated {
                let repeat = s.execute("object.repeat.grid", &json!({"ids": [path.0], "rows": 1, "cols": 1})).unwrap();
                path = NodeId(repeat["id"].as_u64().unwrap());
            }
            let art = rect(&mut s, [0, 0, 300, 200]);
            clip_group(&mut s, [path, art], visible);
            let warnings = preview_fallback(&mut s, json!({}));
            assert_eq!(warnings.len(), expected, "{kind}, visible: {visible}: {warnings:?}");
        }
    }
}

#[test]
fn a_clipping_layer_names_hidden_clipping_type_inside_an_operation() {
    for visible in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
        let text = NodeId(type_in(&mut s, 20.0, 50.0, "Nonexistent Sans Probe"));
        let rect = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 80, "height": 80})).unwrap();
        let rect = NodeId(rect["id"].as_u64().unwrap());
        let path = s
            .edit("Wrap Clipping Layer", |d, _| {
                d.node_mut(text).unwrap().visible = false;
                let id = d.alloc_id();
                let layer = d.wrap(&[text, rect], |children| {
                    let mut layer = vectorcraft_doc::Node::layer(id, "Clip", vectorcraft_doc::LayerColor::Preset(1));
                    layer.set_clips(true);
                    *layer.children_mut().unwrap() = children;
                    layer
                })?;
                let id = d.alloc_id();
                Ok(d.wrap(&[layer], |children| {
                    let mut group = vectorcraft_doc::Node::group(id, children);
                    group.opacity = 0.0;
                    group
                })?)
            })
            .unwrap();
        let art = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 300, "height": 200})).unwrap();
        clip_group(&mut s, [path, NodeId(art["id"].as_u64().unwrap())], visible);

        let warnings = preview_fallback(&mut s, json!({}));
        assert!(warnings.is_empty(), "hidden clipping type in the plain group (visible: {visible}): {warnings:?}");
        add_pathfinder_union(&mut s, path);
        let warnings = preview_fallback(&mut s, json!({}));
        assert_eq!(warnings.len(), 1, "hidden clipping type in the union (visible: {visible}): {warnings:?}");
    }
}

/// A 3D face draws the fills and strokes of its symbol's art and none of its images, so a damaged
/// image there is not missing from the page, unless it is in a pattern that paints a fill.
#[test]
fn a_damaged_image_on_a_3d_face_is_named_only_in_a_pattern() {
    for in_pattern in [false, true] {
        let mut s = Session::new();
        s.execute("file.new", &json!({"width": 200, "height": 200})).unwrap();
        let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
        move_to(&mut s, cut, 60.0, 60.0);
        let shape = s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 40, "height": 40})).unwrap()["id"].clone();
        let mut ids = vec![shape.clone(), json!(cut.0)];
        if in_pattern {
            s.execute("object.pattern.make", &json!({"ids": [cut.0], "name": "Tile", "width": 40, "height": 40, "edit": false})).unwrap();
            s.execute("paint.setFill", &json!({"ids": [shape], "swatch": "Tile"})).unwrap();
            s.execute("select.set", &json!({"ids": [cut.0]})).unwrap();
            s.execute("edit.clear", &json!({})).unwrap();
            ids.truncate(1);
        }
        s.execute("symbol.new", &json!({"name": "Label", "ids": ids})).unwrap();
        let [live, ..] = print_jobs();
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [1, 1], "an instance, in a pattern: {in_pattern}");
        s.execute("select.all", &json!({})).unwrap();
        s.execute("edit.clear", &json!({})).unwrap();
        let id = s.execute("path.create", &json!({"d": "M50 50L150 50L150 150L50 150Z"})).unwrap()["id"].as_u64().unwrap();
        s.edit("3D effect", |d, _| {
            let mut a = vectorcraft_doc::Appearance::default_art();
            let params = json!({"rotationX": 0.0, "rotationY": 0.0, "rotationZ": 0.0, "graphics": [{"symbol": "Label", "face": "front"}]});
            a.effects.push(vectorcraft_doc::Effect { id: "threeD.extrude".into(), params, visible: true });
            d.node_mut(NodeId(id)).unwrap().appearance = a.into();
            Ok(())
        })
        .unwrap();
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [usize::from(in_pattern); 2], "a face, in a pattern: {in_pattern}");
    }
}

/// A fill of an image prints only with an effect that gives it a shape. A damaged image in the
/// pattern of that fill is named only then.
#[test]
fn a_damaged_image_in_the_pattern_of_an_image_fill_is_named_when_the_fill_prints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    s.execute("select.set", &json!({"ids": [cut.0]})).unwrap();
    s.execute("object.pattern.make", &json!({"name": "Tile", "width": 40, "height": 40, "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [cut.0]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    let mut png = vec![];
    image::RgbImage::from_pixel(24, 12, image::Rgb([37, 118, 201])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let r = s.execute("file.place", &json!({"name": "good.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let board = s.doc().unwrap().doc.artboards[0].rect;
    move_to(&mut s, id, board.x0 + 20.0, board.y0 + 20.0);
    s.edit("fill", |d, _| {
        let paint = vectorcraft_color::Paint::Pattern { pattern: "Tile".into(), xf: Default::default() };
        let fill = vectorcraft_doc::AppearanceItem::Fill(vectorcraft_doc::FillLayer::new(paint));
        d.node_mut(id).unwrap().appearance = vectorcraft_doc::Appearance { items: vec![fill], ..Default::default() }.into();
        Ok(())
    })
    .unwrap();
    for job in print_jobs() {
        assert_eq!(preview_and_print_notes(&mut s, &job, &json!({})), [0, 0], "{job} without a shape");
    }
    s.execute("effect.apply", &json!({"ids": [id.0], "effect": "convertToShape.rectangle", "item": 0})).unwrap();
    for job in print_jobs() {
        assert_eq!(preview_and_print_notes(&mut s, &job, &json!({})), [1, 1], "{job} with a shape");
    }
}

/// PDF separations leave out an overprinting colorized image that puts down none of the inks that
/// print, so one that is damaged or missing is noted only when the plate of its ink prints.
#[test]
fn an_undecodable_overprinting_image_is_named_on_its_ink_plate() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "colorMode": "cmyk"})).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let id = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, id, board.x0 + 20.0, board.y0 + 20.0);
    let colorize = |s: &mut Session, id, color, overprint| {
        let state = s.doc_mut().unwrap();
        {
            let mut extras = std::sync::Arc::make_mut(&mut state.doc).node_mut(id).unwrap().extras_mut();
            extras.colorize = Some(Box::new(Paint::solid(color)));
            extras.colorize_overprint = overprint;
        }
        state.revision += 1;
    };
    let [live, _, _, postscript] = print_jobs();
    colorize(&mut s, id, Color::cmyk(0.0, 0.0, 0.0, 1.0), false);
    let inks = ["Cyan", "Magenta", "Yellow", "Black"].map(|name| json!({"name": name, "print": name == "Magenta"}));
    for (overprint, expected) in [(false, [1, 1]), (true, [0, 0])] {
        let settings = json!({"output": {"mode": "separations", "inks": inks, "overprintBlack": overprint}});
        assert_eq!(preview_and_print_notes(&mut s, &live, &settings), expected, "Overprint Black: {overprint}");
    }
    colorize(&mut s, id, Color::cmyk(1.0, 0.0, 0.0, 0.0), true);
    let notes = |s: &mut Session| {
        ["Cyan", "Magenta"].map(|plate| {
            let inks = ["Cyan", "Magenta", "Yellow", "Black"].map(|name| json!({"name": name, "print": name == plate}));
            preview_and_print_notes(s, &live, &json!({"output": {"mode": "separations", "inks": inks}}))
        })
    };
    assert_eq!(notes(&mut s), [[1, 1], [0, 0]], "damaged");
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &json!({"x": board.x0 + 15.0, "y": board.y0 + 15.0, "width": 40, "height": 30})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [id.0, white]})).unwrap();
    assert_eq!(notes(&mut s), [[1, 1], [0, 0]], "masked");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    {
        let mut masked = Session::new();
        masked.execute("file.new", &json!({"width": 100, "height": 80, "colorMode": "cmyk"})).unwrap();
        let board = masked.doc().unwrap().doc.artboards[0].rect;
        let mut png = vec![];
        image::RgbaImage::from_pixel(16, 8, image::Rgba([30, 30, 30, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let r = masked.execute("file.place", &json!({"name": "art.png", "dataBase64": vectorcraft_format::base64_encode(&png)})).unwrap();
        let art = NodeId(r["ids"][0].as_u64().unwrap());
        move_to(&mut masked, art, board.x0 + 20.0, board.y0 + 20.0);
        colorize(&mut masked, art, Color::cmyk(1.0, 0.0, 0.0, 0.0), true);
        let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut masked, 16, 8);
        move_to(&mut masked, cut, board.x0 + 20.0, board.y0 + 20.0);
        masked.execute("transparency.makeOpacityMask", &json!({"ids": [art.0, cut.0]})).unwrap();
        assert_eq!(notes(&mut masked), [[1, 1], [0, 0]], "damaged mask");
    }
    // PostScript flattens each plate once it is made, so the plates without the ink leave the image out too.
    let magenta = json!({"output": {"mode": "separations", "inks": inks}});
    assert_eq!(preview_and_print_notes(&mut s, &postscript, &magenta), [0, 0], "PostScript without its plate");
    let all = json!({"output": {"mode": "separations"}});
    assert_eq!(preview_and_print_notes(&mut s, &postscript, &all), [1, 1], "PostScript with its plate");
    // Without its overprint the image is drawn on every plate, whichever way the job names the preset.
    s.execute("flattener.presets.save", &json!({"name": "Knockout", "options": {"preserveOverprints": false}})).unwrap();
    let named = json!({"format": "postscript", "flattenerPreset": "Knockout"});
    assert_eq!(preview_and_print_notes(&mut s, &named, &magenta), [1, 1], "a named preset that drops overprints");
    let chosen = json!({"format": "postscript", "flattenerPreset": "medium"});
    let mut knockout = magenta.clone();
    knockout["advanced"] = json!({"flattenerPreset": "Knockout"});
    assert_eq!(preview_and_print_notes(&mut s, &postscript, &knockout), [1, 1], "the settings' preset");
    assert_eq!(preview_and_print_notes(&mut s, &chosen, &knockout), [0, 0], "a named preset over the settings' one");
    let show = |s: &mut Session, images| {
        let state = s.doc_mut().unwrap();
        state.revision += 1;
        std::mem::replace(&mut std::sync::Arc::make_mut(&mut state.doc).images, images)
    };
    let images = show(&mut s, Default::default());
    assert_eq!(notes(&mut s), [[1, 1], [0, 0]], "missing");
    show(&mut s, images);
    let group = s.execute("object.group", &json!({"ids": [id.0]})).unwrap()["id"].clone();
    s.execute(
        "effect.apply",
        &json!({"ids": [group], "item": null, "effect": "adjust.shiftToColor",
            "params": {"color": "#ff00ff", "amount": 100, "preserveLightness": false}}),
    )
    .unwrap();
    assert_eq!(notes(&mut s)[1], [1, 1], "color adjustment on a group");
    s.execute("edit.undo", &json!({})).unwrap();
    s.execute("edit.undo", &json!({})).unwrap();
    // The writer draws the image that is a symbol's art by itself on every plate.
    s.execute("symbol.new", &json!({"name": "Stamp", "ids": [id.0]})).unwrap();
    assert_eq!(notes(&mut s), [[1, 1], [1, 1]], "a symbol's art");
}

/// An opacity mask that holds a damaged image takes the masked art off every tile it reaches, so
/// a tile that doesn't show the image is noted too.
#[test]
fn a_damaged_image_in_an_opacity_mask_is_named_on_a_tile_without_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let rect = json!({"x": board.x0 + 5.0, "y": board.y0 + 5.0, "width": 90, "height": 70});
    let art = s.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"color": "#ffffff", "defaultsOnly": true})).unwrap();
    let white = s.execute("shape.rectangle", &rect).unwrap()["id"].clone();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, cut, board.x0 + 75.0, board.y0 + 60.0);
    let state = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut state.doc);
    doc.setup.discard_white_overprint = false;
    {
        let mut extras = doc.node_mut(cut).unwrap().extras_mut();
        extras.colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 255, 255))));
        extras.colorize_overprint = true;
    }
    state.revision += 1;
    let [live, ..] = print_jobs();
    assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [0, 0]);
    let mask = s.execute("object.group", &json!({"ids": [white, cut.0]})).unwrap()["id"].clone();
    s.execute("transparency.makeOpacityMask", &json!({"ids": [art, mask]})).unwrap();
    assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [1, 1]);
    let tile = json!({"media": "custom", "width": 60, "height": 50, "scaling": "tileFull", "tileRange": "1"});
    // The jobs that draw the masked art into images.
    for job in &print_jobs()[1..] {
        assert_eq!(preview_and_print_notes(&mut s, job, &tile), [1, 1], "{job}");
    }
}

/// A PDF holds a JPEG's data as it is, so a JPEG without its pixel data is noted only by a job that
/// draws or colorizes it, or when a raster effect draws it. An image lost in an effect that doesn't
/// print is not noted for it.
#[test]
fn a_damaged_jpeg_is_named_only_by_a_job_that_decodes_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let blurred = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, blurred, boards[1].x0 + 40.0, boards[1].y0 + 40.0);
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [blurred.0], "params": {"radius": 2}})).unwrap();
    let mut jpeg = vec![];
    image::RgbImage::from_pixel(16, 8, image::Rgb([200, 30, 30])).write_to(&mut std::io::Cursor::new(&mut jpeg), image::ImageFormat::Jpeg).unwrap();
    let r = s.execute("file.place", &json!({"name": "cut.jpg", "dataBase64": vectorcraft_format::base64_encode(&jpeg)})).unwrap();
    let id = NodeId(r["ids"][0].as_u64().unwrap());
    let show = |s: &mut Session, jpeg: &[u8]| {
        let cut = vectorcraft_doc::ImageBlob::new("image/jpeg", jpeg.to_vec());
        let key = cut.content_key();
        let state = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.images.insert(key.clone(), cut);
        let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("{id:?} is not an image") };
        im.key = key;
        state.revision += 1;
    };
    let scan = jpeg.windows(2).position(|w| w == [0xFF, 0xDA]).unwrap();
    let scan_header = scan + 2 + usize::from(u16::from_be_bytes([jpeg[scan + 2], jpeg[scan + 3]]));
    show(&mut s, &jpeg[..scan_header]);
    move_to(&mut s, id, boards[0].x0 + 40.0, boards[0].y0 + 40.0);
    let [live, _, bitmap, _] = print_jobs();
    let first = json!({"artboards": "range", "range": "1"});
    assert_eq!(preview_and_print_notes(&mut s, &live, &first), [0, 0]);
    assert_eq!(preview_and_print_notes(&mut s, &bitmap, &first), [1, 1]);
    // A job that converts the colors writes the JPEG it can't decode as it is.
    let mut profile = first.clone();
    profile["color"] = json!({"profile": vectorcraft_color::cms::GENERIC_CMYK});
    assert_eq!(preview_and_print_notes(&mut s, &live, &profile), [0, 0]);
    // Without the scan's header the PDF can't hold it.
    show(&mut s, &jpeg[..scan]);
    assert_eq!(preview_and_print_notes(&mut s, &live, &first), [1, 1]);
    show(&mut s, &jpeg[..scan_header]);
    let colorize = |s: &mut Session, paint| {
        let state = s.doc_mut().unwrap();
        std::sync::Arc::make_mut(&mut state.doc).node_mut(id).unwrap().extras_mut().colorize = paint;
        state.revision += 1;
    };
    colorize(&mut s, Some(Box::new(Paint::solid(Color::rgb8(255, 0, 0)))));
    assert_eq!(preview_and_print_notes(&mut s, &live, &first), [1, 1]);
    colorize(&mut s, Some(Box::new(Paint::solid(Color::rgb8(255, 255, 255)))));
    for (discard, notes) in [(false, 0), (true, 1)] {
        let state = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.setup.discard_white_overprint = discard;
        doc.node_mut(id).unwrap().extras_mut().colorize_overprint = true;
        state.revision += 1;
        assert_eq!(preview_and_print_notes(&mut s, &live, &first), [notes; 2]);
    }
    colorize(&mut s, None);
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [id.0], "params": {"radius": 2}})).unwrap();
    assert_eq!(preview_and_print_notes(&mut s, &live, &first), [1, 1]);
}

/// An image whose pixels the document doesn't hold is noted once by every job, with a raster effect
/// or without, and the first time a preview is made.
#[test]
fn an_image_missing_from_the_document_is_named_where_it_prints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let board = s.doc().unwrap().doc.artboards[0].rect;
    let id = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, id, board.x0 + 20.0, board.y0 + 20.0);
    let state = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut state.doc);
    let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node(id).map(|n| &n.kind) else { panic!("{id:?} is not an image") };
    let key = im.key.clone();
    doc.images.remove(&key).unwrap();
    state.revision += 1;
    for job in &print_jobs() {
        assert_eq!(preview_and_print_notes(&mut s, job, &json!({})), [1, 1], "{job}");
        let (preview, _) = cmd::print::preview_with_art(&s, job, &mut cmd::print::PreviewArtCache::default()).unwrap();
        assert_eq!(undecoded_notes(&preview), 1, "{job} first cached preview");
    }
    let [live, ..] = print_jobs();
    for (discard, notes) in [(false, 0), (true, 1)] {
        let state = s.doc_mut().unwrap();
        let doc = std::sync::Arc::make_mut(&mut state.doc);
        doc.setup.discard_white_overprint = discard;
        {
            let mut extras = doc.node_mut(id).unwrap().extras_mut();
            extras.colorize = Some(Box::new(Paint::solid(Color::rgb8(255, 255, 255))));
            extras.colorize_overprint = true;
        }
        state.revision += 1;
        assert_eq!(preview_and_print_notes(&mut s, &live, &json!({})), [notes; 2]);
    }
    let r = s.execute("shape.rectangle", &json!({"x": board.x0 + 50.0, "y": board.y0 + 20.0, "width": 20, "height": 20})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [id.0, r["id"]]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [group], "params": {"radius": 2}})).unwrap();
    for job in print_jobs() {
        assert_eq!(preview_and_print_notes(&mut s, &job, &json!({})), [1, 1], "{job} with a raster effect");
    }
}

/// A raster effect draws a damaged image into an image of its own before the job is composed. The
/// note still comes once, and only for the artboard that shows it.
#[test]
fn a_damaged_image_under_a_raster_effect_is_named_where_it_prints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let cut = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, cut, boards[1].x0 + 20.0, boards[1].y0 + 20.0);
    s.execute("shape.rectangle", &json!({"x": boards[0].x0 + 10.0, "y": boards[0].y0 + 10.0, "width": 20, "height": 20})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": boards[1].x0 + 50.0, "y": boards[1].y0 + 20.0, "width": 20, "height": 20})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [cut.0, r["id"]]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [group], "params": {"radius": 2}})).unwrap();
    for job in print_jobs() {
        for (range, notes) in [("1", 0), ("2", 1)] {
            let settings = json!({"artboards": "range", "range": range});
            assert_eq!(preview_and_print_notes(&mut s, &job, &settings), [notes; 2], "{job} artboards {range}");
        }
    }
}

/// How many times `file.print` notes an undecoded image in a live PDF of artboard `range`.
fn live_print_notes(s: &mut Session, range: &str) -> usize {
    let p = json!({"format": "pdf", "settings": {"artboards": "range", "range": range}});
    undecoded_notes(&s.execute("file.print", &p).unwrap())
}

/// A raster effect leaves out an image that there is no memory to decode while it draws. A print
/// of the artboard that shows it notes that once, a print of another raster effect doesn't, and
/// neither does a print made once there is memory.
#[test]
fn an_image_a_raster_effect_had_no_room_to_decode_is_named_where_it_prints() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let id = crate::tests_menucmds::place_undecodable_png_sized(&mut s, 16, 8);
    move_to(&mut s, id, boards[1].x0 + 20.0, boards[1].y0 + 20.0);
    let other = s.execute("shape.rectangle", &json!({"x": boards[0].x0 + 30.0, "y": boards[0].y0 + 30.0, "width": 20, "height": 20})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [other["id"]], "params": {"radius": 2}})).unwrap();
    let r = s.execute("shape.rectangle", &json!({"x": boards[1].x0 + 50.0, "y": boards[1].y0 + 20.0, "width": 20, "height": 20})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [id.0, r["id"]]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [group], "params": {"radius": 2}})).unwrap();
    // An image that can be decoded and that nothing has decoded yet.
    let mut png = vec![];
    image::RgbImage::from_pixel(16, 8, image::Rgb([37, 118, 201])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let blob = vectorcraft_doc::ImageBlob::new("image/png", png);
    let key = blob.content_key();
    let state = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut state.doc);
    doc.images.insert(key.clone(), blob);
    let Some(vectorcraft_doc::NodeKind::Image(im)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("{id:?} is not an image") };
    im.key = key;
    state.revision += 1;
    for (range, notes) in [("1", 0), ("2", 1)] {
        assert_eq!(vectorcraft_render::with_decode_room(0, || live_print_notes(&mut s, range)), notes, "artboards {range} without room");
    }
    for range in ["1", "2"] {
        assert_eq!(live_print_notes(&mut s, range), 0, "artboards {range} with room");
    }
}

/// Rasterize makes an image that a Transform after it moves, and the group's blur draws that
/// image. The document holds no image to name when there is no memory to decode it, and a print of
/// the group still notes that one is missing, while a print of another raster effect doesn't.
#[test]
fn an_image_one_raster_effect_makes_for_another_is_named_when_there_is_no_room_to_decode_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let other = s.execute("shape.rectangle", &json!({"x": boards[0].x0 + 30.0, "y": boards[0].y0 + 30.0, "width": 20, "height": 20})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [other["id"]], "params": {"radius": 2}})).unwrap();
    let art = json!({"x": boards[1].x0 + 20.0, "y": boards[1].y0 + 20.0, "width": 23, "height": 17});
    let made = s.execute("shape.rectangle", &art).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [made], "color": "#2b7f63"})).unwrap();
    for (effect, params) in [("rasterize", json!({})), ("distort.transform", json!({"moveH": 9}))] {
        s.execute("effect.apply", &json!({"effect": effect, "ids": [made], "params": params, "item": null})).unwrap();
    }
    let r = s.execute("shape.rectangle", &json!({"x": boards[1].x0 + 60.0, "y": boards[1].y0 + 20.0, "width": 20, "height": 20})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [made, r["id"]]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [group], "params": {"radius": 2}})).unwrap();
    for (range, notes) in [("1", 0), ("2", 1)] {
        assert_eq!(vectorcraft_render::with_decode_room(0, || live_print_notes(&mut s, range)), notes, "artboards {range} without room");
    }
    assert_eq!(live_print_notes(&mut s, "2"), 0, "with room");
}

/// A Transform group's copies contain a blur that draws a staged image. If there is no room to
/// decode the image, only a print of the Transform group's artboard notes the loss.
#[test]
fn a_transform_group_is_named_where_it_prints_when_there_is_no_room_to_decode_a_staged_image() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80, "artboards": 2})).unwrap();
    let boards: Vec<_> = s.doc().unwrap().doc.artboards.iter().map(|a| a.rect).collect();
    let other = s.execute("shape.rectangle", &json!({"x": boards[0].x0 + 30.0, "y": boards[0].y0 + 30.0, "width": 20, "height": 20})).unwrap();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [other["id"]], "params": {"radius": 2}})).unwrap();
    let art = json!({"x": boards[1].x0 + 20.0, "y": boards[1].y0 + 20.0, "width": 23, "height": 17});
    let made = s.execute("shape.rectangle", &art).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [made], "color": "#4d8cbe"})).unwrap();
    for (effect, params) in [("rasterize", json!({})), ("distort.transform", json!({"moveH": 9}))] {
        s.execute("effect.apply", &json!({"effect": effect, "ids": [made], "params": params, "item": null})).unwrap();
    }
    let group = s.execute("object.group", &json!({"ids": [made]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [group], "params": {"radius": 2}})).unwrap();
    let outer = s.execute("object.group", &json!({"ids": [group]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "distort.transform", "ids": [outer], "params": {"moveH": 5, "copies": 1}})).unwrap();
    for (range, notes) in [("1", 0), ("2", 1)] {
        assert_eq!(vectorcraft_render::with_decode_room(0, || live_print_notes(&mut s, range)), notes, "artboards {range} without room");
    }
}

/// The blur of a type frame draws the pattern that fills the frame. If there is no room to decode
/// the image in the pattern, the print notes the loss. The type itself has no raster effect.
#[test]
fn an_image_in_the_pattern_of_a_blurred_type_frame_is_named_when_there_is_no_room_to_decode_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let mut png = vec![];
    image::RgbImage::from_pixel(18, 11, image::Rgb([142, 63, 29])).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let r = s.execute("text.create", &json!({"x": 20, "y": 20, "text": "Ab", "area": {"width": 50, "height": 40}})).unwrap();
    let frame = NodeId(r["id"].as_u64().unwrap());
    s.edit("Paint the type frame", |d, _| {
        // Nothing has decoded the image yet.
        let blob = vectorcraft_doc::ImageBlob::new("image/png", png);
        let key = blob.content_key();
        d.images.insert(key.clone(), blob);
        let im = vectorcraft_doc::ImageObject {
            key,
            width: 18,
            height: 11,
            xf: Default::default(),
            link: None,
            placement: Default::default(),
            pixels: None,
        };
        let art = vectorcraft_doc::Node::new(d.alloc_id(), vectorcraft_doc::NodeKind::Image(Box::new(im)));
        d.patterns.push(vectorcraft_doc::pattern::PatternDef::new("Tile", vec![std::sync::Arc::new(art)]));
        let Some(vectorcraft_doc::NodeKind::Text(t)) = d.node_mut(frame).map(|n| &mut n.kind) else { panic!("not type") };
        let mut paint = vectorcraft_doc::Appearance::basic(vectorcraft_doc::pattern::pattern_paint("Tile"), vectorcraft_color::Paint::None, 0.0);
        paint.effects.push(vectorcraft_doc::Effect { id: "blur.gaussian".into(), params: json!({"radius": 2}), visible: true });
        t.type_path_paint = Some(Box::new(paint));
        Ok(())
    })
    .unwrap();
    assert_eq!(vectorcraft_render::with_decode_room(0, || live_print_notes(&mut s, "1")), 1, "without room");
    assert_eq!(live_print_notes(&mut s, "1"), 0, "with room");
}

/// A staged image that a later effect cannot decode counts even when the document already stores
/// the same pixels without showing them anywhere.
#[test]
fn a_staged_image_with_unused_matching_content_is_named_when_there_is_no_room_to_decode_it() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 100, "height": 80})).unwrap();
    let made = s.execute("shape.rectangle", &json!({"x": 10, "y": 20, "width": 24, "height": 18})).unwrap()["id"].clone();
    s.execute("paint.setFill", &json!({"ids": [made], "color": "#783d91"})).unwrap();
    for (effect, params) in [("rasterize", json!({})), ("distort.transform", json!({"moveH": 9}))] {
        s.execute("effect.apply", &json!({"effect": effect, "ids": [made], "params": params, "item": null})).unwrap();
    }
    // Flatten just the staged effect to obtain its encoded image before the blur draws it.
    let flat = crate::cmd::rasterfx::flatten_raster_effects(&s.doc().unwrap().doc).unwrap();
    assert_eq!(flat.images.len(), 1);
    let blob = flat.images.values().next().unwrap().clone();
    let r = s.execute("shape.rectangle", &json!({"x": 60, "y": 20, "width": 20, "height": 20})).unwrap();
    let group = s.execute("object.group", &json!({"ids": [made, r["id"]]})).unwrap()["id"].clone();
    s.execute("effect.apply", &json!({"effect": "blur.gaussian", "ids": [group], "params": {"radius": 2}})).unwrap();
    let state = s.doc_mut().unwrap();
    let doc = std::sync::Arc::make_mut(&mut state.doc);
    doc.images.insert(blob.content_key(), blob);
    state.revision += 1;
    assert_eq!(vectorcraft_render::with_decode_room(0, || live_print_notes(&mut s, "1")), 1);
}
