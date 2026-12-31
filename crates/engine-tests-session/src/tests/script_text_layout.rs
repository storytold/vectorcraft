//! A text frame's layout in the script object model: its rows, columns and gutters,
//! `flowLinksHorizontally`, `opticalAlignment`, `antialias`, `startTValue`, `endTValue`, `spacing`,
//! `anchor` and `matrix`.

use craft_geom::{ArcPath, CubicBez, Homography, ParamCurve};
use serde_json::{Value, json};
use vectorcraft_doc::text::TypeAntiAlias;
use vectorcraft_doc::{TextFlow, TextKind, TextObject};

use crate::*;

fn run(s: &mut Session, source: &str) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "t.js"}))
}

/// What the run logged.
fn log(s: &mut Session, source: &str) -> Vec<Value> {
    let r = run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    r["log"].as_array().cloned().unwrap_or_default()
}

/// The numbers of the one array the run logged.
fn numbers(s: &mut Session, source: &str) -> Vec<f64> {
    let out = log(s, source);
    assert_eq!(out.len(), 1, "{source}: {out:?}");
    out[0].as_array().unwrap().iter().map(|v| v.as_f64().unwrap()).collect()
}

/// The message of the run's failure.
fn failure(s: &mut Session, source: &str) -> String {
    run(s, source).map(|r| panic!("{source} ran: {r}")).unwrap_err().to_string()
}

fn undo_steps(s: &Session) -> usize {
    s.active().unwrap().history.undo.len()
}

fn new_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    s
}

fn made(r: &Value) -> NodeId {
    NodeId(r["id"].as_u64().unwrap())
}

fn point_type(s: &mut Session, rotation: f64) -> NodeId {
    made(&s.execute("text.create", &json!({"x": 20, "y": 100, "text": "Point", "size": 12, "rotation": rotation})).unwrap())
}

fn area_type(s: &mut Session, x: f64) -> NodeId {
    made(&s.execute("text.create", &json!({"x": x, "y": 10, "text": "Area", "size": 12, "area": {"width": 120, "height": 90}})).unwrap())
}

/// Type on a path of 100 pt across and then 200 pt down, closed by a third and a fourth side when
/// `closed`.
fn path_type(s: &mut Session, closed: bool) -> NodeId {
    let mut anchors = vec![json!({"x": 50, "y": 50}), json!({"x": 150, "y": 50}), json!({"x": 150, "y": 250})];
    if closed {
        anchors.push(json!({"x": 50, "y": 250}));
    }
    on_path(s, &json!({"anchors": anchors, "closed": closed}))
}

fn on_path(s: &mut Session, path: &Value) -> NodeId {
    let path = made(&s.execute("path.create", path).unwrap());
    made(&s.execute("text.createInPath", &json!({"path": path.0, "mode": "onPath", "text": "Path"})).unwrap())
}

fn type_of(s: &Session, id: NodeId) -> TextObject {
    match &s.active().unwrap().doc.node(id).unwrap().kind {
        NodeKind::Text(t) => (**t).clone(),
        _ => panic!("not text"),
    }
}

/// The start and the end of type on a path, as fractions of its path's length.
fn places(s: &Session, id: NodeId) -> (f64, Option<f64>) {
    match type_of(s, id).kind {
        TextKind::OnPath { start, end, .. } => (start, end),
        _ => panic!("not type on a path"),
    }
}

