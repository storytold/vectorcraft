//! `SpotColor`, `GradientColor` and `PatternColor` in the script object model on type and as a
//! document's default fill and stroke, and the paint objects of `text.setRangeStyle` and
//! `appearance.setNewArt` they run.

use craft_geom::{Affine, Point};
use serde_json::{Value, json};
use vectorcraft_color::{Color, Freeform, FreeformPoint, GradientKind, Paint};
use vectorcraft_doc::{TextObject, TextRun};

use crate::*;

/// Where the script's document origin, the bottom of the 300 pt tall page, puts a pattern given
/// `matrix` as a script gives it: scaled by 2 and moved by (5, 7) with Y up.
const PLACED: [f64; 6] = [2.0, 0.0, 0.0, 2.0, 5.0, -307.0];
/// A script's `c`, a `PatternColor` of Dots placed at [`PLACED`].
const DOTS: &str = "c = new PatternColor(); c.pattern = d.patterns.getByName('Dots'); c.matrix.mValueA = 2; c.matrix.mValueD = 2;\
                    c.matrix.mValueTX = 5; c.matrix.mValueTY = 7;";
const INK: &str = "c = new SpotColor(); c.spot = d.spots.getByName('Ink'); c.tint = 40;";
const DAWN: &str = "c = new GradientColor(); c.gradient = d.gradients.getByName('Dawn');";

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

/// A 400 × 300 pt document with the spot Ink, the gradient Dawn, the pattern Dots and no art.
fn doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    add_resources(&mut s);
    s
}

fn add_resources(s: &mut Session) {
    let tile = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap()["id"].clone();
    s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Dots", "width": 20, "height": 20, "edit": false})).unwrap();
    s.execute("select.set", &json!({"ids": [tile]})).unwrap();
    s.execute("edit.clear", &json!({})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#2a6fb0", "spot": true})).unwrap();
    let stops = json!([{"offset": 0, "color": "#ff8800"}, {"offset": 1, "color": "#220044"}]);
    s.execute("swatch.new", &json!({"name": "Dawn", "gradient": {"kind": "linear", "stops": stops}})).unwrap();
}

/// [`doc`] with point type holding `text`.
fn doc_with(text: &str) -> (Session, NodeId) {
    let mut s = doc();
    let id = s.execute("text.create", &json!({"x": 20, "y": 100, "text": text, "size": 12})).unwrap()["id"].as_u64().unwrap();
    s.execute("select.none", &json!({})).unwrap();
    (s, NodeId(id))
}

/// [`doc`] with a story of two area frames, whose text starts in the first and runs on in the second.
fn threaded() -> (Session, [NodeId; 2]) {
    let mut s = doc();
    let mut area = |x: f64, width: f64, height: f64, text: &str| {
        let params = json!({"x": x, "y": 10, "text": text, "size": 12, "area": {"width": width, "height": height}});
        s.execute("text.create", &params).unwrap()["id"].as_u64().unwrap()
    };
    let ids = [area(10.0, 90.0, 18.0, "one two three four five six seven eight"), area(150.0, 200.0, 200.0, "")];
    s.execute("select.set", &json!({"ids": ids})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("select.none", &json!({})).unwrap();
    (s, ids.map(NodeId))
}

fn type_of(s: &Session, id: NodeId) -> TextObject {
    match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

fn runs(s: &Session, id: NodeId) -> Vec<TextRun> {
    type_of(s, id).runs
}

fn side(run: &TextRun, fill: bool) -> &Paint {
    if fill { &run.style.fill } else { &run.style.stroke }
}

fn is_ink(p: &Paint, at: f32) -> bool {
    matches!(p, Paint::Solid { swatch: Some(n), tint, .. } if n == "Ink" && (tint - at).abs() < 1e-6)
}

fn is_dawn(p: &Paint) -> bool {
    matches!(p, Paint::Gradient(g) if g.swatch.as_deref() == Some("Dawn") && g.gradient.stops.len() == 2)
}

/// Whether `p` is the pattern Dots which `space` puts at `at` on the page.
fn dots_at(p: &Paint, space: Affine, at: [f64; 6]) -> bool {
    let Paint::Pattern { pattern, xf } = p else { return false };
    let on_page = (space * *xf).as_coeffs();
    let slack = at.iter().fold(1e-6_f64, |m, v| m.max(v.abs() * 1e-11));
    pattern == "Dots" && on_page.iter().zip(&at).filter(|(a, b)| (*a - *b).abs() < slack).count() == 6
}

/// Each class put on a word, a character's attributes, a paragraph and the whole text of a frame
/// paints those characters alone, in one undo step, and reads back with its own resource.
#[test]
fn text_takes_and_gives_spot_gradient_and_pattern_colors() {
    let parts = [("t.words[1]", "bb"), ("t.characters[0].characterAttributes", "a"), ("t.paragraphs[1]", "cc"), ("t", "aa bb\ncc")];
    for (member, fill) in [("fillColor", true), ("strokeColor", false)] {
        for (range, painted) in parts {
            for (color, names) in [
                (INK, json!(["SpotColor", "Spot", "Ink"])),
                (DAWN, json!(["GradientColor", "Gradient", "Dawn"])),
                (DOTS, json!(["PatternColor", "Pattern", "Dots"])),
            ] {
                let (mut s, id) = doc_with("aa bb\ncc");
                let steps = undo_steps(&s);
                let out = log(
                    &mut s,
                    &format!(
                        "var d = app.activeDocument, t = d.textFrames[0].textRange, r = {range}, c; {color} r.{member} = c;\
                         var g = r.{member}, k = g.spot || g.gradient || g.pattern; vc.log([g.typename, k.typename, k.name]);"
                    ),
                );
                assert_eq!(out, vec![names.clone()], "{range}.{member}");
                assert_eq!(undo_steps(&s), steps + 1, "{range}.{member}: {names} is one undo step");
                let t = type_of(&s, id);
                let has = |r: &&TextRun| match names[0].as_str() {
                    Some("SpotColor") => is_ink(side(r, fill), 0.4),
                    Some("GradientColor") => is_dawn(side(r, fill)),
                    _ => dots_at(side(r, fill), t.xf, PLACED),
                };
                let found: String = t.runs.iter().filter(has).map(|r| r.text.as_str()).collect();
                assert_eq!(found, painted, "{range}.{member}: {names}");
                if !fill {
                    let weights: Vec<f64> = t.runs.iter().filter(has).map(|r| r.style.stroke_width).collect();
                    assert_eq!(weights.first(), Some(&1.0), "{range}: a stroke on type without a weight gets 1 pt");
                }
                // The color the range has changes nothing, read from it or made again.
                let again = format!("var d = app.activeDocument, t = d.textFrames[0].textRange, r = {range}, c; r.{member} = r.{member};");
                log(&mut s, &format!("{again} {color} r.{member} = c;"));
                assert_eq!(undo_steps(&s), steps + 1, "{range}.{member}: no step for the {names} it has");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(runs(&s, id).len(), 1, "{range}.{member}: one Undo takes the {names} away");
            }
        }
    }
}

/// The tint, and a pattern's matrix on type that has been moved, turned and scaled, read back as
/// they were given, and assigning them back records no step.
#[test]
fn a_color_read_from_text_keeps_its_tint_and_placement() {
    let (mut s, id) = doc_with("abc");
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 13.7, "dy": -4.3})).unwrap();
    s.execute("object.rotate", &json!({"angle": 33})).unwrap();
    s.execute("object.scale", &json!({"sx": 170, "sy": 60})).unwrap();
    assert_ne!(type_of(&s, id).xf.as_coeffs()[1], 0.0, "the type is turned");
    let out = log(
        &mut s,
        &format!(
            "var d = app.activeDocument, r = d.textFrames[0].textRange, c; {INK} r.fillColor = c; {DOTS} r.strokeColor = c;\
             var m = r.strokeColor.matrix; vc.log([r.fillColor.tint, m.mValueA, m.mValueB, m.mValueC, m.mValueD, m.mValueTX, m.mValueTY]);"
        ),
    );
    let got: Vec<f64> = out[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect();
    let want = [40.0, 2.0, 0.0, 0.0, 2.0, 5.0, 7.0];
    assert_eq!(got.len(), want.len());
    assert!(got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-6), "{got:?}");
    let t = type_of(&s, id);
    assert!(dots_at(&t.runs[0].style.stroke, t.xf, PLACED), "{:?}", t.runs[0].style.stroke);
    let steps = undo_steps(&s);
    let again = "var d = app.activeDocument, r = d.textFrames[0].textRange, c; r.strokeColor = r.strokeColor; r.fillColor = r.fillColor;";
    log(&mut s, &format!("{again} {DOTS} r.strokeColor = c;"));
    assert_eq!((undo_steps(&s), type_of(&s, id).runs), (steps, t.runs));
}

