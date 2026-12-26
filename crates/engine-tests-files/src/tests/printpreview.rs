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

/// An effect on one brushed stroke can move its copies anywhere, but the copies of another stroke are
/// still named only on a page that shows one.
#[test]
fn an_effect_on_one_brushed_stroke_keeps_the_page_check_of_another() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    scatter_of_type(&mut s, "First", "Nonexistent Sans Probe");
    scatter_of_type(&mut s, "Second", "Nonexistent Serif Probe");
    let id = brushed_rectangle(&mut s, "First");
    s.edit("Add a stroke with an effect", |d, _| {
        let paint = &mut d.node_mut(id).unwrap().appearance;
        let mut second = paint.stroke().unwrap().clone();
        second.brush = Some("Second".into());
        let params = json!({"moveH": 5});
        second.effects.push(vectorcraft_doc::Effect { id: "distort.transform".into(), params, visible: true });
        paint.items.push(vectorcraft_doc::AppearanceItem::Stroke(second));
        Ok(())
    })
    .unwrap();
    // The page is inside the rectangle, away from the copies along its edges.
    s.execute("artboard.setProps", &json!({"index": 0, "x": 135, "y": 85, "width": 10, "height": 10})).unwrap();
    let warnings = preview_fallback(&mut s, json!({}));
    assert_eq!(warnings.len(), 1, "{warnings:?}");
    assert!(warnings[0].contains("Nonexistent Serif Probe") && !warnings[0].contains("Nonexistent Sans Probe"), "{}", warnings[0]);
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
    vectorcraft_render::each_brushed_stroke(&brushes, d, n, &mut |_, _, _| sets += 1);
    assert_eq!(sets, 1);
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
    // PostScript flattens the image, which is see-through, before the plates are made.
    let magenta = json!({"output": {"mode": "separations", "inks": inks}});
    assert_eq!(preview_and_print_notes(&mut s, &postscript, &magenta), [1, 1], "PostScript");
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