fn near(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

/// `source` changes the document in one undo step.
fn one_step(s: &mut Session, source: &str) {
    let before = undo_steps(s);
    run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(undo_steps(s), before + 1, "{source}");
}

/// `source` runs and leaves the document and its undo history as they are.
fn no_step(s: &mut Session, source: &str) {
    let (before, doc) = (undo_steps(s), s.active().unwrap().doc.clone());
    run(s, source).unwrap_or_else(|e| panic!("{source}: {e}"));
    assert_eq!(undo_steps(s), before, "{source}");
    assert_eq!(s.active().unwrap().doc, doc, "{source}");
}

/// `source` throws an error that holds `part` and leaves the document and its undo history as
/// they are.
fn refused(s: &mut Session, source: &str, part: &str) {
    let (before, doc) = (undo_steps(s), s.active().unwrap().doc.clone());
    let e = failure(s, source);
    assert!(e.contains(part), "{source}: {e}");
    assert_eq!(undo_steps(s), before, "{source}");
    assert_eq!(s.active().unwrap().doc, doc, "{source}");
}

const FRAME: &str = "var t = app.activeDocument.textFrames[0];";

#[test]
fn area_type_reads_and_sets_its_rows_columns_and_gutters() {
    let mut s = new_doc();
    let id = area_type(&mut s, 10.0);
    let all = format!("{FRAME} vc.log([t.rowCount, t.columnCount, t.rowGutter, t.columnGutter]);");
    assert_eq!(numbers(&mut s, &all), [1.0, 1.0, 18.0, 18.0]);
    one_step(&mut s, &format!("{FRAME} t.rowCount = 3;"));
    one_step(&mut s, &format!("{FRAME} t.columnCount = 2;"));
    // Each gutter keeps the other's.
    one_step(&mut s, &format!("{FRAME} t.columnGutter = 24;"));
    assert_eq!(numbers(&mut s, &all), [3.0, 2.0, 18.0, 24.0]);
    one_step(&mut s, &format!("{FRAME} t.rowGutter = 6.5;"));
    assert_eq!(numbers(&mut s, &all), [3.0, 2.0, 6.5, 24.0]);
    let area = type_of(&s, id).area;
    assert_eq!((area.rows, area.columns, area.gutter, area.row_gutter), (3, 2, 24.0, Some(6.5)));
    no_step(&mut s, &format!("{FRAME} t.rowCount = 3; t.columnCount = 2; t.rowGutter = 6.5; t.columnGutter = 24;"));
}

/// Scaled type can have gutters past the limit: each takes its own value back, and stays as it is
/// when the other gutter or a count changes.
#[test]
fn a_gutter_past_the_limit_takes_its_own_value_back() {
    for row_gutter in [Some(11_000.0), None] {
        let rows = row_gutter.unwrap_or(12_000.0);
        for (change, want) in
            [("t.columnCount = 2;", [rows, 12_000.0]), ("t.columnGutter = 24;", [rows, 24.0]), ("t.rowGutter = 6;", [6.0, 12_000.0])]
        {
            let mut s = new_doc();
            let id = area_type(&mut s, 10.0);
            let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
            let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
            (t.area.rows, t.area.gutter, t.area.row_gutter) = (2, 12_000.0, row_gutter);
            let both = format!("{FRAME} vc.log([t.rowGutter, t.columnGutter]);");
            assert_eq!(numbers(&mut s, &both), [rows, 12_000.0]);
            no_step(&mut s, &format!("{FRAME} t.rowGutter = t.rowGutter; t.columnGutter = t.columnGutter;"));
            refused(&mut s, &format!("{FRAME} t.rowGutter = 10500;"), "rowGutter must be 0 to 10000");
            refused(&mut s, &format!("{FRAME} t.columnGutter = 10500;"), "columnGutter must be 0 to 10000");
            one_step(&mut s, &format!("{FRAME} {change}"));
            assert_eq!(numbers(&mut s, &both), want, "{change}");
        }
    }
}

#[test]
fn area_members_refuse_bad_values_other_type_and_locked_frames() {
    let mut s = new_doc();
    area_type(&mut s, 10.0);
    for (source, part) in [
        ("t.rowCount = 0;", "rowCount must be a whole number from 1 to 100"),
        ("t.columnCount = 101;", "columnCount must be a whole number from 1 to 100"),
        ("t.columnCount = 1.5;", "columnCount must be a whole number from 1 to 100"),
        ("t.rowCount = '2';", "rowCount must be a finite number"),
        ("t.rowGutter = -1;", "rowGutter must be 0 to 10000"),
        ("t.columnGutter = 10001;", "columnGutter must be 0 to 10000"),
        ("t.columnGutter = NaN;", "is not a finite number"),
        ("t.locked = true; t.rowCount = 2;", "Cannot edit TextFrame"),
        ("t.flowLinksHorizontally = 1;", "flowLinksHorizontally must be true or false"),
        ("t.flowLinksHorizontally = 'true';", "flowLinksHorizontally must be true or false"),
        ("t.locked = true; t.flowLinksHorizontally = true;", "Cannot edit TextFrame"),
        ("t.hidden = true; t.flowLinksHorizontally = true;", "Cannot edit TextFrame"),
        ("t.startTValue;", "TextFrame.startTValue is for type on a path only"),
        ("t.endTValue = 1;", "TextFrame.endTValue is for type on a path only"),
        ("t.spacing;", "TextFrame.spacing is for type on a path only"),
        ("t.spacing = 5;", "TextFrame.spacing is for type on a path only"),
        ("t.anchor;", "TextFrame.anchor is for point type only"),
        ("t.anchor = [0, 0];", "TextFrame.anchor is for point type only"),
    ] {
        refused(&mut s, &format!("{FRAME} {source}"), part);
    }
    point_type(&mut s, 0.0);
    for name in ["rowCount", "columnCount", "rowGutter", "columnGutter", "flowLinksHorizontally"] {
        let part = format!("TextFrame.{name} is for area type only");
        refused(&mut s, &format!("{FRAME} t.{name};"), &part);
        refused(&mut s, &format!("{FRAME} t.{name} = 2;"), &part);
    }
    refused(&mut s, &format!("{FRAME} t.spacing;"), "TextFrame.spacing is for type on a path only");
}

#[test]
fn flow_links_horizontally_sets_the_text_flow_of_the_frame_alone() {
    let mut s = new_doc();
    let (a, b) = (area_type(&mut s, 10.0), area_type(&mut s, 200.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    s.execute("text.areaOptions", &json!({"ids": [b.0], "rows": 2, "columns": 3, "gutter": 7})).unwrap();
    // The frame made last is the topmost.
    let read = format!("{FRAME} vc.log(t.flowLinksHorizontally);");
    assert_eq!(log(&mut s, &read), [json!(false)]);
    no_step(&mut s, &format!("{FRAME} t.flowLinksHorizontally = false;"));
    one_step(&mut s, &format!("{FRAME} t.flowLinksHorizontally = true;"));
    assert_eq!(log(&mut s, &read), [json!(true)]);
    let [first, second] = [a, b].map(|id| type_of(&s, id).area);
    assert_eq!((first.flow, second.flow), (TextFlow::Columns, TextFlow::Rows));
    assert_eq!((second.rows, second.columns, second.gutter), (2, 3, 7.0));
    no_step(&mut s, &format!("{FRAME} t.flowLinksHorizontally = true;"));
    one_step(&mut s, &format!("{FRAME} t.flowLinksHorizontally = false;"));
    assert_eq!(type_of(&s, b).area.flow, TextFlow::Columns);
}

#[test]
fn optical_alignment_sets_every_frame_of_the_thread() {
    let mut s = new_doc();
    let (a, b, alone) = (area_type(&mut s, 10.0), area_type(&mut s, 200.0), area_type(&mut s, 400.0));
    s.execute("select.set", &json!({"ids": [a.0, b.0]})).unwrap();
    s.execute("text.thread.create", &json!({})).unwrap();
    let frame = format!("{FRAME} t = app.activeDocument.textFrames[1];");
    assert_eq!(log(&mut s, &format!("{frame} vc.log(t.opticalAlignment);")), [json!(false)]);
    one_step(&mut s, &format!("{frame} t.opticalAlignment = true;"));
    let set = [a, b, alone].map(|id| type_of(&s, id).optical_margin);
    assert_eq!(set, [true, true, false]);
    assert_eq!(log(&mut s, &format!("{frame} vc.log(t.opticalAlignment);")), [json!(true)]);
    no_step(&mut s, &format!("{frame} t.opticalAlignment = true;"));
    refused(&mut s, &format!("{frame} t.opticalAlignment = 1;"), "opticalAlignment must be true or false");
    // The other frame of the thread is locked.
    refused(&mut s, &format!("{frame} app.activeDocument.textFrames[2].locked = true; t.opticalAlignment = false;"), "Cannot edit TextFrame");
    // It does not stop a value every frame has already.
    log(&mut s, "app.activeDocument.textFrames[2].locked = true;");
    no_step(&mut s, &format!("{frame} t.opticalAlignment = true;"));
    refused(&mut s, &format!("{frame} t.opticalAlignment = false;"), "Cannot edit TextFrame");
}

#[test]
fn antialias_reads_and_sets_each_method() {
    let mut s = new_doc();
    let id = point_type(&mut s, 0.0);
    assert_eq!(log(&mut s, &format!("{FRAME} vc.log(t.antialias);")), [json!("TextAntialias.SHARP")]);
    for (name, method) in
        [("NONE", TypeAntiAlias::None), ("CRISP", TypeAntiAlias::Crisp), ("STRONG", TypeAntiAlias::Strong), ("SHARP", TypeAntiAlias::Sharp)]
    {
        one_step(&mut s, &format!("{FRAME} t.antialias = TextAntialias.{name};"));
        assert_eq!(type_of(&s, id).anti_alias, method);
        no_step(&mut s, &format!("{FRAME} t.antialias = TextAntialias.{name};"));
        assert_eq!(log(&mut s, &format!("{FRAME} vc.log(t.antialias === TextAntialias.{name});")), [json!(true)]);
    }
    refused(&mut s, &format!("{FRAME} t.antialias = 'sharp';"), "antialias must be a TextAntialias value");
}

#[test]
fn t_values_place_the_ends_of_type_on_an_open_path_by_its_segments() {
    let mut s = new_doc();
    let id = path_type(&mut s, false);
    let both = format!("{FRAME} vc.log([t.startTValue, t.endTValue]);");
    assert_eq!(numbers(&mut s, &both), [0.0, 2.0]);
    // Half of the first segment, 50 of 300 pt, and half of the second, 200 of 300 pt.
    one_step(&mut s, &format!("{FRAME} t.startTValue = 0.5;"));
    one_step(&mut s, &format!("{FRAME} t.endTValue = 1.5;"));
    let (start, end) = places(&s, id);
    assert!(near(start, 50.0 / 300.0) && near(end.unwrap(), 200.0 / 300.0), "{start} {end:?}");
    let read = numbers(&mut s, &both);
    assert!(near(read[0], 0.5) && near(read[1], 1.5), "{read:?}");
    no_step(&mut s, &format!("{FRAME} t.startTValue = 0.5; t.endTValue = 1.5; t.startTValue = t.startTValue; t.endTValue = t.endTValue;"));
    // The end of a segment is the start of the next, and the end of the path has no bracket.
    one_step(&mut s, &format!("{FRAME} t.startTValue = 1;"));
    one_step(&mut s, &format!("{FRAME} t.endTValue = 2;"));
    assert!(near(places(&s, id).0, 1.0 / 3.0));
    assert_eq!(places(&s, id).1, None);
    assert_eq!(numbers(&mut s, &both), [1.0, 2.0]);
    for (source, part) in [
        ("t.startTValue = -0.1;", "startTValue must be 0 to 2, the number of segments of the path"),
        ("t.endTValue = 2.1;", "endTValue must be 0 to 2, the number of segments of the path"),
        ("t.endTValue = '1';", "endTValue must be a finite number"),
        ("t.rowCount;", "TextFrame.rowCount is for area type only"),
    ] {
        refused(&mut s, &format!("{FRAME} {source}"), part);
    }
    // Type that starts before the path, however little, reads 0, and setting 0 brings it to the
    // path's start.
    for before in [-0.25, -1e-10] {
        s.execute("type.pathOptions", &json!({"ids": [id.0], "start": before})).unwrap();
        assert_eq!(places(&s, id), (before, None));
        assert_eq!(numbers(&mut s, &both), [0.0, 2.0]);
        one_step(&mut s, &format!("{FRAME} t.startTValue = 0;"));
        assert_eq!(places(&s, id), (0.0, None), "from {before}");
    }
}

#[test]
fn spacing_reads_and_sets_the_spacing_of_type_on_a_path() {
    let mut s = new_doc();
    let id = path_type(&mut s, false);
    s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 0.25, "effect": "skew"})).unwrap();
    let read = format!("{FRAME} vc.log([t.spacing]);");
    assert_eq!(numbers(&mut s, &read), [0.0]);
    no_step(&mut s, &format!("{FRAME} t.spacing = 0;"));
    for to in [12.5, -1000.0, 1000.0] {
        one_step(&mut s, &format!("{FRAME} t.spacing = {to};"));
        assert_eq!(type_of(&s, id).path_spacing, to);
        assert_eq!(numbers(&mut s, &read), [to]);
        no_step(&mut s, &format!("{FRAME} t.spacing = {to}; t.spacing = t.spacing;"));
    }
    // The other options of the type stay as they are.
    assert_eq!((places(&s, id), type_of(&s, id).path_effect.id()), ((0.25, None), "skew"));
    for (source, part) in [
        ("t.spacing = 1000.5;", "spacing must be -1000 to 1000"),
        ("t.spacing = -1001;", "spacing must be -1000 to 1000"),
        ("t.spacing = '7';", "spacing must be a finite number"),
        ("t.spacing = NaN;", "is not a finite number"),
        ("t.locked = true; t.spacing = 7;", "Cannot edit TextFrame"),
        ("t.hidden = true; t.spacing = 7;", "Cannot edit TextFrame"),
        ("t.flowLinksHorizontally;", "TextFrame.flowLinksHorizontally is for area type only"),
    ] {
        refused(&mut s, &format!("{FRAME} {source}"), part);
    }
}