#[test]
fn text_pattern_placement_keeps_a_quarter_point_shift_far_from_the_origin() {
    let (mut s, id) = doc_with("abc");
    s.execute("document.setup", &json!({"canvas": "infinite"})).unwrap();
    s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
    s.execute("object.move", &json!({"dx": 13.7, "dy": -4.3})).unwrap();
    s.execute("object.rotate", &json!({"angle": 33})).unwrap();
    s.execute("object.scale", &json!({"sx": 170, "sy": 60})).unwrap();

    let setup = "var d = app.activeDocument, r = d.textFrames[0].textRange, c = new PatternColor();\
                 c.pattern = d.patterns.getByName('Dots'); c.matrix.mValueTX = 500000000;";
    let steps = undo_steps(&s);
    log(&mut s, &format!("{setup} r.fillColor = c;"));
    let t = type_of(&s, id);
    assert!(dots_at(&t.runs[0].style.fill, t.xf, [1.0, 0.0, 0.0, 1.0, 500_000_000.0, 0.0]));
    assert_eq!(undo_steps(&s), steps + 1);

    log(&mut s, &format!("{setup} r.fillColor = c; r.fillColor = r.fillColor;"));
    assert_eq!((undo_steps(&s), runs(&s, id)), (steps + 1, t.runs));

    log(&mut s, &format!("{setup} c.matrix.mValueTX += 0.25; r.fillColor = c;"));
    let t = type_of(&s, id);
    assert!(dots_at(&t.runs[0].style.fill, t.xf, [1.0, 0.0, 0.0, 1.0, 500_000_000.25, 0.0]));
    assert_eq!(undo_steps(&s), steps + 2);
}

/// A range with more than one paint reads as its first character, and a color its first character
/// has already still goes on the others. A solid color replaces each of the classes.
#[test]
fn a_mixed_range_reads_its_first_character_and_takes_a_color_whole() {
    let (mut s, id) = doc_with("abc");
    let out = log(
        &mut s,
        &format!(
            "var d = app.activeDocument, r = d.textFrames[0].textRange, c; {INK} r.characters[0].fillColor = c; {DAWN} r.characters[1].fillColor = c;\
             vc.log(r.fillColor.typename); {INK} r.fillColor = c; c.tint = 80; r.characters[2].fillColor = c; vc.log(r.characters[2].fillColor.tint);"
        ),
    );
    assert_eq!((&out[0], out[1].as_f64()), (&json!("SpotColor"), Some(80.0)));
    let texts: Vec<(String, bool)> = runs(&s, id).iter().map(|r| (r.text.clone(), is_ink(&r.style.fill, 0.4))).collect();
    assert_eq!(texts, vec![("ab".to_string(), true), ("c".to_string(), false)]);
    log(&mut s, "var c = new RGBColor(); c.red = 255; app.activeDocument.textFrames[0].textRange.fillColor = c;");
    let fills: Vec<Paint> = runs(&s, id).iter().map(|r| r.style.fill.clone()).collect();
    assert_eq!(fills, vec![Paint::solid(Color::rgb(1.0, 0.0, 0.0))]);
}

#[test]
fn a_spot_put_on_a_range_keeps_the_zero_weight_of_a_matching_stroke() {
    let (mut s, id) = doc_with("abc");
    log(
        &mut s,
        &format!(
            "var d = app.activeDocument, c; {INK} var r = d.textFrames[0].textRange, b = r.characters[1]; \
             b.strokeColor = c; b.strokeWeight = 0; r.strokeColor = c;"
        ),
    );
    let after = runs(&s, id);
    let strokes: Vec<(&str, f64, bool)> = after.iter().map(|r| (r.text.as_str(), r.style.stroke_width, is_ink(&r.style.stroke, 0.4))).collect();
    assert_eq!(strokes, vec![("a", 1.0, true), ("b", 0.0, true), ("c", 1.0, true)]);
}

/// Characters that draw a gradient already keep it at the angle it has when the range they are in is
/// given the same gradient.
#[test]
fn a_gradient_put_on_a_range_keeps_the_angle_of_the_characters_that_have_it() {
    let (mut s, id) = doc_with("abcd");
    log(&mut s, &format!("var d = app.activeDocument, c; {DAWN} d.textFrames[0].textRange.characters[1].fillColor = c;"));
    match &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind {
        NodeKind::Text(t) => match &mut t.runs[1].style.fill {
            Paint::Gradient(g) => g.angle = 45.0,
            other => panic!("no gradient: {other:?}"),
        },
        _ => panic!("not text"),
    }
    let steps = undo_steps(&s);
    log(&mut s, &format!("var d = app.activeDocument, c; {DAWN} d.textFrames[0].textRange.fillColor = c;"));
    let drawn: Vec<(String, bool, bool)> = runs(&s, id)
        .iter()
        .map(|r| (r.text.clone(), is_dawn(&r.style.fill), matches!(&r.style.fill, Paint::Gradient(g) if (g.angle - 45.0).abs() < 1e-9)))
        .collect();
    assert_eq!(drawn, vec![("a".to_string(), true, false), ("b".to_string(), true, true), ("cd".to_string(), true, false)]);
    assert_eq!(undo_steps(&s), steps + 1);
}

