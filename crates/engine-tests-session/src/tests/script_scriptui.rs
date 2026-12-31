//! ScriptUI dialogs in a script: the description the engine checks and lays out, the `window`
//! answers a run with nobody to ask takes from `answers`, the wait in the app, Stop, and the
//! report's `dialogs`.

use serde_json::{Value, json};
use vectorcraft_js::{Data, HostError};

use crate::script::files::PickAnswer;
use crate::script::scriptui::{self, MAX_CONTROLS, MAX_DEPTH, MAX_DRAW_OPS, MAX_EXTENT, MAX_PATH_POINTS, MAX_TEXT_BYTES, UiShape};
use crate::script::{DialogAnswer, ScriptUiDialog, UiEvent, UiKind, UiValue};
use crate::*;

/// One open document with one rectangle.
fn one_doc() -> Session {
    let mut s = Session::new();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    s
}

fn art(s: &Session) -> (String, usize) {
    let d = &s.documents()[0];
    (format!("{:?}", d.doc.layers), d.history.undo.len())
}

fn headless(s: &mut Session, source: &str, answers: Value) -> Result<Value> {
    s.execute("script.run", &json!({"source": source, "name": "w.js", "answers": answers}))
}

/// A run in the app of `source`, one slice in.
fn framed(s: &mut Session, source: &str) {
    s.script_frames = true;
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "w.js"})).unwrap()["running"], true);
    assert!(s.script_pump().is_none());
}

/// Pumps the run in the app until it ends or waits at a ScriptUI dialog (`None`).
fn pump(s: &mut Session) -> Option<Result<Value>> {
    for _ in 0..10_000 {
        if s.script_window().is_some() {
            return None;
        }
        if let Some(r) = s.script_pump() {
            return Some(r);
        }
    }
    panic!("the run neither ended nor waited");
}

fn window(steps: Value) -> Value {
    json!([{"kind": "window", "value": steps}])
}

const EDIT: &str = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5});";

/// A dialog with a field, a check box, a slider, a list and OK and Cancel.
const FORM: &str = "var w = new Window('dialog', 'Settings'); var g = w.add('group'); \
    g.add('statictext', undefined, 'Name:'); var name = g.add('edittext', undefined, 'first', {name: 'name'}); \
    var bold = w.add('checkbox', undefined, 'Bold'); var size = w.add('slider', undefined, 5, 0, 10); size.name = 'size'; \
    var pick = w.add('dropdownlist', undefined, ['a', 'b', 'c']); pick.name = 'pick'; \
    var ok = w.add('button', undefined, 'OK'); w.add('button', undefined, 'Cancel');";

#[test]
fn a_run_with_nobody_to_ask_takes_the_steps_of_its_window_answer() {
    let mut s = one_doc();
    let source = format!(
        "{EDIT} {FORM} bold.onClick = function () {{ name.text = 'bolded'; }}; var r = w.show(); vc.log([r, name.text, bold.value, size.value, pick.selection.text]);"
    );
    let steps = json!([
        {"control": "Bold", "event": "click"},
        {"control": "size", "event": "change", "value": 99},
        {"control": "pick", "event": "change", "value": 2},
        {"control": "OK", "event": "click"},
    ]);
    let r = headless(&mut s, &source, window(steps)).unwrap();
    assert_eq!(r["log"], json!([[1, "bolded", true, 10, "c"]]), "the slider's value is clamped to its range: {r}");
    assert_eq!(r["dialogs"], json!([{"kind": "window", "title": "Settings", "controls": 8, "events": 4, "answer": 1}]));
    let cancel = headless(&mut s, &format!("{FORM} vc.log(w.show());"), window(json!([{"control": "Cancel", "event": "click"}]))).unwrap();
    assert_eq!(cancel["log"], json!([2]));
    let closed = headless(&mut s, &format!("{FORM} vc.log(w.show());"), window(json!([{"event": "close"}]))).unwrap();
    assert_eq!(closed["log"], json!([0]));
}

#[test]
fn a_dialog_from_a_resource_specification_takes_the_steps_of_its_window_answer() {
    let mut s = one_doc();
    let source = "var w = new Window(\"dialog { text: 'Settings', \
        g: Group { label: StaticText { text: 'Name:' }, field: EditText { text: 'first', properties: {name: 'field'} } }, \
        ok: Button { text: 'OK' } }\"); vc.log([w.show(), w.g.field.text]);";
    let steps = json!([{"control": "field", "event": "change", "value": "typed"}, {"control": "OK", "event": "click"}]);
    let r = headless(&mut s, source, window(steps)).unwrap();
    assert_eq!(r["log"], json!([[1, "typed"]]), "{r}");
    assert_eq!(r["dialogs"][0]["title"], "Settings");
    assert_eq!(r["dialogs"][0]["controls"], 4);
}

#[test]
fn a_dialog_a_handler_opens_is_listed_after_the_window_that_opened_it() {
    let mut s = one_doc();
    let source = format!("{FORM} bold.onClick = function () {{ alert('Bolded'); }}; vc.log(w.show());");
    let answers = json!([
        {"kind": "window", "value": [{"control": "Bold", "event": "click"}, {"control": "OK", "event": "click"}]},
        {"kind": "alert", "value": "ok"},
    ]);
    let r = headless(&mut s, &source, answers).unwrap();
    assert_eq!(r["log"], json!([1]));
    assert_eq!(r["dialogCount"], 2);
    assert_eq!(r["dialogs"][0], json!({"kind": "window", "title": "Settings", "controls": 8, "events": 2, "answer": 1}), "{r}");
    assert_eq!((&r["dialogs"][1]["kind"], &r["dialogs"][1]["message"]), (&json!("alert"), &json!("Bolded")), "{r}");
}

