//! What an export does to find its warnings: it lays out each type object once for the drawing and the
//! warnings, and measures only objects that can hold type.

use serde_json::{Value, json};
use vectorcraft_text::test_fonts::layouts_on_this_thread;

use crate::cmd::fonts::MEASURED;
use crate::*;

/// The formats whose exports draw type, with the options that they are exported with here.
fn formats() -> [(&'static str, Value); 4] {
    [("pdf", json!({"format": "pdf"})), ("svg", json!({"format": "svg"})), ("png", json!({"format": "png"})), ("eps", json!({"format": "eps"}))]
}

fn session() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    s
}

fn square(s: &mut Session, x: f64) -> Value {
    s.execute("shape.rectangle", &json!({"x": x, "y": 20, "width": 10, "height": 10})).unwrap()["id"].clone()
}

/// The warnings of a `document.export` with `options`.
fn warnings(s: &mut Session, options: &Value) -> Vec<String> {
    let out = s.execute("document.export", options).unwrap();
    out["warnings"].as_array().unwrap().iter().filter_map(Value::as_str).map(str::to_string).collect()
}

#[test]
fn an_export_lays_out_each_type_object_once() {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    for (format, options) in formats() {
        let mut s = session();
        for y in [20, 110] {
            let text = json!({"x": 20, "y": y, "text": "boats on the water ".repeat(8), "size": 12, "area": {"width": 260, "height": 70}});
            s.execute("text.create", &text).unwrap();
        }
        let before = layouts_on_this_thread();
        s.execute("document.export", &options).unwrap();
        assert_eq!(layouts_on_this_thread() - before, 2, "{format}");
    }
}

/// The warnings about the fonts and the text that does not fit come from the layouts that the drawing uses.
#[test]
fn the_warnings_of_type_laid_out_once_are_complete() {
    for (format, options) in formats() {
        let mut s = session();
        let area = json!({"width": 60, "height": 40});
        let text = json!({"x": 20, "y": 20, "text": "boats ".repeat(80), "font": "Nonexistent Sans Probe", "size": 12, "area": area});
        let id = vectorcraft_doc::NodeId(s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap());
        let found = warnings(&mut s, &options);
        assert_eq!(found.iter().filter(|w| w.contains("Nonexistent Sans Probe")).count(), 1, "{format}: {found:?}");
        assert!(found.contains(&crate::cmd::typecmd::export_overflow_warning(&[id]).unwrap()), "{format}: {found:?}");
    }
}

/// Paths are not measured to find type in them. Type is, and so is a path with a brush, whose art can
/// hold type.
#[test]
fn a_png_export_measures_only_objects_that_can_hold_type() {
    let png = json!({"format": "png"});
    let mut s = session();
    let dot = square(&mut s, 0.0);
    s.execute("brush.new", &json!({"type": "scatter", "name": "Dots", "ids": [dot]})).unwrap();
    s.execute("edit.clear", &json!({"ids": [dot]})).unwrap();
    let shapes: Vec<Value> = (0..12).map(|i| square(&mut s, 20.0 + 15.0 * f64::from(i))).collect();
    MEASURED.set(0);
    warnings(&mut s, &png);
    assert_eq!(MEASURED.get(), 0, "paths alone");
    s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Type", "size": 12})).unwrap();
    warnings(&mut s, &png);
    let with_type = MEASURED.replace(0);
    assert!((1..12).contains(&with_type), "one type object among 12 paths: {with_type}");
    s.execute("brush.apply", &json!({"name": "Dots", "ids": [shapes[0]]})).unwrap();
    warnings(&mut s, &png);
    let with_brush = MEASURED.get();
    assert!((with_type + 1..12).contains(&with_brush), "a brushed path as well: {with_brush}");
}