#[test]
fn range_style_refits_a_gradient_swatch_unless_keep_same_is_true() {
    let (mut s, id) = doc_with("abc");
    let paint = json!({"id": id.0, "stroke": {"swatch": "Dawn"}});
    s.execute("text.setRangeStyle", &paint).unwrap();
    let fitted = runs(&s, id)[0].style.stroke.clone();
    let NodeKind::Text(t) = &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind else { panic!("not text") };
    let Paint::Gradient(g) = &mut t.runs[0].style.stroke else { panic!("no gradient") };
    g.angle += 45.0;
    t.runs[0].style.stroke_width = 0.0;
    let before = runs(&s, id);
    let mut keep = paint.clone();
    keep["keepSame"] = json!(true);
    s.execute("text.setRangeStyle", &keep).unwrap();
    assert_eq!(runs(&s, id), before);
    keep["strokeWidth"] = json!(3);
    s.execute("text.setRangeStyle", &keep).unwrap();
    assert_eq!((&runs(&s, id)[0].style.stroke, runs(&s, id)[0].style.stroke_width), (&before[0].style.stroke, 3.0));
    s.execute("text.setRangeStyle", &paint).unwrap();
    assert_eq!(runs(&s, id)[0].style.stroke, fitted);
}

#[test]
fn range_style_with_keep_same_applies_freeform_geometry_changes() {
    let (mut s, id) = doc_with("abc");
    let mut paint = json!({
        "id": id.0, "keepSame": true, "fill": {"gradient": {"kind": "freeform", "freeform": {
            "points": [{"at": [20, 100], "color": "#ff0000", "spread": 0.5}, {"at": [40, 100], "color": "#0000ff"}],
            "lines": []
        }}}
    });
    s.execute("text.setRangeStyle", &paint).unwrap();
    for (path, value) in [("points/0/at", json!([25, 100])), ("points/0/spread", json!(0.75)), ("lines", json!([[0, 1]]))] {
        let before = runs(&s, id);
        *paint.pointer_mut(&format!("/fill/gradient/freeform/{path}")).unwrap() = value;
        s.execute("text.setRangeStyle", &paint).unwrap();
        assert_ne!(runs(&s, id)[0].style.fill, before[0].style.fill, "{path}");
    }
}

#[test]
fn range_style_with_keep_same_applies_radial_aspect_changes() {
    let (mut s, id) = doc_with("abc");
    let mut paint = json!({"id": id.0, "keepSame": true, "fill": {"gradient": {"kind": "radial", "aspect": 50}}});
    s.execute("text.setRangeStyle", &paint).unwrap();
    let before = runs(&s, id);
    paint["fill"]["gradient"]["aspect"] = json!(75);
    s.execute("text.setRangeStyle", &paint).unwrap();
    assert_ne!(runs(&s, id)[0].style.fill, before[0].style.fill);
}

#[test]
fn range_style_with_keep_same_keeps_a_radial_stroke_at_zero_weight() {
    let (mut s, id) = doc_with("abc");
    let stroke = json!({"gradient": {"kind": "radial", "aspect": 50}});
    s.execute("text.setRangeStyle", &json!({"id": id.0, "stroke": stroke, "strokeWidth": 0})).unwrap();
    let before = runs(&s, id);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "stroke": stroke, "keepSame": true})).unwrap();
    assert_eq!(runs(&s, id), before);
}

#[test]
fn range_style_with_keep_same_keeps_a_freeform_swatch_stroke_at_zero_weight() {
    let (mut s, id) = doc_with("abc");
    let points = json!({"points": [{"at": [20, 100], "color": "#ff0000"}, {"at": [40, 100], "color": "#0000ff"}]});
    let stops = json!([{"offset": 0, "color": "#ffffff"}, {"offset": 1, "color": "#000000"}]);
    let gradient = json!({"kind": "freeform", "freeform": points, "stops": stops});
    s.execute("swatch.new", &json!({"name": "Cloud", "gradient": gradient})).unwrap();
    let mut paint = json!({"id": id.0, "stroke": {"swatch": "Cloud"}});
    s.execute("text.setRangeStyle", &paint).unwrap();
    s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeWidth": 0})).unwrap();
    let (before, steps) = (runs(&s, id), undo_steps(&s));
    assert_eq!(before[0].style.stroke_width, 0.0);
    paint["keepSame"] = json!(true);
    s.execute("text.setRangeStyle", &paint).unwrap();
    assert_eq!((runs(&s, id), undo_steps(&s)), (before, steps));

    let doc = Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Paint::Gradient(swatch) = &doc.swatch("Cloud").unwrap().paint else { panic!("no gradient swatch") };
    let stops = swatch.gradient.stops.clone();
    let NodeKind::Text(t) = &mut doc.node_mut(id).unwrap().kind else { panic!("not text") };
    let Paint::Gradient(g) = &mut t.runs[0].style.stroke else { panic!("no gradient stroke") };
    assert_ne!(g.gradient.stops, stops);
    g.gradient.stops = stops;
    let before = runs(&s, id);
    s.execute("text.setRangeStyle", &paint).unwrap();
    assert_eq!((runs(&s, id), undo_steps(&s)), (before, steps));
}

/// A default already painted with a spot takes the color of another document's spot of that name.
#[test]
fn a_default_takes_the_spot_of_the_document_in_front() {
    let mut s = doc();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    s.execute("swatch.new", &json!({"name": "Ink", "color": "#cc2211", "spot": true})).unwrap();
    log(&mut s, &format!("app.activeDocument = app.documents[1]; var d = app.activeDocument, c; {INK} d.defaultFillColor = c;"));
    let first = s.new_art().fill_paint();
    assert!(is_ink(&first, 0.4), "{first:?}");
    log(&mut s, &format!("app.activeDocument = app.documents[1]; var d = app.activeDocument, c; {INK} d.defaultFillColor = c;"));
    let second = s.new_art().fill_paint();
    assert!(is_ink(&second, 0.4), "{second:?}");
    assert_eq!(Some(&second), s.active().unwrap().doc.tint_paint("Ink", 0.4).as_ref());
    assert_ne!(first, second);
}

/// `new GradientColor()` without a `gradient` is the default gradient, linked to no swatch.
#[test]
fn a_gradient_color_without_a_gradient_gives_text_the_default_one() {
    let (mut s, id) = doc_with("abc");
    let out = log(
        &mut s,
        "var r = app.activeDocument.textFrames[0].textRange; r.fillColor = new GradientColor();\
         vc.log([r.fillColor.typename, r.fillColor.gradient]);",
    );
    assert_eq!(out, vec![json!(["GradientColor", null])]);
    let steps = undo_steps(&s);
    log(&mut s, "app.activeDocument.textFrames[0].textRange.fillColor = new GradientColor();");
    assert_eq!(undo_steps(&s), steps);
    let after = runs(&s, id);
    let Paint::Gradient(g) = &after[0].style.fill else { panic!("no gradient") };
    assert_eq!((g.swatch.as_deref(), g.gradient.kind), (None, GradientKind::Linear));
}