#[test]
fn a_missing_wrong_or_unused_step_ends_the_run_and_rolls_it_back() {
    let mut s = one_doc();
    let before = art(&s);
    let source = format!("{EDIT} {FORM} try {{ w.show(); }} catch (e) {{ vc.log('caught'); }}");
    for (given, says) in [
        (json!([]), "`answers` has no answer left for this dialog"),
        (json!([{"kind": "alert", "value": "ok"}]), "is for alert, not window"),
        (window(json!([])), "has no step left"),
        (window(json!([{"control": "Nothing", "event": "click"}])), "the dialog has no control named Nothing"),
        (window(json!([{"control": "Name:", "event": "click"}])), "cannot be clicked"),
        (window(json!([{"control": "pick", "event": "change", "value": 3}])), "has no item 3"),
        (window(json!([{"control": "OK", "event": "click"}, {"event": "close"}])), "has 1 step the dialog did not use"),
        (window(json!([{"control": "OK", "event": "click"}, {"event": "close"}, {"event": "close"}])), "has 2 steps the dialog did not use"),
    ] {
        let e = headless(&mut s, &source, given.clone()).unwrap_err().to_string();
        assert!(e.contains(says), "{given}: {e}");
        assert_eq!(art(&s), before, "{given}");
        let report = s.script_report().unwrap();
        assert_eq!(report["log"], json!([]), "a missing answer cannot be caught: {report}");
        assert_eq!(report["dialogs"][0]["answer"], "missing", "{report}");
    }
}

#[test]
fn a_step_names_a_control_by_its_text_only_when_it_has_no_name() {
    let mut s = one_doc();
    let source = "var w = new Window('dialog'); \
        var named = w.add('button', undefined, 'Apply', {name: 'apply'}); named.onClick = function () { vc.log('named'); }; \
        var plain = w.add('button', undefined, 'Apply'); plain.onClick = function () { vc.log('plain'); }; \
        w.add('button', undefined, 'OK'); w.show();";
    let steps = window(json!([{"control": "Apply", "event": "click"}, {"control": "apply", "event": "click"}, {"control": "OK", "event": "click"}]));
    headless(&mut s, source, steps).unwrap();
    assert_eq!(s.script_report().unwrap()["log"], json!(["plain", "named"]));
    let go = "var w = new Window('dialog'); w.add('button', undefined, 'Go', {name: 'go'}); w.show();";
    let e = headless(&mut s, go, window(json!([{"control": "Go", "event": "click"}]))).unwrap_err().to_string();
    assert!(e.contains("the dialog has no control named Go"), "{e}");
    let help = "var w = new Window('dialog'); w.add('button', undefined, 'Help').onClick = function () { vc.log('help'); }; w.show();";
    let e = headless(&mut s, help, window(json!([{"control": "", "event": "click"}]))).unwrap_err().to_string();
    assert!(e.contains("the dialog has no control named"), "an empty step names no control without a name: {e}");
    let blank = "var w = new Window('dialog'); w.add('button', undefined, 'Help').onClick = function () { vc.log('help'); }; \
        w.add('button', undefined, '').onClick = function () { vc.log('blank'); }; w.add('button', undefined, 'OK'); w.show();";
    headless(&mut s, blank, window(json!([{"control": "", "event": "click"}, {"control": "OK", "event": "click"}]))).unwrap();
    assert_eq!(s.script_report().unwrap()["log"], json!(["blank"]), "an empty step names the unnamed control whose text is empty");
}

#[test]
fn window_answers_that_do_not_parse_are_refused_before_the_run() {
    let mut s = one_doc();
    let bad = |i: usize| format!("`answers[0]` has a step {i} that is not a valid click, change or close");
    for (steps, says) in [
        (json!("click"), "`answers[0]` is a window's answer, whose `value` must be a list of steps".to_string()),
        (json!([1]), bad(0)),
        (json!([{"event": "close"}, {"event": "tap", "control": "OK"}]), bad(1)),
        (json!([{"event": "click"}]), bad(0)),
        (json!([{"event": "click", "control": "OK", "value": 1}]), bad(0)),
        (json!([{"event": "change", "control": "x"}]), bad(0)),
        (json!([{"event": "change", "control": "x", "value": [1]}]), bad(0)),
        (json!([{"event": "change", "control": "x".repeat(MAX_TEXT_BYTES + 1), "value": 1}]), bad(0)),
        (json!([{"event": "close", "control": "x"}]), bad(0)),
        (json!([{"event": "close", "extra": 1}]), bad(0)),
    ] {
        let e = headless(&mut s, "1", window(steps.clone())).unwrap_err().to_string();
        assert!(e.contains(&says), "{steps}: {e}");
    }
}

#[test]
fn a_framed_run_waits_at_show_and_runs_each_handler_with_the_persons_events() {
    let mut s = one_doc();
    let undo_before = art(&s).1;
    framed(
        &mut s,
        &format!("{EDIT} {FORM} bold.onClick = function () {{ size.enabled = !bold.value; }}; var r = w.show(); vc.log([r, name.text, size.value]);"),
    );
    let d = s.script_window().expect("show waits");
    assert_eq!(d.title(), "Settings");
    assert_eq!(d.nodes.len(), 9);
    assert_eq!((d.nodes[3].kind, d.nodes[3].text.as_str()), (UiKind::EditText, "first"));
    let bold = d.find("Bold").unwrap();
    let size = d.find("size").unwrap();
    assert!(s.script_window_answer(UiEvent::Click(d.find("Name:").unwrap())).is_err(), "static text takes no click");
    assert!(s.script_window_answer(UiEvent::Change(3, UiValue::Text("x".repeat(MAX_TEXT_BYTES + 1)))).is_err());
    assert!(s.script_window_answer(UiEvent::Click(99)).is_err());
    s.script_window_answer(UiEvent::Click(bold)).unwrap();
    assert!(s.script_window_answer(UiEvent::Close).is_err(), "nothing waits until the run goes on");
    assert!(pump(&mut s).is_none());
    let d = s.script_window().unwrap();
    assert!(d.nodes[bold].checked);
    assert!(!d.nodes[size].enabled, "the handler disabled the slider");
    assert!(s.script_window_answer(UiEvent::Change(size, UiValue::Number(3.0))).is_err(), "a disabled control takes no events");
    s.script_window_answer(UiEvent::Change(3, UiValue::Text("Ann".into()))).unwrap();
    assert!(pump(&mut s).is_none());
    s.script_window_answer(UiEvent::Click(d.default_element.unwrap())).unwrap();
    let r = pump(&mut s).unwrap().unwrap();
    assert_eq!(r["log"], json!([[1, "Ann", 5]]));
    assert_eq!(r["dialogs"][0]["events"], 3);
    assert_eq!(art(&s).1, undo_before + 1, "a finished run is one undo step");
    assert_eq!(s.documents()[0].history.undo.last().unwrap().label, "Run Script");
}

