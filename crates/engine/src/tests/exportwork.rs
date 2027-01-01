//! What an export does to find its warnings: it lays out each type object once for the drawing and the
//! warnings, and measures only objects that can hold type.

use serde_json::{Value, json};
use vectorcraft_text::test_fonts::layouts_on_this_thread;

use crate::cmd::fonts::MEASURED;
use crate::*;

/// The formats whose exports draw type, with the options that they are exported with here.
fn formats() -> [(&'static str, Value); 5] {
    [
        ("pdf", json!({"format": "pdf"})),
        (LIVE_SVG, json!({"format": "svg"})),
        ("svg with outlines", json!({"format": "svg", "outlineText": true})),
        ("png", json!({"format": "png"})),
        ("eps", json!({"format": "eps"})),
    ]
}

/// The one of [`formats`] that keeps type as text and names its fonts.
const LIVE_SVG: &str = "svg";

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

/// An SVG places the characters of new area type from the layout that it draws, as if the type had no
/// Mojikumi. Type with characters that Mojikumi spaces, or that are turned, stretched or set apart
/// from the start of the line, is also laid out as an SVG reader sets it.
#[test]
fn an_svg_lays_out_area_type_again_only_where_a_reader_sets_it_differently() {
    let _steady = vectorcraft_text::test_fonts::steady_fonts(vectorcraft_text::FontDb::global());
    let export = |text: &str, mojikumi: &str, first: Value| {
        let mut s = session();
        let area = json!({"x": 20, "y": 20, "text": text.repeat(8), "size": 12, "area": {"width": 260, "height": 170}});
        let id = s.execute("text.create", &area).unwrap()["id"].clone();
        s.execute("text.setFormat", &json!({"id": id, "mojikumi": mojikumi})).unwrap();
        if !first.is_null() {
            let mut style = first;
            (style["id"], style["start"], style["end"]) = (id, json!(0), json!(1));
            s.execute("text.setRangeStyle", &style).unwrap();
        }
        let before = layouts_on_this_thread();
        let out = s.execute("document.export", &json!({"format": "svg"})).unwrap();
        (out["dataBase64"].as_str().unwrap().to_string(), layouts_on_this_thread() - before)
    };
    let latin = "boats on the water ";
    let (with, layouts) = export(latin, "lineEndHalf", Value::Null);
    assert_eq!(layouts, 1);
    let (without, _) = export(latin, "none", Value::Null);
    assert_eq!(with, without);
    assert_eq!(export("雅A楽 ", "lineEndHalf", Value::Null).1, 2);
    // The style of the first character. A stretched one is measured with and without the kerning of the font.
    for (first, layouts) in [(json!({"rotation": 10}), 2), (json!({"kerningBefore": 100}), 2), (json!({"hScale": 150}), 3)] {
        assert_eq!(export(latin, "lineEndHalf", first.clone()).1, layouts, "{first}");
    }
}

/// The warnings about the fonts and the text that does not fit come from the layouts that the drawing uses.
/// An SVG that keeps the type as text names its font, so the export draws nothing in another font.
#[test]
fn the_warnings_of_type_laid_out_once_are_complete() {
    for (format, options) in formats() {
        let mut s = session();
        let area = json!({"width": 60, "height": 40});
        let text = json!({"x": 20, "y": 20, "text": "boats ".repeat(80), "font": "Nonexistent Sans Probe", "size": 12, "area": area});
        let id = vectorcraft_doc::NodeId(s.execute("text.create", &text).unwrap()["id"].as_u64().unwrap());
        let found = warnings(&mut s, &options);
        let substituted = usize::from(format != LIVE_SVG);
        assert_eq!(found.iter().filter(|w| w.contains("Nonexistent Sans Probe")).count(), substituted, "{format}: {found:?}");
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

/// A group, clip group or live object of paths holds no type, so its effects do not run again to measure it.
/// One with type in it is measured at most once for the warnings about fonts and once for the other ones.
#[test]
fn a_png_export_measures_no_group_or_live_object_of_paths() {
    let png = json!({"format": "png"});
    let makers = [
        ("object.group", json!({})),
        ("object.clippingMask.make", json!({})),
        ("object.envelope.makeWithWarp", json!({"style": "arc", "bend": 30})),
        ("object.blend.make", json!({})),
    ];
    for (command, params) in makers {
        for with_type in [false, true] {
            let mut s = session();
            let back = if with_type {
                let text = json!({"x": 20, "y": 30, "text": "Type", "font": "Nonexistent Sans Probe", "size": 12});
                s.execute("text.create", &text).unwrap()["id"].clone()
            } else {
                square(&mut s, 20.0)
            };
            let front = square(&mut s, 25.0);
            let mut params = params.clone();
            params["ids"] = json!([back, front]);
            s.execute(command, &params).unwrap();
            s.execute("effect.apply", &json!({"effect": "distort.zigZag", "params": {"size": 3, "ridges": 2}})).unwrap();
            MEASURED.set(0);
            let found = warnings(&mut s, &png);
            let (measured, most) = (MEASURED.get(), if with_type { 2 } else { 0 });
            assert!(measured <= most, "{command}, with type: {with_type}, measured {measured} times");
            assert_eq!(found.iter().any(|w| w.contains("Nonexistent Sans Probe")), with_type, "{command}: {found:?}");
        }
    }
}