#[test]
fn a_spacing_past_the_limit_takes_its_own_value_back() {
    let mut s = new_doc();
    let id = path_type(&mut s, false);
    let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
    let Some(NodeKind::Text(t)) = doc.node_mut(id).map(|n| &mut n.kind) else { panic!("not text") };
    t.path_spacing = 1500.0;
    assert_eq!(numbers(&mut s, &format!("{FRAME} vc.log([t.spacing]);")), [1500.0]);
    no_step(&mut s, &format!("{FRAME} t.spacing = t.spacing;"));
    refused(&mut s, &format!("{FRAME} t.spacing = 1400;"), "spacing must be -1000 to 1000");
    for spacing in [1400, 1500] {
        let params = json!({"ids": [id.0], "spacing": spacing, "effect": "skew"});
        let e = s.execute("type.pathOptions", &params).unwrap_err().to_string();
        assert!(e.contains(&format!("`spacing` must be from -1000 to 1000, not {spacing}")), "{e}");
    }
    s.execute("type.pathOptions", &json!({"ids": [id.0], "effect": "skew"})).unwrap();
    let t = type_of(&s, id);
    assert_eq!((t.path_effect.id(), t.path_spacing), ("skew", 1500.0));
}

/// A curve's T value is its own parameter, which is not the share of its length.
#[test]
fn t_values_on_a_curve_are_the_curves_parameter() {
    let mut s = new_doc();
    let id = on_path(
        &mut s,
        &json!({"anchors": [{"x": 20, "y": 200}, {"x": 60, "y": 200, "out": [60, 100]}, {"x": 460, "y": 300, "in": [440, 300]}], "closed": false}),
    );
    one_step(&mut s, &format!("{FRAME} t.startTValue = 1.25;"));
    let TextKind::OnPath { path, start, .. } = type_of(&s, id).kind else { panic!("not type on a path") };
    let arc = ArcPath::new(&path);
    let (at, _) = arc.at(start * arc.len());
    let want = CubicBez::new((60.0, 200.0), (60.0, 100.0), (440.0, 300.0), (460.0, 300.0)).eval(0.25);
    assert!((at - want).hypot() < 1e-2, "{at:?} {want:?}");
    let share = 40.0 + 0.25 * (arc.len() - 40.0);
    assert!((start * arc.len() - share).abs() > 1.0, "a quarter of the curve's length is another place");
    let read = numbers(&mut s, &format!("{FRAME} vc.log([t.startTValue]);"));
    assert!((read[0] - 1.25).abs() < 1e-4, "{read:?}");
    no_step(&mut s, &format!("{FRAME} t.startTValue = 1.25; t.startTValue = t.startTValue;"));
}