#[test]
fn an_unused_step_after_a_handler_threw_ends_the_run_and_rolls_it_back() {
    let mut s = one_doc();
    let before = art(&s);
    let source = format!(
        "{EDIT} var w = new Window('dialog'); var f = w.add('button', undefined, 'Fail'); f.onClick = function () {{ throw new Error('boom'); }}; \
         try {{ w.show(); }} catch (e) {{ vc.log('caught'); }}"
    );
    let steps = window(json!([{"control": "Fail", "event": "click"}, {"event": "close"}]));
    let e = headless(&mut s, &source, steps).unwrap_err().to_string();
    assert!(e.contains("has 1 step the dialog did not use"), "{e}");
    assert_eq!(art(&s), before, "the run is rolled back");
}

#[test]
fn a_list_index_written_as_a_whole_float_is_an_index_and_a_fraction_is_refused() {
    let mut s = one_doc();
    let source = format!("{FORM} vc.log([w.show(), pick.selection.text]);");
    let r = headless(&mut s, &source, window(json!([{"control": "pick", "event": "change", "value": 1.0}, {"control": "OK", "event": "click"}])))
        .unwrap();
    assert_eq!(r["log"], json!([[1, "b"]]));
    let e = headless(&mut s, &source, window(json!([{"control": "pick", "event": "change", "value": 1.5}]))).unwrap_err().to_string();
    assert!(e.contains("a list's `value` must be an item index or null"), "{e}");
}

#[test]
fn a_progress_bar_s_fraction_stays_finite_over_the_widest_range() {
    let bar = |min: f64, max: f64, value: f64| {
        let n =
            with(with(with(node("progressbar", 0.0), "minvalue", Data::Number(min)), "maxvalue", Data::Number(max)), "value", Data::Number(value));
        scriptui::parse(&description(vec![node("dialog", -1.0), n])).unwrap().nodes[1].fraction()
    };
    assert_eq!(bar(-1e308, 1e308, 1e308), 1.0);
    assert_eq!(bar(-1e308, 1e308, -1e308), 0.0);
    assert_eq!(bar(-1e308, 1e308, 0.0), 0.5);
    assert_eq!(bar(0.0, 10.0, 3.0), 0.3);
    assert_eq!(bar(5.0, 5.0, 5.0), 0.0, "an empty range shows nothing done");
}

#[test]
fn stop_while_show_waits_ends_the_run_and_rolls_it_back() {
    let mut s = one_doc();
    let before = art(&s);
    framed(&mut s, &format!("{EDIT} {FORM} w.show(); vc.log('after');"));
    assert!(s.script_window().is_some());
    assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
    assert_eq!(s.script_window(), None, "a run asked to stop no longer waits");
    assert!(s.script_window_answer(UiEvent::Close).is_err());
    assert!(s.script_pump().unwrap().is_err());
    let report = s.script_report().unwrap();
    assert_eq!((report["kind"].as_str(), &report["log"]), (Some("stopped"), &json!([])), "{report}");
    assert_eq!(report["dialogs"][0]["answer"], "stop");
    assert_eq!(art(&s), before);
    framed(&mut s, &format!("{EDIT} {FORM} w.show();"));
    assert!(s.script_abandon(), "quitting while a dialog waits abandons the run");
    assert_eq!(art(&s), before);
}

#[test]
fn a_handler_that_loops_ends_the_run_at_its_fuel_and_rolls_it_back() {
    let mut s = one_doc();
    let before = art(&s);
    let source = format!("{EDIT} {FORM} bold.onClick = function () {{ for (;;) {{}} }}; w.show();");
    let e = headless(&mut s, &source, window(json!([{"control": "Bold", "event": "click"}]))).unwrap_err().to_string();
    assert!(e.contains("limit") || e.contains("fuel") || e.contains("instructions"), "{e}");
    assert_eq!(art(&s), before);
    assert_eq!(s.script_report().unwrap()["dialogs"][0]["answer"], "error");
}

#[test]
fn a_show_in_a_callback_throws_in_the_app() {
    let mut s = one_doc();
    s.script_frames = true;
    let source = "var w = new Window('dialog'); w.add('button', undefined, 'OK'); var e = ''; try { [1].forEach(function () { w.show(); }); } catch (x) { e = x.message; } vc.log(e);";
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "w.js"})).unwrap()["running"], true);
    let r = pump(&mut s).expect("show does not wait in a callback").unwrap();
    assert!(r["log"][0].as_str().unwrap().contains("cannot open inside a callback"), "{r}");
}

