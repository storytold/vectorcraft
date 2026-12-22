//! #3784: File Handling › Warn When Type Runs Over an Artboard's Edge. Off by default; on, the exports that crop to
//! their artboards name the type cut off at an edge, measured as it is drawn.

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_engine::Session;

const LONG: &str = "This line is much too long for a 300 pt wide artboard";

/// A 300 × 200 pt document, with the warning turned on or off.
fn session(on: bool) -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    warn(&mut s, on);
    s
}

fn warn(s: &mut Session, on: bool) {
    s.execute("prefs.set", &json!({"key": "warnTypeOverArtboardEdge", "value": on})).unwrap();
}

/// Point type at (x, y) in 24 pt.
fn point(s: &mut Session, x: f64, y: f64, text: &str) -> NodeId {
    NodeId(s.execute("text.create", &json!({"x": x, "y": y, "text": text, "size": 24})).unwrap()["id"].as_u64().unwrap())
}

/// The bounds of the glyphs of type `id`.
fn glyphs(s: &Session, id: NodeId) -> craft_geom::Rect {
    let n = s.doc().unwrap().doc.node(id).unwrap();
    vectorcraft_render::effects::outline_text(n).and_then(|o| o.geometric_bounds()).unwrap()
}

/// The warnings of `document.export {format, …options}` about type over an artboard's edge.
fn edge_warnings(s: &mut Session, format: &str, options: &Value) -> Vec<String> {
    let mut p = json!({ "format": format });
    if let (Some(p), Some(o)) = (p.as_object_mut(), options.as_object()) {
        p.extend(o.clone());
    }
    let v = s.execute("document.export", &p).unwrap();
    v["warnings"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(Value::as_str)
        .filter(|w| w.contains("text object") && w.contains("edge"))
        .map(str::to_string)
        .collect()
}

/// The exports that crop to the artboards, with the options that pick the first one.
fn cropping() -> [(&'static str, Value); 9] {
    [
        ("pdf", json!({})),
        ("png", json!({})),
        ("jpg", json!({})),
        ("tiff", json!({})),
        ("emf", json!({})),
        ("hpgl", json!({})),
        ("svg", json!({"range": "1"})),
        ("eps", json!({"useArtboards": true, "range": "1"})),
        ("pdf", json!({"range": "1"})),
    ]
}

fn one(id: NodeId) -> String {
    format!("1 text object runs over the edge of its artboard: the part past the edge isn't drawn in the export (id {})", id.0)
}

/// Off by default, no export warns; turned on, every export that crops does; off again, none does. A WMF writes
/// the art past the edge whole and never warns.
#[test]
fn the_warning_is_off_by_default_and_follows_the_preference() {
    assert!(!Session::new().prefs.warn_type_over_artboard_edge, "off by default");
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 200})).unwrap();
    let id = point(&mut s, 20.0, 100.0, LONG);
    for on in [false, true, false] {
        warn(&mut s, on);
        for (format, options) in cropping() {
            let expected = if on { vec![one(id)] } else { vec![] };
            assert_eq!(edge_warnings(&mut s, format, &options), expected, "{on}: {format} {options}");
        }
        assert_eq!(edge_warnings(&mut s, "wmf", &json!({})), Vec::<String>::new(), "{on}: wmf");
    }
}

/// A PDF with printer's marks clips the art at the bleed box, short of the marks: type cut off there runs over
/// the page's edge, though the sheet holds it.
#[test]
fn a_pdf_with_printers_marks_judges_type_by_its_bleed_box() {
    let mut s = session(true);
    let id = point(&mut s, 100.0, 100.0, "W");
    // The glyph's right side 3 pt past the right edge.
    let dx = 303.0 - glyphs(&s, id).x1;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    assert!(glyphs(&s, id).x0 < 300.0, "the glyph runs over the edge: {:?}", glyphs(&s, id));
    let marks = json!({"marks": {"trim": true, "registration": true}});
    assert_eq!(edge_warnings(&mut s, "pdf", &marks), [one(id)], "no bleed: cut at the artboard");
    let mut bled = marks.clone();
    bled["bleed"] = json!({"useDocument": false, "top": 0, "bottom": 0, "left": 0, "right": 2});
    assert_eq!(edge_warnings(&mut s, "pdf", &bled), [one(id)], "cut at the bleed, 2 pt out");
    bled["bleed"]["right"] = json!(6);
    assert_eq!(edge_warnings(&mut s, "pdf", &bled), Vec::<String>::new(), "the bleed holds it");
}

/// Type that its own Transform effect draws elsewhere is judged where it is drawn: scaled up from inside the
/// artboard over its edge, it is named.
#[test]
fn type_scaled_by_its_own_effect_is_judged_where_it_is_drawn() {
    let mut s = session(true);
    let id = point(&mut s, 100.0, 100.0, "Fits");
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), Vec::<String>::new());
    let scale = json!({"effect": "distort.transform", "params": {"scaleH": 800, "scaleV": 800}, "ids": [id.0], "item": null});
    s.execute("effect.apply", &scale).unwrap();
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, &options), [one(id)], "{format} {options}");
    }
}

/// The stroke of one run paints round that run's letters only: a wide stroke on the letters far from the edge
/// leaves the unstroked ones near it inside, and the same stroke on those near the edge takes them over it.
#[test]
fn each_runs_stroke_is_measured_on_that_run_alone() {
    let mut s = session(true);
    let id = point(&mut s, 100.0, 100.0, "HH      HH");
    // The first letter 3 pt inside the left edge.
    let dx = 3.0 - glyphs(&s, id).x0;
    s.execute("object.move", &json!({"ids": [id.0], "dx": dx, "dy": 0})).unwrap();
    let stroke = |s: &mut Session, start: usize, end: usize| {
        let style = json!({"id": id.0, "start": start, "end": end, "stroke": "#000000", "strokeWidth": 20, "strokeOptions": {"join": "round"}});
        s.execute("text.setRangeStyle", &style).unwrap();
    };
    stroke(&mut s, 8, 10);
    let ink = glyphs(&s, id);
    assert!(ink.x0 > 0.0 && ink.x1 + 10.0 < 300.0, "{ink:?}");
    for (format, options) in cropping() {
        assert_eq!(edge_warnings(&mut s, format, &options), Vec::<String>::new(), "{format} {options}");
    }
    stroke(&mut s, 0, 2);
    assert_eq!(edge_warnings(&mut s, "pdf", &json!({})), [one(id)]);
}