#[test]
fn t_values_go_round_a_closed_path() {
    let mut s = new_doc();
    let id = path_type(&mut s, true);
    let both = format!("{FRAME} vc.log([t.startTValue, t.endTValue]);");
    assert_eq!(numbers(&mut s, &both), [0.0, 4.0]);
    // The path's end is its start.
    no_step(&mut s, &format!("{FRAME} t.startTValue = 4;"));
    // With no end bracket the type goes all the way round to its start.
    one_step(&mut s, &format!("{FRAME} t.startTValue = 1;"));
    assert_eq!(numbers(&mut s, &both), [1.0, 1.0]);
    // The third segment ends 400 of 600 pt round, and the fourth is 200 pt.
    one_step(&mut s, &format!("{FRAME} t.endTValue = 3.5;"));
    let (start, end) = places(&s, id);
    assert!(near(start, 100.0 / 600.0) && near(end.unwrap(), 500.0 / 600.0), "{start} {end:?}");
    // An end before the start runs on past the path's start.
    one_step(&mut s, &format!("{FRAME} t.endTValue = 0.5;"));
    let read = numbers(&mut s, &both);
    assert!(near(read[0], 1.0) && near(read[1], 0.5), "{read:?}");
    // An end at the start is a full turn.
    one_step(&mut s, &format!("{FRAME} t.endTValue = 1;"));
    assert_eq!(numbers(&mut s, &both), [1.0, 1.0]);
    // A start kept at the path's end is the path's start.
    s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 1, "end": null})).unwrap();
    assert_eq!(places(&s, id), (1.0, None));
    assert_eq!(numbers(&mut s, &both), [0.0, 4.0]);
    no_step(&mut s, &format!("{FRAME} t.startTValue = 0; t.startTValue = 4;"));
}