/// A handler that `notify` runs while no dialog is showing may show one: with nobody to ask it takes
/// a window answer, and in the app the run waits for the person.
#[test]
fn a_show_in_a_handler_notify_runs_waits_in_the_app_and_takes_an_answer_with_nobody_to_ask() {
    let source = "var b = new Window('dialog').add('button', undefined, 'Go'); var r = ''; \
        b.onClick = function () { var d = new Window('dialog'); d.add('button', undefined, 'OK'); r = d.show(); }; \
        b.notify(); vc.log(r);";
    let mut s = one_doc();
    let r = headless(&mut s, source, window(json!([{"control": "OK", "event": "click"}]))).unwrap();
    assert_eq!(r["log"], json!([1]), "{r}");
    let mut s = one_doc();
    s.script_frames = true;
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "w.js"})).unwrap()["running"], true);
    assert!(pump(&mut s).is_none(), "the handler's show() waits");
    s.script_window_answer(UiEvent::Click(1)).unwrap();
    assert_eq!(pump(&mut s).expect("the run ended").unwrap()["log"], json!([1]));
}

/// A click whose handler asks and picks a file, with the dialog open under both.
#[test]
fn a_dialog_s_handler_waits_at_its_own_questions_in_the_app() {
    let mut s = one_doc();
    s.script_frames = true;
    let source = "var w = new Window('dialog'); var b = w.add('button', undefined, 'Pick'); w.add('button', undefined, 'OK'); \
        b.onClick = function () { b.text = [confirm('Sure?'), File.openDialog('p')].join('/'); }; vc.log([w.show(), b.text]);";
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "w.js"})).unwrap()["running"], true);
    assert!(pump(&mut s).is_none());
    s.script_window_answer(UiEvent::Click(1)).unwrap();
    for _ in 0..10_000 {
        if s.script_dialog().is_some() {
            break;
        }
        assert!(s.script_pump().is_none());
    }
    assert!(s.script_window().is_none(), "the dialog takes no event while its handler waits");
    assert!(s.script_window_answer(UiEvent::Click(2)).is_err());
    assert!(s.script_answer(DialogAnswer::Confirm(true)));
    for _ in 0..10_000 {
        if s.script_picker().is_some() {
            break;
        }
        assert!(s.script_pump().is_none());
    }
    assert!(s.script_pick(PickAnswer::Deny));
    assert!(pump(&mut s).is_none(), "the dialog waits again");
    s.script_window_answer(UiEvent::Click(2)).unwrap();
    assert_eq!(pump(&mut s).expect("the run ended").unwrap()["log"], json!([[1, "true/"]]));
}

fn node(kind: &str, parent: f64) -> Data {
    Data::Object(vec![
        ("kind".into(), Data::String(kind.into())),
        ("parent".into(), Data::Number(parent)),
        ("name".into(), Data::String(String::new())),
        ("text".into(), Data::String("t".into())),
        ("enabled".into(), Data::Bool(true)),
        ("visible".into(), Data::Bool(true)),
    ])
}

fn description(nodes: Vec<Data>) -> Data {
    Data::Object(vec![
        ("nodes".into(), Data::Array(nodes)),
        ("defaultElement".into(), Data::Number(-1.0)),
        ("cancelElement".into(), Data::Number(-1.0)),
    ])
}

fn with(n: Data, name: &str, value: Data) -> Data {
    let Data::Object(mut fields) = n else { panic!("a node is an object") };
    fields.retain(|(k, _)| k != name);
    fields.push((name.into(), value));
    Data::Object(fields)
}

fn refused(d: &Data) -> String {
    match scriptui::parse(d) {
        Err(HostError::Type(m) | HostError::Range(m) | HostError::Error(m)) => m,
        other => panic!("not refused: {other:?}"),
    }
}

/// A path part as the description gives it.
fn part(kind: &str, numbers: &[f64]) -> Data {
    Data::Array(
        std::iter::once(Data::String(kind.into())).chain(numbers.iter().map(|n| if n.is_nan() { Data::Null } else { Data::Number(*n) })).collect(),
    )
}

fn solid(rgba: [f64; 4]) -> Data {
    Data::Object(vec![("type".into(), Data::String("solid".into())), ("color".into(), Data::Array(rgba.map(Data::Number).to_vec()))])
}

fn op(kind: &str, path: Vec<Data>) -> Data {
    Data::Object(vec![("op".into(), Data::String(kind.into())), ("paint".into(), solid([0.0, 0.0, 0.0, 1.0])), ("path".into(), Data::Array(path))])
}

fn fill(path: Vec<Data>) -> Data {
    op("fill", path)
}

/// A `graphics` part whose `onDraw` drew `ops`, with the control drawn after the first `control`.
fn drawn(ops: Vec<Data>, control: f64) -> Data {
    let drawing = Data::Object(vec![("ops".into(), Data::Array(ops)), ("control".into(), Data::Number(control)), ("error".into(), Data::Null)]);
    Data::Object(vec![("drawing".into(), drawing)])
}

/// The area the pieces of node 1's first drawn shape cover, and whether they cover `point`.
fn filled(g: Data, point: [f32; 2]) -> (f32, bool) {
    let sized = with(with(node("group", 0.0), "size", Data::Array(vec![Data::Number(40.0), Data::Number(30.0)])), "graphics", g);
    let d = scriptui::parse(&description(vec![node("dialog", -1.0), sized])).unwrap();
    let drawing = d.nodes[1].graphics.as_ref().and_then(|g| g.drawing.clone()).unwrap();
    let Some(UiShape::Fill { pieces, .. }) = drawing.shapes.first() else { panic!("no fill: {drawing:?}") };
    let mut area = 0.0;
    let mut inside = false;
    for p in pieces {
        let twice: f32 = (0..p.len()).map(|k| p[k][0] * p[(k + 1) % p.len()][1] - p[(k + 1) % p.len()][0] * p[k][1]).sum();
        area += twice.abs() / 2.0;
        let (lo, hi) = (p.iter().map(|q| q[1]).fold(f32::MAX, f32::min), p.iter().map(|q| q[1]).fold(f32::MIN, f32::max));
        if point[1] > lo && point[1] < hi {
            let t = (point[1] - lo) / (hi - lo);
            let (left, right) = (p[0][0] + (p[3][0] - p[0][0]) * t, p[1][0] + (p[2][0] - p[1][0]) * t);
            inside |= point[0] > left && point[0] < right;
        }
    }
    (area, inside)
}