/// The colors of one frame of a threaded story go on the text in that frame, as one undo step.
#[test]
fn a_frame_of_a_threaded_story_takes_the_colors() {
    let (mut s, [first, second]) = threaded();
    let (text, steps) = ([first, second].map(|id| type_of(&s, id).plain_text()), undo_steps(&s));
    assert!(text.iter().filter(|t| !t.is_empty()).count() == 2, "the story fills both frames: {text:?}");
    log(&mut s, &format!("var d = app.activeDocument, r = d.textFrames[0].textRange, c; {DOTS} r.fillColor = c; {INK} r.strokeColor = c;"));
    assert_eq!(undo_steps(&s), steps + 1);
    let t = type_of(&s, second);
    assert_eq!(t.runs.len(), 1);
    assert!(dots_at(&t.runs[0].style.fill, t.xf, PLACED) && is_ink(&t.runs[0].style.stroke, 0.4), "{:?}", t.runs[0].style.fill);
    let others: Vec<TextRun> = runs(&s, first).into_iter().filter(|r| r.style.has_stroke() || !matches!(r.style.fill, Paint::Solid { .. })).collect();
    assert_eq!(others, vec![], "the first frame keeps its paint");
    s.execute("edit.undo", &json!({})).unwrap();
    assert_eq!([first, second].map(|id| type_of(&s, id).plain_text()), text);
    assert_eq!(runs(&s, second).iter().filter(|r| r.style.has_stroke()).count(), 0);
}

#[test]
fn an_empty_range_and_locked_text_keep_their_paint() {
    let (mut s, id) = doc_with("abc");
    let (before, steps) = (runs(&s, id), undo_steps(&s));
    let empty = "var d = app.activeDocument, r = d.textFrames[0].textRange, c; r.length = 0;";
    log(&mut s, &format!("{empty} {INK} r.fillColor = c; {DOTS} r.strokeColor = c;"));
    assert_eq!((runs(&s, id), undo_steps(&s)), (before.clone(), steps));
    s.execute("object.lock", &json!({"ids": [id.0]})).unwrap();
    let e = failure(&mut s, &format!("var d = app.activeDocument, c; {DAWN} d.textFrames[0].textRange.fillColor = c;"));
    assert!(e.contains("Cannot edit"), "{e}");
    assert_eq!(runs(&s, id), before);
}

/// The colors no member takes, each with a part of the error it throws. `d` is the document in
/// front and `other` another open one.
const BAD: &[(&str, &str)] = &[
    ("c = new SpotColor();", "SpotColor.spot must be a Spot"),
    ("c = new SpotColor(); c.spot = d.swatches.getByName('Ink');", "SpotColor.spot must be a Spot"),
    ("c = new SpotColor(); c.spot = d.spots.getByName('Ink'); c.tint = 101;", "SpotColor.tint must be from 0 to 100"),
    ("c = new SpotColor(); c.spot = d.spots.getByName('Ink'); c.tint = -1;", "SpotColor.tint must be from 0 to 100"),
    ("c = new SpotColor(); c.spot = other.spots.getByName('Ink');", "Cross-document"),
    ("c = new SpotColor(); c.spot = d.spots.add(); c.spot.remove();", "Stale Spot"),
    ("c = new GradientColor(); c.gradient = null;", "GradientColor.gradient is null"),
    ("c = new GradientColor(); c.gradient = 'Dawn';", "GradientColor.gradient must be a Gradient"),
    ("c = new GradientColor(); c.gradient = other.gradients.getByName('Dawn');", "Cross-document"),
    ("c = new PatternColor();", "PatternColor.pattern must be a Pattern"),
    ("c = new PatternColor(); c.pattern = null;", "PatternColor.pattern is null"),
    ("c = new PatternColor(); c.pattern = other.patterns.getByName('Dots');", "Cross-document"),
    ("c = new PatternColor(); c.pattern = d.patterns.getByName('Dots'); c.matrix.mValueA = 0;", "PatternColor.matrix cannot be undone"),
    ("c = new PatternColor(); c.pattern = d.patterns.getByName('Dots'); c.rotation = 5;", "PatternColor.rotation is not available yet"),
];

#[test]
fn bad_colors_on_text_and_defaults_throw_and_change_nothing() {
    let mut s = doc();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    add_resources(&mut s);
    let id = NodeId(s.execute("text.create", &json!({"x": 20, "y": 100, "text": "abc", "size": 12})).unwrap()["id"].as_u64().unwrap());
    s.execute("select.none", &json!({})).unwrap();
    let (before, new_art) = (runs(&s, id), s.new_art());
    for &(color, want) in BAD {
        for target in ["d.textFrames[0].textRange.fillColor", "d.textFrames[0].textRange.strokeColor", "d.defaultFillColor", "d.defaultStrokeColor"] {
            let e = failure(&mut s, &format!("var d = app.activeDocument, other = app.documents[1], c; {color} {target} = c;"));
            assert!(e.contains(want), "{target}: {color} {e}");
            assert_eq!((runs(&s, id), s.new_art()), (before.clone(), new_art.clone()), "{target}: {color}");
        }
    }
}

/// The document's lists of character and of paragraph styles.
const STYLES: [&str; 2] = ["characterStyles", "paragraphStyles"];
/// Where a style given [`DOTS`] puts the pattern in the type that uses it, with Y down.
const IN_TYPE: [f64; 6] = [2.0, 0.0, 0.0, 2.0, 5.0, -7.0];

/// Each class on a character or a paragraph style paints the text in the style, in one undo step,
/// and reads back with its own resource.
#[test]
fn styles_take_and_give_spot_gradient_and_pattern_colors() {
    for list in STYLES {
        for (member, fill) in [("fillColor", true), ("strokeColor", false)] {
            for (color, names) in [
                (INK, json!(["SpotColor", "Spot", "Ink"])),
                (DAWN, json!(["GradientColor", "Gradient", "Dawn"])),
                (DOTS, json!(["PatternColor", "Pattern", "Dots"])),
            ] {
                let (mut s, id) = doc_with("abc");
                log(&mut s, &format!("var d = app.activeDocument; d.{list}.add('X').applyTo(d.textFrames[0].textRange);"));
                let (plain, steps) = (runs(&s, id), undo_steps(&s));
                let set = format!("var d = app.activeDocument, a = d.{list}.getByName('X').characterAttributes, c; {color} a.{member} = c;");
                let read = format!("var g = a.{member}, k = g.spot || g.gradient || g.pattern; vc.log([g.typename, k.typename, k.name]);");
                assert_eq!(log(&mut s, &format!("{set} {read}")), vec![names.clone()], "{list}.{member}");
                assert_eq!(undo_steps(&s), steps + 1, "{list}.{member}: {names} is one undo step");
                let painted = runs(&s, id);
                assert_eq!(painted.len(), 1, "{list}.{member}: {names}");
                let paint = side(&painted[0], fill);
                let drawn = match names[0].as_str() {
                    Some("SpotColor") => is_ink(paint, 0.4),
                    Some("GradientColor") => is_dawn(paint),
                    _ => dots_at(paint, Affine::IDENTITY, IN_TYPE),
                };
                assert!(drawn, "{list}.{member}: the text is drawn with {paint:?}");
                if !fill {
                    assert_eq!(painted[0].style.stroke_width, 1.0, "{list}: a style without a weight gets 1 pt");
                }
                // The color the style has changes nothing, made again or read from it.
                log(&mut s, &format!("{set} a.{member} = a.{member};"));
                assert_eq!(undo_steps(&s), steps + 1, "{list}.{member}: no step for the {names} it has");
                s.execute("edit.undo", &json!({})).unwrap();
                assert_eq!(runs(&s, id), plain, "{list}.{member}: one Undo takes the {names} away");
                s.execute("edit.redo", &json!({})).unwrap();
                assert_eq!(runs(&s, id), painted, "{list}.{member}: Redo puts the {names} back");
            }
        }
    }
}