/// Places in a segment that is far shorter than the path are told apart, at the start and at the end
/// of an open path.
#[test]
fn t_values_in_a_very_short_segment_of_a_long_path_are_kept() {
    let mut s = new_doc();
    let long = json!({"anchors": [{"x": 0, "y": 0}, {"x": 0.001, "y": 0}, {"x": 1_000_000, "y": 0}, {"x": 1_000_000, "y": 0.001}], "closed": false});
    let id = on_path(&mut s, &long);
    let both = format!("{FRAME} vc.log([t.startTValue, t.endTValue]);");
    one_step(&mut s, &format!("{FRAME} t.startTValue = 0.5;"));
    let read = numbers(&mut s, &both);
    assert!(near(read[0], 0.5) && near(read[1], 3.0), "{read:?}");
    no_step(&mut s, &format!("{FRAME} t.startTValue = 0.5; t.startTValue = t.startTValue;"));
    one_step(&mut s, &format!("{FRAME} t.startTValue = 0.25;"));
    one_step(&mut s, &format!("{FRAME} t.endTValue = 2.5;"));
    let read = numbers(&mut s, &both);
    assert!(near(read[0], 0.25) && near(read[1], 2.5), "{read:?}");
    one_step(&mut s, &format!("{FRAME} t.startTValue = 1;"));
    assert_eq!(numbers(&mut s, &both)[0], 1.0);
    one_step(&mut s, &format!("{FRAME} t.endTValue = 3;"));
    assert_eq!(places(&s, id).1, None);
}

/// So are the places next to a closed path's start, which is its end too.
#[test]
fn t_values_next_to_the_start_of_a_closed_path_are_kept() {
    let mut s = new_doc();
    // The first and the last of the four sides are 0.001 pt long.
    let long = json!({"anchors": [{"x": 0, "y": 0}, {"x": 0, "y": 0.001}, {"x": 400_000, "y": 0.001}, {"x": 0.001, "y": 0}], "closed": true});
    on_path(&mut s, &long);
    for (t, other) in [(0.5, 3.5), (3.5, 0.5)] {
        one_step(&mut s, &format!("{FRAME} t.startTValue = {t}; t.endTValue = {other};"));
        let read = numbers(&mut s, &format!("{FRAME} vc.log([t.startTValue, t.endTValue]);"));
        assert!((read[0] - t).abs() < 1e-3 && (read[1] - other).abs() < 1e-3, "{read:?}");
    }
    one_step(&mut s, &format!("{FRAME} t.startTValue = 4;"));
    assert_eq!(numbers(&mut s, &format!("{FRAME} vc.log([t.startTValue]);")), [0.0]);
    no_step(&mut s, &format!("{FRAME} t.startTValue = 0;"));
}

/// Type on a closed path whose end is just past its start goes all the way round, so its end reads
/// as its start does, which at the path's start is the number of segments.
#[test]
fn an_end_just_past_the_start_of_a_closed_path_is_a_full_turn() {
    let mut s = new_doc();
    let id = path_type(&mut s, true);
    let both = format!("{FRAME} vc.log([t.startTValue, t.endTValue]);");
    for (start, end, want) in [
        (json!(5e-10), json!(null), [0.0, 4.0]),
        (json!(0), json!(5e-10), [0.0, 4.0]),
        (json!(0.5), json!(5e-10), [2.0, 4.0]),
        (json!(0.5), json!(0.5 + 5e-10), [2.0, 2.0]),
        (json!(1.0 - 1e-12), json!(null), [0.0, 4.0]),
    ] {
        s.execute("type.pathOptions", &json!({"ids": [id.0], "start": start, "end": end})).unwrap();
        let read = numbers(&mut s, &both);
        assert!((read[0] - want[0]).abs() < 0.01 && (read[1] - want[1]).abs() < 0.01, "{start} {end}: {read:?}");
    }
    // Both places are in the first side, which is 0.001 of about 800,000 pt.
    let long = json!({"anchors": [{"x": 0, "y": 0}, {"x": 0, "y": 0.001}, {"x": 400_000, "y": 0.001}, {"x": 0.001, "y": 0}], "closed": true});
    let mut s = new_doc();
    let id = on_path(&mut s, &long);
    one_step(&mut s, &format!("{FRAME} t.startTValue = 0.25; t.endTValue = 0.75;"));
    let (start, end) = places(&s, id);
    assert_eq!(end, Some(start));
    let read = numbers(&mut s, &both);
    assert!((read[0] - 0.25).abs() < 1e-3 && read[1] == read[0], "{read:?}");
    // From a start in the short last side, an end at the path's start is a full turn, given as 0 or 1.
    for end in [0, 1] {
        s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 1.0 - 5e-10, "end": end})).unwrap();
        let read = numbers(&mut s, &both);
        assert!(read[0] > 3.0 && read[0] < 4.0 && read[1] == read[0], "{end}: {read:?}");
    }
    // A long last side rounds more than the short first one: the start is still at the path's start.
    let id = on_path(&mut s, &json!({"anchors": [{"x": 0, "y": 0}, {"x": 0, "y": 0.001}, {"x": 400_000, "y": 0}], "closed": true}));
    s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 1.0 - 1e-12, "end": null})).unwrap();
    assert_eq!(numbers(&mut s, &both)[0], 0.0);
    no_step(&mut s, &format!("{FRAME} t.startTValue = 0; t.startTValue = 3;"));
}