#[test]
fn a_filled_path_covers_its_area_by_the_nonzero_rule() {
    let square = |x: f64, y: f64, s: f64, clockwise: bool| {
        let mut corners = [(x, y), (x + s, y), (x + s, y + s), (x, y + s)];
        if !clockwise {
            corners.reverse();
        }
        corners.iter().enumerate().map(|(k, (a, b))| part(if k == 0 { "moveto" } else { "lineto" }, &[*a, *b])).collect::<Vec<_>>()
    };
    let (one, _) = filled(drawn(vec![fill(square(0.0, 0.0, 10.0, true))], -1.0), [5.0, 5.0]);
    let mut overlap = square(0.0, 0.0, 10.0, true);
    overlap.extend(square(5.0, 5.0, 10.0, true));
    let (union, middle) = filled(drawn(vec![fill(overlap)], -1.0), [7.0, 7.0]);
    assert!(union > one && union < 2.0 * one && middle, "overlapping figures turning the same way cover their union: {union}");
    let mut holed = square(0.0, 0.0, 10.0, true);
    holed.extend(square(3.0, 3.0, 4.0, false));
    let (ring, hole) = filled(drawn(vec![fill(holed)], -1.0), [5.0, 5.0]);
    assert!(ring < one && !hole, "a figure turning the other way cuts a hole: {ring}");
    let star: Vec<Data> = [(10.0, 0.0), (16.0, 20.0), (0.0, 7.0), (20.0, 7.0), (4.0, 20.0)]
        .iter()
        .enumerate()
        .map(|(k, (a, b))| part(if k == 0 { "moveto" } else { "lineto" }, &[*a, *b]))
        .collect();
    let (_, centre) = filled(drawn(vec![fill(star)], -1.0), [10.0, 10.0]);
    assert!(centre, "the middle of a path that crosses itself twice around is filled");
    let (whole, _) = filled(drawn(vec![fill(vec![part("rect", &[10.0, 10.0, f64::NAN, f64::NAN])])], -1.0), [20.0, 20.0]);
    assert!((whole - 30.0 * 20.0).abs() < 0.5, "a rectangle without a size reaches to the control's edges: {whole}");
}

#[test]
fn a_drawing_s_colors_fonts_and_sizes_are_checked() {
    let dialog = node("dialog", -1.0);
    let with_g = |g: Data| description(vec![dialog.clone(), with(node("button", 0.0), "graphics", g)]);
    let bad_color = Data::Object(vec![("background".into(), solid([2.0, 0.0, 0.0, 1.0]))]);
    assert!(refused(&with_g(bad_color)).contains("outside 0 to 1"));
    let unknown = Data::Object(vec![("background".into(), Data::Object(vec![("type".into(), Data::String("gradient".into()))]))]);
    assert!(refused(&with_g(unknown)).contains("does not exist"));
    let big_font = Data::Object(vec![(
        "font".into(),
        Data::Object(vec![
            ("name".into(), Data::String("x".into())),
            ("style".into(), Data::String("BOLD".into())),
            ("size".into(), Data::Number(1e9)),
        ]),
    )]);
    assert!(refused(&with_g(big_font)).contains("font size"));
    let long: Vec<Data> = (0..=MAX_PATH_POINTS).map(|k| part("lineto", &[k as f64, 0.0])).collect();
    assert!(refused(&with_g(drawn(vec![fill(long)], -1.0))).contains("points"));
    let many: Vec<Data> = (0..=MAX_DRAW_OPS).map(|_| fill(vec![part("moveto", &[0.0, 0.0])])).collect();
    assert!(refused(&with_g(drawn(many, -1.0))).contains("operations"));
    let big = with(
        node("statictext", 0.0),
        "graphics",
        Data::Object(vec![(
            "font".into(),
            Data::Object(vec![
                ("name".into(), Data::String("x".into())),
                ("style".into(), Data::String("REGULAR".into())),
                ("size".into(), Data::Number(24.0)),
            ]),
        )]),
    );
    let d = scriptui::parse(&description(vec![dialog.clone(), node("statictext", 0.0), big])).unwrap();
    assert!(d.nodes[2].rect.w > d.nodes[1].rect.w && d.nodes[2].rect.h > d.nodes[1].rect.h, "a larger font makes static text larger");
}

#[test]
fn an_on_draw_that_throws_is_reported_and_the_dialog_still_runs() {
    let mut s = one_doc();
    let source = "var w = new Window('dialog', 'Draw'); var c = w.add('checkbox', undefined, 'Bold'); w.add('button', undefined, 'OK'); \
        c.onDraw = function () { throw new Error('broken brush'); }; var r = w.show(); vc.log([r, c.value]);";
    let r = headless(&mut s, source, window(json!([{"control": "Bold", "event": "click"}, {"control": "OK", "event": "click"}]))).unwrap();
    assert_eq!(r["log"], json!([[1, true]]));
    let errors = &r["dialogs"][0]["drawErrors"];
    assert_eq!(errors.as_array().map(Vec::len), Some(1), "the same error is kept once: {r}");
    assert!(errors[0].as_str().is_some_and(|e| e.contains("broken brush") && e.contains("Bold")), "{errors}");
    for given in [json!([]), json!([{"kind": "alert", "value": "ok"}])] {
        assert!(headless(&mut s, source, given.clone()).is_err(), "{given}");
        let report = s.script_report().unwrap();
        let errors = &report["dialogs"][0]["drawErrors"];
        assert!(errors[0].as_str().is_some_and(|e| e.contains("broken brush")), "a dialog without an answer keeps its error: {given}: {report}");
    }
    let quiet = headless(&mut s, &format!("{FORM} vc.log(w.show());"), window(json!([{"event": "close"}]))).unwrap();
    assert!(quiet["dialogs"][0].get("drawErrors").is_none(), "{quiet}");
}