/// The matrix of a style's pattern reads back as it was given, and type in the style draws the
/// pattern at that place from its own origin, also type that is turned on the page.
#[test]
fn a_pattern_on_a_style_lies_in_the_type_that_uses_it() {
    let read = |of: &str| format!("var m = {of}.fillColor.matrix; vc.log([m.mValueA, m.mValueB, m.mValueC, m.mValueD, m.mValueTX, m.mValueTY]);");
    for list in STYLES {
        let (mut s, id) = doc_with("abc");
        let set = format!("var d = app.activeDocument, x = d.{list}.add('X'), a = x.characterAttributes, c; {DOTS} a.fillColor = c;");
        let apply = "x.applyTo(d.textFrames[0].textRange);";
        let out = log(&mut s, &format!("{set} {apply} {} {}", read("a"), read("d.textFrames[0].textRange")));
        // The type starts at (20, 100) on a page 300 pt tall.
        assert_eq!(out, vec![json!([2, 0, 0, 2, 5, 7]), json!([2, 0, 0, 2, 25, -393])], "{list}");
        assert!(dots_at(&runs(&s, id)[0].style.fill, Affine::IDENTITY, IN_TYPE), "{list}: {:?}", runs(&s, id)[0].style.fill);

        let (mut s, id) = doc_with("abc");
        s.execute("select.set", &json!({"ids": [id.0]})).unwrap();
        s.execute("object.rotate", &json!({"angle": 33})).unwrap();
        assert_ne!(type_of(&s, id).xf.as_coeffs()[1], 0.0, "the type is turned");
        log(&mut s, &format!("{set} {apply}"));
        assert!(dots_at(&runs(&s, id)[0].style.fill, Affine::IDENTITY, IN_TYPE), "{list}: {:?}", runs(&s, id)[0].style.fill);
    }
}

/// `new GradientColor()` without a `gradient` gives a style the default gradient, linked to no swatch.
#[test]
fn a_gradient_color_without_a_gradient_gives_a_style_the_default_one() {
    for list in STYLES {
        let (mut s, id) = doc_with("abc");
        let out = log(
            &mut s,
            &format!(
                "var d = app.activeDocument, x = d.{list}.add('X'), a = x.characterAttributes; x.applyTo(d.textFrames[0].textRange);\
                 a.fillColor = new GradientColor(); vc.log([a.fillColor.typename, a.fillColor.gradient]);"
            ),
        );
        assert_eq!(out, vec![json!(["GradientColor", null])], "{list}");
        let after = runs(&s, id);
        let Paint::Gradient(g) = &after[0].style.fill else { panic!("{list}: no gradient") };
        assert_eq!((g.swatch.as_deref(), g.gradient.kind), (None, GradientKind::Linear), "{list}");
        let steps = undo_steps(&s);
        log(&mut s, &format!("app.activeDocument.{list}.getByName('X').characterAttributes.fillColor = new GradientColor();"));
        assert_eq!(undo_steps(&s), steps, "{list}");
    }
}

/// The stroke a style has, assigned again, keeps the style's weight of 0, and another one gives it 1 pt.
#[test]
fn a_style_keeps_a_zero_weight_under_the_stroke_it_has() {
    for list in STYLES {
        let (mut s, _) = doc_with("abc");
        let out = log(
            &mut s,
            &format!(
                "var d = app.activeDocument, a = d.{list}.add('X').characterAttributes, c; {INK} a.strokeColor = c; vc.log(a.strokeWeight);\
                 a.strokeWeight = 0; a.strokeColor = c; vc.log(a.strokeWeight); {DAWN} a.strokeColor = c; vc.log(a.strokeWeight);"
            ),
        );
        assert_eq!(out, vec![json!(1), json!(0), json!(1)], "{list}");
    }
}

/// A style of a document in the back takes the resources of that document, which stays in the back.
#[test]
fn a_style_of_a_document_in_the_back_takes_its_own_resources() {
    let mut s = doc();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    let front = s.active_index();
    for list in STYLES {
        let out = log(
            &mut s,
            &format!(
                "var d = app.documents[1], a = d.{list}.add('X').characterAttributes, b = d.{list}.add('Y').characterAttributes, c;\
                 {INK} a.fillColor = c; {DAWN} a.strokeColor = c; {DOTS} b.fillColor = c;\
                 vc.log([a.fillColor.spot.name, a.strokeColor.gradient.name, b.fillColor.pattern.name, b.fillColor.matrix.mValueTY]);"
            ),
        );
        assert_eq!(out, vec![json!(["Ink", "Dawn", "Dots", 7])], "{list}");
    }
    assert_eq!(s.active_index(), front);
    let styles: Vec<[usize; 2]> = s.documents().iter().map(|d| [d.doc.char_styles.len(), d.doc.para_styles.len()]).collect();
    assert_eq!(styles, vec![[2, 2], [0, 0]]);
}

#[test]
fn bad_colors_on_styles_throw_and_change_nothing() {
    let mut s = doc();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    add_resources(&mut s);
    let id = NodeId(s.execute("text.create", &json!({"x": 20, "y": 100, "text": "abc", "size": 12})).unwrap()["id"].as_u64().unwrap());
    let given = STYLES.map(|list| format!("x = d.{list}.add('X'); x.characterAttributes.fillColor = c; x.applyTo(d.textFrames[0].textRange);"));
    log(&mut s, &format!("var d = app.activeDocument, x, c; {INK} {}", given.concat()));
    let now = |s: &Session| {
        let d = &s.active().unwrap().doc;
        (d.char_styles.clone(), d.para_styles.clone(), runs(s, id), undo_steps(s))
    };
    let before = now(&s);
    let far = "c = new PatternColor(); c.pattern = d.patterns.getByName('Dots'); c.matrix.mValueA = 1e-305; c.matrix.mValueTX = 10000;";
    for (color, want) in BAD.iter().copied().chain([(far, "`patternMatrix` must be")]) {
        for list in STYLES {
            for member in ["fillColor", "strokeColor"] {
                let set = format!("d.{list}.getByName('X').characterAttributes.{member} = c;");
                let e = failure(&mut s, &format!("var d = app.activeDocument, other = app.documents[1], c; {color} {set}"));
                assert!(e.contains(want), "{list}.{member}: {color} {e}");
                assert_eq!(now(&s), before, "{list}.{member}: {color}");
            }
        }
    }
}