/// A path whose last anchor is at its first ends in a side with no length. A place a rounding before
/// the end of the path is the end of the path there too: the start of a closed path, and the number
/// of segments for an end.
#[test]
fn a_place_just_before_a_last_side_with_no_length_is_the_paths_end() {
    let anchors = json!([{"x": 0, "y": 0}, {"x": 0, "y": 0.001}, {"x": 400_000, "y": 0}, {"x": 0, "y": 0}]);
    let both = format!("{FRAME} vc.log([t.startTValue, t.endTValue]);");
    let mut s = new_doc();
    let id = on_path(&mut s, &json!({"anchors": anchors, "closed": true}));
    s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 1.0 - 1e-12, "end": null})).unwrap();
    assert_eq!(numbers(&mut s, &both), [0.0, 4.0]);
    no_step(&mut s, &format!("{FRAME} t.startTValue = 0; t.startTValue = 3; t.startTValue = 4;"));
    s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 0.5, "end": 1.0 - 1e-12})).unwrap();
    assert_eq!(numbers(&mut s, &both)[1], 4.0);

    // The same points on an open path, with a repeated last anchor for the side with no length.
    let mut s = new_doc();
    let open = json!([{"x": 0, "y": 0}, {"x": 0, "y": 0.001}, {"x": 400_000, "y": 0}, {"x": 400_000, "y": 0}]);
    let id = on_path(&mut s, &json!({"anchors": open, "closed": false}));
    s.execute("type.pathOptions", &json!({"ids": [id.0], "start": 0, "end": 1.0 - 1e-12})).unwrap();
    assert_eq!(numbers(&mut s, &both), [0.0, 3.0]);
}

/// Every place on a closed path with no length is its start.
#[test]
fn t_values_on_a_closed_path_with_no_length_are_its_start() {
    let mut s = new_doc();
    on_path(&mut s, &json!({"anchors": [{"x": 50, "y": 50}, {"x": 50, "y": 50}], "closed": true}));
    no_step(&mut s, &format!("{FRAME} t.startTValue = t.endTValue; t.startTValue = 0;"));
}

/// The end a script gives type on a closed path stays when the start moves, in either order.
#[test]
fn a_given_end_on_a_closed_path_stays_when_the_start_moves() {
    for source in ["t.endTValue = 4; t.startTValue = 1;", "t.startTValue = 1; t.endTValue = 4;"] {
        let mut s = new_doc();
        let id = path_type(&mut s, true);
        one_step(&mut s, &format!("{FRAME} {source}"));
        assert_eq!(places(&s, id).1, Some(1.0), "{source}");
        assert_eq!(numbers(&mut s, &format!("{FRAME} vc.log([t.startTValue, t.endTValue]);")), [1.0, 4.0], "{source}");
        no_step(&mut s, &format!("{FRAME} t.endTValue = 4; t.endTValue = 0; t.startTValue = 1;"));
    }
}

/// An end read from the type, or given at its start, is exactly at the start, so the type still
/// goes all the way round a small circle.
#[test]
fn an_end_at_the_start_inside_a_curve_is_a_full_turn() {
    let mut s = new_doc();
    let circle = json!({"anchors": [
        {"x": 110, "y": 100, "in": [110, 94.48], "out": [110, 105.52]},
        {"x": 100, "y": 110, "in": [105.52, 110], "out": [94.48, 110]},
        {"x": 90, "y": 100, "in": [90, 105.52], "out": [90, 94.48]},
        {"x": 100, "y": 90, "in": [94.48, 90], "out": [105.52, 90]}], "closed": true});
    let id = on_path(&mut s, &circle);
    for source in ["t.endTValue = t.endTValue;", "t.endTValue = 1.5; t.endTValue = t.startTValue;"] {
        for start in [0.07, 0.16, 0.31, 0.44, 0.58, 0.69, 0.83, 0.97] {
            s.execute("type.pathOptions", &json!({"ids": [id.0], "start": start, "end": null})).unwrap();
            run(&mut s, &format!("{FRAME} {source}")).unwrap();
            let (from, end) = places(&s, id);
            assert!(end.is_some_and(|end| (end - from).abs() < 1e-12), "{source} {start}: {from} {end:?}");
            let (from, to) = type_of(&s, id).kind.path_span().unwrap();
            assert!(near(to - from, 1.0), "{source} {start}: {from} {to}");
        }
    }
}

#[test]
fn path_text_takes_its_start_and_end() {
    let mut s = new_doc();
    let path = json!({"anchors": [{"x": 50, "y": 50}, {"x": 150, "y": 50}, {"x": 150, "y": 250}], "closed": false});
    let make = "var d = app.activeDocument, t = d.textFrames.pathText(d.pathItems[0]";
    s.execute("path.create", &path).unwrap();
    for (rest, part) in [
        ("3);", "startTValue must be 0 to 2"),
        ("0, 2.5);", "endTValue must be 0 to 2"),
        ("'1');", "startTValue must be a finite number"),
        ("null);", "startTValue must be a finite number"),
    ] {
        refused(&mut s, &format!("{make}, {rest}"), part);
    }
    // The path is still there after each refusal.
    assert_eq!(log(&mut s, "var d = app.activeDocument; vc.log([d.pathItems.length, d.textFrames.length]);"), [json!([1, 0])]);
    // So is a point the script read of it.
    let source = "var d = app.activeDocument, q = d.pathItems[0], p = q.pathPoints[0], e; try { d.textFrames.pathText(q, 5); } catch (x) { e = x; }\
         vc.log(e instanceof RangeError); vc.log(p.anchor);";
    assert_eq!(log(&mut s, source), [json!(true), json!([50, 350])]);
    let before = undo_steps(&s);
    let read = numbers(&mut s, &format!("{make}, 0.5, 1.5); vc.log([t.startTValue, t.endTValue]);"));
    assert!(near(read[0], 0.5) && near(read[1], 1.5), "{read:?}");
    assert_eq!(undo_steps(&s), before + 1);
    // An end of 0 or none is the end of an open path.
    for (rest, want) in [("0, 0);", [0.0, 2.0]), ("1);", [1.0, 2.0]), ("undefined, 1);", [0.0, 1.0])] {
        s.execute("path.create", &path).unwrap();
        assert_eq!(numbers(&mut s, &format!("{make}, {rest} vc.log([t.startTValue, t.endTValue]);")), want, "{rest}");
    }
    // On a closed path that is a full turn from the start, and a given end is kept.
    let closed = json!({"anchors": [{"x": 50, "y": 50}, {"x": 150, "y": 50}, {"x": 150, "y": 250}, {"x": 50, "y": 250}], "closed": true});
    for (rest, want) in [("1, 0);", [1.0, 1.0]), ("1);", [1.0, 1.0]), ("1, 4);", [1.0, 4.0])] {
        s.execute("path.create", &closed).unwrap();
        assert_eq!(numbers(&mut s, &format!("{make}, {rest} vc.log([t.startTValue, t.endTValue]);")), want, "{rest}");
    }
    // The type a layer's collection makes takes them too.
    s.execute("path.create", &path).unwrap();
    let source = "var d = app.activeDocument, t = d.layers[0].textFrames.pathText(d.pathItems[0], 1, 2); vc.log([t.startTValue, t.endTValue]);";
    assert_eq!(numbers(&mut s, source), [1.0, 2.0]);
}