#[test]
fn a_text_color_or_font_on_a_control_that_does_not_draw_it_is_reported() {
    let mut s = one_doc();
    let source = "var w = new Window('dialog', 'Style'); var t = w.add('statictext', undefined, 'Shown'); var b = w.add('button', undefined, 'OK'); \
        t.graphics.font = ScriptUI.newFont('x', 'BOLD', 20); \
        b.graphics.foregroundColor = b.graphics.newPen(b.graphics.PenType.SOLID_COLOR, [1, 0, 0]); \
        b.graphics.backgroundColor = b.graphics.newBrush(b.graphics.BrushType.SOLID_COLOR, [0, 1, 0]); \
        var e = w.add('edittext', undefined, 'x', {name: 'field'}); e.graphics.backgroundColor = e.graphics.newBrush(e.graphics.BrushType.SOLID_COLOR, [0, 1, 0]); \
        var h = w.add('group'); h.visible = false; var ht = h.add('statictext', undefined, 'Hidden'); ht.graphics.font = ScriptUI.newFont('x', 'BOLD', 20); \
        var hb = h.add('button', undefined, 'Away'); hb.graphics.foregroundColor = hb.graphics.newPen(hb.graphics.PenType.SOLID_COLOR, [1, 0, 0]); \
        vc.log(w.show());";
    let r = headless(&mut s, source, window(json!([{"control": "OK", "event": "click"}]))).unwrap();
    let errors = &r["dialogs"][0]["drawErrors"];
    let has = |what: &str, about: &str| {
        errors.as_array().is_some_and(|a| a.iter().any(|e| e.as_str().is_some_and(|e| e.contains(what) && e.contains(about))))
    };
    assert_eq!(errors.as_array().map(Vec::len), Some(3), "nothing is noted for the controls of the hidden group: {r}");
    assert!(has("OK", "text color"), "the button's text color: {errors}");
    assert!(has("field", "background"), "the field's background: {errors}");
    assert!(has("Shown", "interface's face"), "the static text's font family: {errors}");
}

#[test]
fn a_description_out_of_order_too_large_too_deep_or_too_long_is_refused() {
    let dialog = node("dialog", -1.0);
    assert!(refused(&description(vec![])).contains("has no dialog"));
    assert!(refused(&description(vec![node("group", -1.0)])).contains("does not start with the dialog"));
    assert!(refused(&description(vec![dialog.clone(), node("button", 2.0), node("group", 0.0)])).contains("before its container"));
    assert!(refused(&description(vec![dialog.clone(), node("button", 1.0)])).contains("before its container"), "a control cannot hold itself");
    assert!(refused(&description(vec![dialog.clone(), node("button", 0.0), node("button", 1.0)])).contains("holds none"));
    assert!(refused(&description(vec![dialog.clone(), node("dialog", 0.0)])).contains("before its container"));
    let many: Vec<Data> = std::iter::once(dialog.clone()).chain((0..=MAX_CONTROLS).map(|_| node("button", 0.0))).collect();
    assert!(refused(&description(many)).contains(&format!("at most {MAX_CONTROLS} controls")));
    let deep: Vec<Data> = std::iter::once(dialog.clone()).chain((0..=MAX_DEPTH).map(|k| node("group", k as f64))).collect();
    assert!(refused(&description(deep)).contains(&format!("at most {MAX_DEPTH} deep")));
    let long = with(node("statictext", 0.0), "text", Data::String("x".repeat(MAX_TEXT_BYTES + 1)));
    assert!(refused(&description(vec![dialog.clone(), long])).contains("longer than 16 KiB"));
    let slider = with(with(node("slider", 0.0), "minvalue", Data::Number(5.0)), "maxvalue", Data::Number(1.0));
    assert!(refused(&description(vec![dialog.clone(), slider])).contains("minvalue is larger"));
    let nan = with(node("button", 0.0), "bounds", Data::Array(vec![Data::Number(0.0), Data::Number(f64::NAN), Data::Number(1.0), Data::Number(1.0)]));
    assert!(refused(&description(vec![dialog.clone(), nan])).contains("not a number"));
    let orient = with(dialog.clone(), "orientation", Data::String("diagonal".into()));
    assert!(refused(&description(vec![orient])).contains("row, column or stack"));
    let align = with(node("button", 0.0), "alignment", Data::String("sideways".into()));
    assert!(refused(&description(vec![dialog, align])).contains("no alignment sideways"));
}