/// A stop that mixes a spot ink with process plates has the color of the mix, and a style given the
/// gradient swatch draws that color, not the spot's tint. The gradient's stroke assigned again
/// keeps a weight of 0.
#[test]
fn styles_keep_the_color_of_a_gradient_stop_with_process_plates() {
    let mut s = doc();
    let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let ink = d.global_color("Ink").unwrap();
    let Paint::Gradient(g) = &mut d.swatch_mut("Dawn").unwrap().paint else { panic!("Dawn is not a gradient") };
    let stop = &mut g.gradient.stops[0];
    stop.swatch = Some("Ink".into());
    stop.tint = 0.4;
    stop.plates = Some([0.0, 0.3, 0.5, 0.0]);
    assert_ne!(stop.color, ink.tinted(stop.tint));
    let expected = stop.clone();

    for list in STYLES {
        let set = format!("a = d.{list}.add('X').characterAttributes; {DAWN} a.strokeColor = c; a.strokeWeight = 0; a.strokeColor = a.strokeColor;");
        assert_eq!(log(&mut s, &format!("var d = app.activeDocument, a, c; {set} vc.log(a.strokeWeight);")), vec![json!(0)], "{list}");
    }
    let d = &s.active().unwrap().doc;
    for (list, attrs) in [("characterStyles", &d.char_styles[0].attrs), ("paragraphStyles", &d.para_styles[0].char_attrs)] {
        let Paint::Gradient(g) = serde_json::from_value::<Paint>(attrs["stroke"].clone()).unwrap() else { panic!("{list}: no gradient") };
        assert_eq!(g.gradient.stops.len(), 2, "{list}");
        assert_eq!(g.gradient.stops[0], expected, "{list}");
    }

    // A tint out of range, which a file can give a stop, is refused.
    let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let Paint::Gradient(g) = &mut d.swatch_mut("Dawn").unwrap().paint else { panic!("Dawn is not a gradient") };
    g.gradient.stops[0].tint = 1.5;
    for list in STYLES {
        let e = failure(&mut s, &format!("var d = app.activeDocument, c; {DAWN} d.{list}.getByName('X').characterAttributes.fillColor = c;"));
        assert!(e.contains("must be from 0 to 1"), "{list}: {e}");
    }
}

/// A style takes a gradient swatch with a stop linked to a swatch the document does not have, as
/// text does. A gradient given without its swatch has its links checked.
#[test]
fn styles_keep_a_gradient_swatch_stop_linked_to_a_deleted_swatch() {
    let mut s = doc();
    let d = Arc::make_mut(&mut s.active_mut().unwrap().doc);
    let paint = &mut d.swatch_mut("Dawn").unwrap().paint;
    let Paint::Gradient(g) = paint else { panic!("Dawn is not a gradient") };
    g.gradient.kind = GradientKind::Freeform;
    let points = vec![
        FreeformPoint::new(Point::new(20.0, 100.0), g.gradient.stops[0].color),
        FreeformPoint::new(Point::new(40.0, 100.0), g.gradient.stops[1].color),
    ];
    g.freeform = Some(Freeform { points, ..Freeform::default() });
    // Without its place, the gradient has stops at the ends and keeps the swatch link.
    g.gradient.stops[0].offset = 0.25;
    g.gradient.stops[0].swatch = Some("Ink".into());
    let stored = g.gradient.stops.clone();
    let Paint::Gradient(mut unlinked) = crate::cmd::gradient::unplaced(paint) else { panic!("Dawn is not a gradient") };
    assert_ne!(unlinked.gradient.stops, stored);
    assert_eq!(unlinked.gradient.stops[0].swatch.as_deref(), Some("Ink"));
    unlinked.swatch = None;
    s.execute("swatch.delete", &json!({"name": "Ink", "unlink": false})).unwrap();
    assert!(s.active().unwrap().doc.swatch("Ink").is_none());

    log(
        &mut s,
        &format!(
            "var d = app.activeDocument, c; {DAWN} d.characterStyles.add('X').characterAttributes.fillColor = c;\
             d.paragraphStyles.add('X').characterAttributes.fillColor = c;"
        ),
    );
    let before = Arc::clone(&s.active().unwrap().doc);
    for (list, attrs) in [("characterStyles", &before.char_styles[0].attrs), ("paragraphStyles", &before.para_styles[0].char_attrs)] {
        let Paint::Gradient(g) = serde_json::from_value::<Paint>(attrs["fill"].clone()).unwrap() else { panic!("{list}: no gradient") };
        assert_eq!(g.swatch.as_deref(), Some("Dawn"), "{list}");
        assert_eq!(g.gradient.stops, unlinked.gradient.stops, "{list}");
    }

    let steps = undo_steps(&s);
    let params = json!({"name": "X", "attrs": {"fill": Paint::Gradient(unlinked)}});
    let error = s.execute("charStyle.setAttrs", &params).unwrap_err().to_string();
    assert!(error.contains("no swatch `Ink`"), "{error}");
    let after = &s.active().unwrap().doc;
    assert_eq!(after.char_styles, before.char_styles);
    assert_eq!(after.para_styles, before.para_styles);
    assert_eq!(undo_steps(&s), steps);
}

/// The gradient of a swatch saved with an aspect ratio has it in a style too, on the box of each type
/// object that uses the style. The style holds no vector.
#[test]
fn a_style_keeps_the_aspect_ratio_of_a_gradient_swatch() {
    for (kind, aspect) in [("radial", 25.0), ("diamond", 40.0), ("conic", -50.0)] {
        let mut s = doc();
        let stops = json!([{"offset": 0, "color": "#ff8800"}, {"offset": 1, "color": "#220044"}]);
        s.execute("swatch.new", &json!({"name": "Oval", "gradient": {"kind": kind, "aspect": aspect, "stops": stops}})).unwrap();
        log(
            &mut s,
            "var d = app.activeDocument, c = new GradientColor(); c.gradient = d.gradients.getByName('Oval');\
             d.characterStyles.add('X').characterAttributes.fillColor = c; d.paragraphStyles.add('X').characterAttributes.strokeColor = c;",
        );
        let d = &s.active().unwrap().doc;
        for stored in [&d.char_styles[0].attrs["fill"], &d.para_styles[0].char_attrs["stroke"]] {
            let Paint::Gradient(g) = serde_json::from_value::<Paint>(stored.clone()).unwrap() else { panic!("{kind}: no gradient") };
            assert_eq!((g.swatch.as_deref(), g.geom), (Some("Oval"), None), "{kind}");
            for (x, width) in [(0.0, 30.0), (100.0, 200.0)] {
                let on = g.resolve(craft_geom::Rect::new(x, 0.0, x + width, 20.0));
                assert!((on.aspect - aspect / 100.0).abs() < 1e-9, "{kind}: {on:?}");
                assert!((on.start.x - (x + width / 2.0)).abs() < 1e-9, "{kind}: centered on the type: {on:?}");
            }
        }
    }
}