/// The T values of `pathText` count the segments of the path as the script has it, the ones its
/// point changes just before the call added or took away among them.
#[test]
fn path_text_counts_the_segments_of_the_scripts_point_changes() {
    let mut s = new_doc();
    let path = json!({"anchors": [{"x": 50, "y": 50}, {"x": 150, "y": 50}, {"x": 150, "y": 250}], "closed": false});
    let find = "var d = app.activeDocument, p = d.pathItems[0];";
    s.execute("path.create", &path).unwrap();
    let gone = format!("{find} p.pathPoints[2].remove(); d.textFrames.pathText(p, 1.5);");
    refused(&mut s, &gone, "startTValue must be 0 to 1");
    // A new point lies on the last one until it is moved: here 100 pt to its left.
    let added = format!(
        "{find} var q = p.pathPoints.add(); q.anchor = q.leftDirection = q.rightDirection = [50, 150];\
         var t = d.textFrames.pathText(p, 1, 2.5); vc.log([t.startTValue, t.endTValue]);"
    );
    let read = numbers(&mut s, &added);
    assert!(near(read[0], 1.0) && near(read[1], 2.5), "{read:?}");
}

/// Area type, and a path of 100 pt across and then 200 pt down.
fn base_and_path() -> (Session, NodeId) {
    let mut s = new_doc();
    let base = area_type(&mut s, 300.0);
    let path = json!({"anchors": [{"x": 50, "y": 50}, {"x": 150, "y": 50}, {"x": 150, "y": 250}], "closed": false});
    s.execute("path.create", &path).unwrap();
    (s, base)
}

/// `pathText` with T values and a base frame sets the ends and threads the type in one undo step.
#[test]
fn path_text_with_a_base_frame_takes_its_start_and_end() {
    for (post, place) in [("", 0), (", false", 1)] {
        let (mut s, base) = base_and_path();
        let before = undo_steps(&s);
        let source = format!(
            "var d = app.activeDocument, t = d.textFrames.pathText(d.pathItems[0], 0.5, 1.5, undefined, d.textFrames[0]{post});\
             vc.log([t.startTValue, t.endTValue, t.story.textFrames.length]);"
        );
        let read = numbers(&mut s, &source);
        assert_eq!(read.len(), 3, "{read:?}");
        assert!(near(read[0], 0.5) && near(read[1], 1.5) && near(read[2], 2.0), "{read:?}");
        assert_eq!(undo_steps(&s), before + 1);
        let threads = &s.active().unwrap().doc.text_threads;
        assert_eq!(threads.len(), 1, "{threads:?}");
        assert_eq!(threads[0].iter().position(|id| *id == base), Some(place), "{threads:?}");
    }
}

/// A new frame that cannot be threaded to its base frame is not made: the path is as it was.
#[test]
fn path_text_that_cannot_be_threaded_leaves_the_path() {
    for ends in ["undefined, undefined", "0.5, 1.5"] {
        let (mut s, _) = base_and_path();
        let other = area_type(&mut s, 450.0);
        // A thread that lists the id the new type gets, so the type is in a thread once it is made.
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.text_threads = vec![vec![other, NodeId(doc.peek_next_id())]];
        let (before, mut doc) = (undo_steps(&s), s.active().unwrap().doc.clone());
        let source = format!(
            "var d = app.activeDocument, p = d.pathItems[0], m = '';\
             try {{ d.textFrames.pathText(p, {ends}, undefined, d.textFrames[1]); }} catch (e) {{ m = e.message; }}\
             vc.log(m); vc.log([p.typename, d.pathItems.length, d.textFrames.length]);"
        );
        let out = log(&mut s, &source);
        assert!(out[0].as_str().is_some_and(|m| m.contains("already threaded")), "{ends}: {out:?}");
        assert_eq!(out[1], json!(["PathItem", 1, 2]), "{ends}");
        assert_eq!(undo_steps(&s), before, "{ends}");
        // The id the refused type had is not given out again.
        let after = s.active().unwrap().doc.clone();
        assert_eq!(after.peek_next_id(), doc.peek_next_id() + 1, "{ends}");
        std::sync::Arc::make_mut(&mut doc).raise_next_id(after.peek_next_id());
        assert_eq!(after, doc, "{ends}");
    }
}