#[test]
fn sizes_and_places_are_clamped_and_the_layout_follows_the_containers() {
    let dialog = with(with(node("dialog", -1.0), "orientation", Data::String("column".into())), "margins", Data::Array(vec![Data::Number(10.0); 4]));
    let row = with(with(node("group", 0.0), "orientation", Data::String("row".into())), "spacing", Data::Number(5.0));
    let a = with(node("button", 1.0), "size", Data::Array(vec![Data::Number(100.0), Data::Number(20.0)]));
    let b = with(node("button", 1.0), "size", Data::Array(vec![Data::Number(50.0), Data::Number(30.0)]));
    let huge =
        with(node("statictext", 0.0), "bounds", Data::Array(vec![Data::Number(-1e12), Data::Number(0.0), Data::Number(1e12), Data::Number(1e300)]));
    let d: ScriptUiDialog = scriptui::parse(&description(vec![dialog, row, a, b, huge])).unwrap();
    assert_eq!((d.nodes[1].rect.w, d.nodes[1].rect.h), (155.0, 30.0), "a row adds widths and spacing, and takes the tallest height");
    assert_eq!((d.nodes[2].rect.x, d.nodes[3].rect.x), (10.0, 115.0));
    assert_eq!(d.nodes[2].rect.y, 15.0, "a shorter control is centered in its row");
    for n in &d.nodes {
        for v in [n.rect.x, n.rect.y, n.rect.w, n.rect.h] {
            assert!(v.is_finite() && v.abs() <= MAX_EXTENT, "{:?}", n.rect);
        }
    }
    let (w, h) = d.size();
    assert!(w <= MAX_EXTENT && h <= MAX_EXTENT);
}

#[test]
fn characters_reserve_the_width_of_an_edit_field_or_a_static_text() {
    let pair = |w: f64, h: f64| Data::Array(vec![Data::Number(w), Data::Number(h)]);
    let text = |kind: &str, t: &str| with(node(kind, 0.0), "text", Data::String(t.into()));
    let field = with(text("edittext", "Sample"), "characters", Data::Number(35.0));
    let plain = text("edittext", "Sample");
    let label = with(text("statictext", "Hi"), "characters", Data::Number(10.0));
    let sized = with(with(text("edittext", "Sample"), "characters", Data::Number(35.0)), "size", pair(100.0, 20.0));
    let dialog = with(node("dialog", -1.0), "orientation", Data::String("row".into()));
    let d: ScriptUiDialog = scriptui::parse(&description(vec![dialog, field, plain, label, sized])).unwrap();
    assert_eq!(d.nodes[1].rect.w, 35.0 * 7.0 + 12.0, "35 characters of room");
    assert_eq!(d.nodes[2].rect.w, 80.0, "without characters, the text's own width and the 80 minimum");
    assert_eq!(d.nodes[3].rect.w, 10.0 * 7.0 + 4.0);
    assert_eq!(d.nodes[4].rect.w, 100.0, "a size set takes the place of the characters' width");
}

#[test]
fn a_hidden_control_and_what_it_holds_take_no_room() {
    let dialog = with(node("dialog", -1.0), "orientation", Data::String("row".into()));
    let pair = |w: f64, h: f64| Data::Array(vec![Data::Number(w), Data::Number(h)]);
    let a = with(node("button", 0.0), "size", pair(100.0, 20.0));
    let hidden = with(node("group", 0.0), "visible", Data::Bool(false));
    let inside = with(node("button", 2.0), "size", pair(400.0, 300.0));
    let b = with(node("button", 0.0), "size", pair(50.0, 20.0));
    let d: ScriptUiDialog = scriptui::parse(&description(vec![dialog.clone(), a.clone(), hidden, inside, b.clone()])).unwrap();
    let shown: ScriptUiDialog = scriptui::parse(&description(vec![dialog, a, b])).unwrap();
    assert_eq!(d.size(), shown.size(), "the hidden group and the button in it leave the dialog's size as it is");
    assert_eq!(d.nodes[4].rect.x, shown.nodes[2].rect.x, "the next control takes the hidden group's place");
    assert!(!d.nodes[3].visible, "the button in the hidden group is hidden too");
}

#[test]
fn a_control_s_size_keeps_within_its_minimum_and_maximum() {
    let dialog = node("dialog", -1.0);
    let pair = |w: f64, h: f64| Data::Array(vec![Data::Number(w), Data::Number(h)]);
    let wide = with(with(node("button", 0.0), "size", pair(300.0, -1.0)), "max", pair(120.0, -1.0));
    let tall = with(with(node("button", 0.0), "size", pair(-1.0, -1.0)), "min", pair(-1.0, 60.0));
    let d: ScriptUiDialog = scriptui::parse(&description(vec![dialog.clone(), wide, tall])).unwrap();
    assert_eq!(d.nodes[1].rect.w, 120.0, "the maximum width holds over a larger size");
    assert_eq!(d.nodes[2].rect.h, 60.0, "the minimum height holds over the estimate");
    let plain: ScriptUiDialog = scriptui::parse(&description(vec![dialog, node("button", 0.0)])).unwrap();
    assert!(plain.nodes[1].rect.h < 60.0 && plain.nodes[1].rect.w > 0.0, "a size of -1 leaves the side to the estimate");
    let column = with(with(node("dialog", -1.0), "orientation", Data::String("column".into())), "size", pair(300.0, -1.0));
    let fill = |n: Data| with(n, "alignment", Data::String("fill".into()));
    let capped = with(fill(node("button", 0.0)), "max", pair(90.0, -1.0));
    let d: ScriptUiDialog = scriptui::parse(&description(vec![column, capped, fill(node("button", 0.0))])).unwrap();
    assert!(d.nodes[2].rect.w > 90.0, "a control that fills its column takes the column's width");
    assert_eq!(d.nodes[1].rect.w, 90.0, "a control that fills its column stays within its maximum width");
}

#[test]
fn window_s_alert_confirm_and_prompt_open_the_script_dialogs() {
    let mut s = one_doc();
    let answers = json!([{"kind": "alert", "value": "ok"}, {"kind": "confirm", "value": false}, {"kind": "prompt", "value": "typed"}]);
    let r = headless(&mut s, "vc.log([typeof Window.alert('Hi'), Window.confirm('Go?'), Window.prompt('Name', 'x')]);", answers).unwrap();
    assert_eq!(r["log"], json!([["undefined", false, "typed"]]), "{r}");
    assert_eq!(r["dialogCount"], 3);
}