/// Each class as the default fill and stroke reads back, paints the next path drawn and records no
/// undo step; assigning it again runs no command.
#[test]
fn default_colors_take_and_give_spot_gradient_and_pattern_colors() {
    for (member, flag, fill) in [("defaultFillColor", "defaultFilled", true), ("defaultStrokeColor", "defaultStroked", false)] {
        for (color, names) in [
            (INK, json!(["SpotColor", "Spot", "Ink", true])),
            (DAWN, json!(["GradientColor", "Gradient", "Dawn", true])),
            (DOTS, json!(["PatternColor", "Pattern", "Dots", true])),
        ] {
            let mut s = doc();
            let steps = undo_steps(&s);
            let out = log(
                &mut s,
                &format!(
                    "var d = app.activeDocument, c; d.{flag} = false; {color} d.{member} = c;\
                     var g = d.{member}, k = g.spot || g.gradient || g.pattern; vc.log([g.typename, k.typename, k.name, d.{flag}]);"
                ),
            );
            assert_eq!(out, vec![names.clone()], "{member}");
            assert_eq!(undo_steps(&s), steps, "{member}: a default alone is no undo step");
            let again = run(&mut s, &format!("var d = app.activeDocument, c; {color} d.{member} = c; d.{member} = d.{member};")).unwrap();
            assert_eq!(again["slowestCommands"], json!([]), "{member}: the {names} it is runs no command");
            let id = NodeId(s.execute("shape.rectangle", &json!({"x": 50, "y": 50, "width": 60, "height": 40})).unwrap()["id"].as_u64().unwrap());
            let look = s.active().unwrap().doc.node(id).unwrap().appearance.clone();
            let paint = if fill { look.fill_paint() } else { look.stroke_paint() };
            let drawn = match names[0].as_str() {
                Some("SpotColor") => is_ink(&paint, 0.4),
                Some("GradientColor") => is_dawn(&paint),
                _ => dots_at(&paint, Affine::IDENTITY, PLACED),
            };
            assert!(drawn, "{member}: the next path is drawn with {paint:?}");
        }
    }
}

/// `text.setRangeStyle` places a pattern given in document coordinates in each frame of a story.
#[test]
fn a_story_takes_a_pattern_at_one_place_on_the_page() {
    let (mut s, frames) = threaded();
    let steps = undo_steps(&s);
    let fill = json!({"pattern": "Dots", "patternMatrix": [1, 0, 0, 1, 7, 9]});
    s.execute("text.setRangeStyle", &json!({"id": frames[0].0, "story": true, "fill": fill, "stroke": {"swatch": "Ink", "tint": 25}})).unwrap();
    assert_eq!(undo_steps(&s), steps + 1);
    for id in frames {
        let t = type_of(&s, id);
        assert_eq!(t.runs.len(), 1, "one paint in the frame");
        assert!(dots_at(&t.runs[0].style.fill, t.xf, [1.0, 0.0, 0.0, 1.0, 7.0, 9.0]), "{:?}", t.runs[0].style.fill);
        assert!(is_ink(&t.runs[0].style.stroke, 0.25));
        assert_eq!(t.runs[0].style.stroke_width, 1.0);
    }
}

#[test]
fn a_stroke_weight_given_with_the_paint_is_kept() {
    let (mut s, id) = doc_with("abc");
    s.execute("text.setRangeStyle", &json!({"id": id.0, "stroke": {"swatch": "Dawn"}, "strokeWidth": 3})).unwrap();
    let after = runs(&s, id);
    assert!(is_dawn(&after[0].style.stroke), "{:?}", after[0].style.stroke);
    assert_eq!(after[0].style.stroke_width, 3.0);
}

#[test]
fn a_bad_range_paint_is_refused_with_nothing_changed() {
    let (mut s, id) = doc_with("abc");
    let (before, steps) = (runs(&s, id), undo_steps(&s));
    for (key, paint, want) in [
        ("fill", json!({"swatch": "Ink", "opacity": 50}), "unknown setting `opacity`"),
        ("fill", json!({"swatch": "Ink", "pattern": "Dots"}), "give one of `swatch`, `gradient` and `pattern`"),
        ("fill", json!({"swatch": "Ink", "gradient": {"kind": "linear"}}), "give one of `swatch`, `gradient` and `pattern`"),
        ("stroke", json!({"gradient": {"kind": "linear"}, "tint": 50}), "`tint` goes with a global or spot `swatch`"),
        ("stroke", json!({"gradient": {"kind": "linear", "dither": true}}), "`dither` applies to gradient fills"),
        ("fill", json!({"swatch": "Nowhere"}), "no swatch `Nowhere`"),
        ("fill", json!({"pattern": "Nowhere"}), "no pattern `Nowhere`"),
        ("fill", json!({"pattern": "Dots", "patternMatrix": [0, 0, 0, 0, 0, 0]}), "`patternMatrix` must be"),
        ("fill", json!({"pattern": "Dots", "patternMatrix": [1e-305, 0, 0, 1, 10000, 0]}), "`patternMatrix` must be"),
        ("fill", json!({"swatch": null}), "bad fill colour"),
    ] {
        let e = s.execute("text.setRangeStyle", &json!({"id": id.0, key: paint})).unwrap_err().to_string();
        assert!(e.contains(want), "{key} {paint}: {e}");
        assert_eq!((runs(&s, id), undo_steps(&s)), (before.clone(), steps), "{key} {paint}");
    }
}

/// A pattern given in document coordinates has no place on type that is drawn flat; a swatch goes on
/// it all the same.
#[test]
fn a_placed_pattern_on_flat_type_is_refused() {
    let (mut s, id) = doc_with("abc");
    match &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind {
        NodeKind::Text(t) => t.xf = Affine::new([1.0, 0.0, 0.0, 1e-13, 20.0, 100.0]),
        _ => panic!("not text"),
    }
    let before = runs(&s, id);
    let fill = json!({"pattern": "Dots", "patternMatrix": PLACED});
    let e = s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": fill})).unwrap_err().to_string();
    assert!(e.contains("fill: the paint cannot be placed in the space of the type"), "{e}");
    assert_eq!(runs(&s, id), before);
    s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": {"swatch": "Ink"}})).unwrap();
    assert!(is_ink(&runs(&s, id)[0].style.fill, 1.0));
}

#[test]
fn a_pattern_that_becomes_singular_in_text_space_is_refused() {
    let (mut s, id) = sheared_type();
    let before = runs(&s, id);
    let step = 2.0_f64.powi(-30);
    let matrix = [1.0, 0.0, 1.0 + step, step, 0.0, 0.0];
    let local = (Affine::new(SHEARED_TYPE).inverse() * Affine::new(matrix)).as_coeffs();
    assert_eq!(local[..2], local[2..4]);
    let fill = json!({"pattern": "Dots", "patternMatrix": matrix});
    let e = s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": fill})).unwrap_err().to_string();
    assert!(e.contains("fill: the paint cannot be placed in the space of the type"), "{e}");
    assert_eq!(runs(&s, id), before);
}