#[test]
fn anchor_moves_point_type_in_both_coordinate_systems() {
    let mut s = new_doc();
    let id = point_type(&mut s, 30.0);
    let artboard = "app.coordinateSystem = CoordinateSystem.ARTBOARDCOORDINATESYSTEM;";
    let read = numbers(&mut s, &format!("{FRAME} vc.log(t.anchor);"));
    assert!(read.len() == 2 && near(read[0], 20.0) && near(read[1], 300.0), "{read:?}");
    let read = numbers(&mut s, &format!("{artboard} {FRAME} vc.log(t.anchor);"));
    assert!(read.len() == 2 && near(read[0], 20.0) && near(read[1], 100.0), "{read:?}");
    let was = type_of(&s, id).xf.as_coeffs();
    one_step(&mut s, &format!("{FRAME} t.anchor = [200, 150];"));
    let now = type_of(&s, id).xf.as_coeffs();
    // The document is 400 pt high, and the type keeps its rotation.
    assert!(near(now[4], 200.0) && near(now[5], 250.0), "{now:?}");
    assert_eq!(now[..4], was[..4]);
    no_step(&mut s, &format!("{FRAME} t.anchor = [200, 150]; t.anchor = t.anchor;"));
    one_step(&mut s, &format!("{artboard} {FRAME} t.anchor = [30, 40];"));
    let now = type_of(&s, id).xf.as_coeffs();
    assert!(near(now[4], 30.0) && near(now[5], 40.0), "{now:?}");
    refused(&mut s, &format!("{FRAME} t.anchor = [1];"), "anchor must be an array of two numbers");
    refused(&mut s, &format!("{FRAME} t.locked = true; t.anchor = [1, 2];"), "Cannot edit TextFrame");
}

/// Type outside the group being edited alone does not move.
#[test]
fn anchor_does_not_move_type_outside_the_isolated_group() {
    let mut s = new_doc();
    point_type(&mut s, 0.0);
    let ids = [200, 300].map(|x| made(&s.execute("shape.rectangle", &json!({"x": x, "y": 10, "width": 50, "height": 50})).unwrap()).0);
    let group = made(&s.execute("object.group", &json!({"ids": ids})).unwrap());
    s.execute("object.isolate", &json!({"id": group.0})).unwrap();
    refused(&mut s, &format!("{FRAME} t.anchor = [1, 2];"), "Cannot select TextFrame");
}

#[test]
fn matrix_maps_the_types_own_space_to_script_coordinates() {
    let mut s = new_doc();
    let values = "var m = t.matrix; vc.log([m.mValueA, m.mValueB, m.mValueC, m.mValueD, m.mValueTX, m.mValueTY]);";
    let artboard = "app.coordinateSystem = CoordinateSystem.ARTBOARDCOORDINATESYSTEM;";
    let check = |s: &mut Session, source: &str, want: [f64; 6]| {
        let got = numbers(s, source);
        assert_eq!(got.len(), 6);
        for (g, w) in got.iter().zip(want) {
            assert!(near(*g, w), "{source}: {got:?} {want:?}");
        }
    };
    point_type(&mut s, 0.0);
    check(&mut s, &format!("{FRAME} {values}"), [1.0, 0.0, 0.0, 1.0, 20.0, 300.0]);
    check(&mut s, &format!("{artboard} {FRAME} {values}"), [1.0, 0.0, 0.0, 1.0, 20.0, 100.0]);
    // A quarter turn clockwise: the baseline runs down, and up is to the right.
    point_type(&mut s, 90.0);
    check(&mut s, &format!("{FRAME} {values}"), [0.0, -1.0, 1.0, 0.0, 20.0, 300.0]);
    check(&mut s, &format!("{artboard} {FRAME} {values}"), [0.0, 1.0, -1.0, 0.0, 20.0, 100.0]);
    assert_eq!(log(&mut s, &format!("{FRAME} vc.log(t.matrix.typename);")), [json!("Matrix")]);
}

/// The anchor of type in perspective is where the type is drawn, and it has no matrix.
#[test]
fn anchor_of_type_in_perspective_is_where_it_is_drawn() {
    let mut s = new_doc();
    let id = point_type(&mut s, 0.0);
    s.execute("perspective.grid.preset", &json!({"kind": 2})).unwrap();
    s.execute("perspective.attach", &json!({"ids": [id.0], "plane": "right"})).unwrap();
    // Draws the flat (20, 100) at (22 / 1.1, 132 / 1.1) = (20, 120).
    let map = Homography([[1.0, 0.0, 2.0], [0.0, 1.0, 32.0], [0.005, 0.0, 1.0]]);
    {
        let doc = std::sync::Arc::make_mut(&mut s.doc_mut().unwrap().doc);
        doc.node_mut(id).unwrap().extras_mut().perspective.as_deref_mut().unwrap().projection = Some(map.to_array());
    }
    let read = numbers(&mut s, &format!("{FRAME} vc.log(t.anchor);"));
    assert!(read.len() == 2 && near(read[0], 20.0) && near(read[1], 280.0), "{read:?}");
    one_step(&mut s, &format!("{FRAME} t.anchor = [200, 150];"));
    let flat = type_of(&s, id).xf * craft_geom::Point::ZERO;
    let at = s.active().unwrap().doc.node(id).unwrap().projection().expect("the type is in perspective").apply(flat).unwrap();
    assert!(near(at.x, 200.0) && near(at.y, 250.0), "{at:?}");
    let read = numbers(&mut s, &format!("{FRAME} vc.log(t.anchor);"));
    assert!(read.len() == 2 && near(read[0], 200.0) && near(read[1], 150.0), "{read:?}");
    refused(&mut s, &format!("{FRAME} t.matrix;"), "the type is in perspective and has no matrix");
}