/// A description of arbitrary kinds, containers in any order, numbers of any size (infinite and
/// not-a-number ones included) and texts of any length.
fn any_description() -> impl proptest::strategy::Strategy<Value = Data> {
    use proptest::prelude::*;
    let kind = prop_oneof![
        Just("dialog"),
        Just("group"),
        Just("panel"),
        Just("statictext"),
        Just("edittext"),
        Just("button"),
        Just("checkbox"),
        Just("radiobutton"),
        Just("dropdownlist"),
        Just("listbox"),
        Just("slider"),
        Just("progressbar"),
        Just("wobble"),
    ];
    let number = prop_oneof![1 => Just(f64::NAN), 1 => Just(f64::INFINITY), 1 => Just(-1e300), 1 => any::<f64>(), 6 => -50.0..400.0f64];
    let text = prop_oneof![2 => Just(String::new()), 8 => "[ -~]{0,40}", 1 => Just("x".repeat(MAX_TEXT_BYTES + 1))];
    let bounds = proptest::option::of(proptest::collection::vec(number.clone(), 4..=4));
    let size = proptest::option::of(proptest::collection::vec(number.clone(), 2..=2));
    // A drawn path's corners, filled and stroked.
    let corners = proptest::collection::vec((number.clone(), number.clone()), 0..8);
    // The container is a share of the controls before this one, or with a share past 1, one after it.
    let fields = (kind, 0.0..1.1f64, text, bounds, size, 0..4usize, number, corners);
    proptest::collection::vec(fields, 0..40).prop_map(|nodes| {
        let mut containers = vec![0usize];
        let mut out = Vec::new();
        for (i, (kind, share, text, bounds, size, items, value, corners)) in nodes.into_iter().enumerate() {
            let kind = if i == 0 { "dialog" } else { kind };
            let parent = match i {
                0 => -1.0,
                _ if share >= 1.0 => (i + 1) as f64,
                _ => containers[((share * containers.len() as f64) as usize).min(containers.len() - 1)] as f64,
            };
            if matches!(kind, "group" | "panel") {
                containers.push(i);
            }
            let numbers = |v: Option<Vec<f64>>| v.map_or(Data::Null, |v| Data::Array(v.into_iter().map(Data::Number).collect()));
            let mut n = with(with(node(kind, parent), "text", Data::String(text)), "bounds", numbers(bounds));
            n = with(n, "size", numbers(size));
            n = with(n, "items", Data::Array((0..items).map(|k| Data::String(k.to_string())).collect()));
            n = with(n, "selection", Data::Number(value));
            if !corners.is_empty() {
                let parts: Vec<Data> =
                    corners.iter().enumerate().map(|(k, (x, y))| part(if k == 0 { "moveto" } else { "lineto" }, &[*x, *y])).collect();
                n = with(n, "graphics", drawn(vec![fill(parts.clone()), op("stroke", parts)], 1.0));
            }
            out.push(with(with(n, "minvalue", Data::Number(0.0)), "value", Data::Number(value)));
        }
        description(out)
    })
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(256))]

    /// Any description is refused with an error or laid out with every place and size finite and
    /// within the limit.
    #[test]
    fn any_description_is_refused_or_laid_out_within_its_limits(d in any_description()) {
        if let Ok(dialog) = scriptui::parse(&d) {
            for n in &dialog.nodes {
                for v in [n.rect.x, n.rect.y, n.rect.w, n.rect.h] {
                    proptest::prop_assert!(v.is_finite() && v.abs() <= MAX_EXTENT, "{:?}", n.rect);
                }
                proptest::prop_assert!(n.value.is_finite() && n.selection.is_none_or(|k| k < n.items.len()));
                for shape in n.graphics.iter().filter_map(|g| g.drawing.as_ref()).flat_map(|d| &d.shapes) {
                    if let UiShape::Fill { pieces, .. } = shape {
                        proptest::prop_assert!(pieces.iter().flatten().all(|p| p.iter().all(|v| v.is_finite())), "{pieces:?}");
                    }
                }
            }
        }
    }
}

#[test]
fn an_event_is_checked_against_the_dialog() {
    let d = scriptui::parse(&description(vec![
        node("dialog", -1.0),
        node("button", 0.0),
        with(node("edittext", 0.0), "readonly", Data::Bool(true)),
        with(with(with(node("slider", 0.0), "minvalue", Data::Number(0.0)), "maxvalue", Data::Number(10.0)), "value", Data::Number(4.0)),
        with(node("listbox", 0.0), "items", Data::Array(vec![Data::String("a".into())])),
        with(node("button", 0.0), "visible", Data::Bool(false)),
    ]))
    .unwrap();
    assert_eq!(scriptui::check_event(&d, UiEvent::Click(1)), Ok(UiEvent::Click(1)));
    assert!(scriptui::check_event(&d, UiEvent::Click(0)).is_err(), "the dialog itself is no control");
    assert!(scriptui::check_event(&d, UiEvent::Change(2, UiValue::Text("x".into()))).is_err(), "a read-only field takes no text");
    assert_eq!(scriptui::check_event(&d, UiEvent::Change(3, UiValue::Number(-5.0))), Ok(UiEvent::Change(3, UiValue::Number(0.0))));
    assert!(scriptui::check_event(&d, UiEvent::Change(3, UiValue::Number(f64::NAN))).is_err());
    assert!(scriptui::check_event(&d, UiEvent::Change(4, UiValue::Index(Some(1)))).is_err());
    assert_eq!(scriptui::check_event(&d, UiEvent::Change(4, UiValue::Index(None))), Ok(UiEvent::Change(4, UiValue::Index(None))));
    assert!(scriptui::check_event(&d, UiEvent::Click(5)).is_err(), "a hidden control takes no events");
    assert_eq!(scriptui::check_event(&d, UiEvent::Close), Ok(UiEvent::Close));
}