#[test]
fn a_pattern_on_sheared_type_must_keep_its_page_placement() {
    let (mut s, id) = sheared_type();
    let matrix = [10.0, 0.0, 0.0, 1.0, 0.0, 0.0];
    let fill = json!({"pattern": "Dots", "patternMatrix": matrix});
    s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": fill})).unwrap();
    let before = runs(&s, id);
    assert!(dots_at(&before[0].style.fill, Affine::new(SHEARED_TYPE), matrix));

    let fill = json!({"pattern": "Dots", "patternMatrix": [1, 0, 0, 1, 1048577, 0]});
    let e = s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": fill})).unwrap_err().to_string();
    assert!(e.contains("fill: the paint cannot be placed in the space of the type"), "{e}");
    assert_eq!(runs(&s, id), before);
}

const SHEARED_TYPE: [f64; 6] = [1.0, 1.0, 1.0, 1.0 + 1.0 / (1_u64 << 36) as f64, 0.0, 0.0];

fn sheared_type() -> (Session, NodeId) {
    let (mut s, id) = doc_with("abc");
    let NodeKind::Text(t) = &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind else { panic!("not text") };
    t.xf = Affine::new(SHEARED_TYPE);
    (s, id)
}

#[test]
fn keep_same_applies_a_pattern_move_on_sheared_type() {
    let (mut s, id) = sheared_type();
    let mut matrix = SHEARED_TYPE;
    matrix[4] = f64::from(1 << 20);
    let mut params = json!({"id": id.0, "keepSame": true, "fill": {"pattern": "Dots", "patternMatrix": matrix}});
    s.execute("text.setRangeStyle", &params).unwrap();
    let before = runs(&s, id)[0].style.fill.clone();
    matrix[4] += 32.0;
    matrix[5] = 32.0;
    params["fill"]["patternMatrix"] = json!(matrix);
    s.execute("text.setRangeStyle", &params).unwrap();
    let after = &runs(&s, id)[0].style.fill;
    assert_ne!(after, &before);
    assert!(dots_at(after, Affine::new(SHEARED_TYPE), matrix), "{after:?}");
}

/// A pattern swatch picked for type that has a pattern changes the pattern and not its placement, as on
/// a path. With `keepSame`, the swatch of the pattern the type has already changes nothing.
#[test]
fn a_pattern_swatch_keeps_the_placement_of_the_pattern_on_type() {
    let (mut s, id) = doc_with("abc");
    let tile = s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap()["id"].clone();
    s.execute("object.pattern.make", &json!({"ids": [tile], "name": "Bars", "edit": false})).unwrap();
    for (key, cmd, fill) in [("fill", "paint.setFill", true), ("stroke", "paint.setStroke", false)] {
        s.execute(cmd, &json!({"ids": [id.0], "pattern": "Dots", "patternMatrix": PLACED})).unwrap();
        let t = type_of(&s, id);
        let Paint::Pattern { xf: placed, .. } = side(&t.runs[0], fill).clone() else { panic!("{cmd}: no pattern") };
        assert_ne!(placed, Affine::IDENTITY);

        s.execute(cmd, &json!({"ids": [id.0], "swatch": "Bars"})).unwrap();
        assert_eq!(*side(&runs(&s, id)[0], fill), Paint::Pattern { pattern: "Bars".into(), xf: placed }, "{cmd}");
        s.execute("text.setRangeStyle", &json!({"id": id.0, key: {"swatch": "Dots"}})).unwrap();
        assert!(dots_at(side(&runs(&s, id)[0], fill), t.xf, PLACED), "text.setRangeStyle {key}");

        s.execute("text.setRangeStyle", &json!({"id": id.0, "strokeWidth": 0})).unwrap();
        let before = runs(&s, id);
        s.execute("text.setRangeStyle", &json!({"id": id.0, "keepSame": true, key: {"swatch": "Dots"}})).unwrap();
        assert_eq!(runs(&s, id), before, "keepSame {key}");
    }
}

#[test]
fn a_freeform_point_that_overflows_in_text_space_is_refused() {
    let (mut s, id) = doc_with("abc");
    match &mut Arc::make_mut(&mut s.doc_mut().unwrap().doc).node_mut(id).unwrap().kind {
        NodeKind::Text(t) => t.xf = Affine::new([0.5, 0.0, 0.0, 0.5, 20.0, 100.0]),
        _ => panic!("not text"),
    }
    let before = runs(&s, id);
    let fill = json!({"gradient": {"kind": "freeform", "freeform": {"points": [{"at": [1e308, 100.0], "color": "#ff0000"}]}}});
    let e = s.execute("text.setRangeStyle", &json!({"id": id.0, "fill": fill})).unwrap_err().to_string();
    assert!(e.contains("fill: the paint cannot be placed in the space of the type"), "{e}");
    assert_eq!(runs(&s, id), before);
}

#[test]
fn set_new_art_takes_a_placed_pattern() {
    let mut s = doc();
    let r = s.execute("appearance.setNewArt", &json!({"fill": {"pattern": "Dots", "patternMatrix": PLACED}})).unwrap();
    assert_eq!(r, json!({"changed": true}));
    let fill = s.new_art().fill_paint();
    assert!(dots_at(&fill, Affine::IDENTITY, PLACED), "{fill:?}");
    let e = s.execute("appearance.setNewArt", &json!({"fill": {"pattern": "Nowhere"}})).unwrap_err().to_string();
    assert!(e.contains("no pattern `Nowhere`"), "{e}");
    assert_eq!(s.new_art().fill_paint(), fill, "a bad pattern changes nothing");
}

#[test]
fn set_new_art_refuses_conflicting_paints_with_nothing_changed() {
    let mut s = doc();
    let before = s.paint.clone();
    for (params, want) in [
        (json!({"fill": {"swatch": "Ink", "gradient": {"kind": "linear"}, "pattern": null}}), "give one of `swatch`, `gradient` and `pattern`"),
        (json!({"fill": {"pattern": "Dots", "gradient": {"kind": "linear"}}}), "give `gradient` or `pattern`, not both"),
        (json!({"fill": {"color": "#ff0000"}, "stroke": {"swatch": "Ink", "pattern": "Dots"}}), "give `swatch` or `pattern`, not both"),
    ] {
        let e = s.execute("appearance.setNewArt", &params).unwrap_err().to_string();
        assert!(e.contains(want), "{e}");
        assert_eq!(s.paint, before);
    }
    s.execute("appearance.setNewArt", &json!({"fill": {"pattern": "Dots", "gradient": null}})).unwrap();
    assert!(dots_at(&s.new_art().fill_paint(), Affine::IDENTITY, Affine::IDENTITY.as_coeffs()));
}
