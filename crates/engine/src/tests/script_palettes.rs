//! ScriptUI palettes in a script: a named engine to show them in, the events that wait for a run
//! and run one at a time after it, the events that take a waiting one's place, `close()` and the
//! close box, the engine's end, and the limits.

use std::time::Duration;

use serde_json::{Value, json};

use crate::script::{DialogAnswer, SETTLE_FAILS, TEST_ELAPSED, UiEvent, Waiting};
use crate::*;

include!("support/script_palettes.rs");

#[test]
fn update_outside_a_handler_pauses_the_run_so_the_app_draws_the_palette_at_most_once_per_interval() {
    TEST_ELAPSED.set(Some(Duration::ZERO));
    let mut s = one_doc();
    s.script_frames = true;
    let source = "#targetengine progress\nvar p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 3); p.show(); \
                  for (var k = 1; k <= 3; k++) { bar.value = k; p.update(); }";
    assert_eq!(run(&mut s, source).unwrap()["running"], true);
    let value = |s: &Session| s.script_palettes().first().map_or(0.0, |p| p.dialog.nodes[1].value);
    for _ in 0..100 {
        assert!(s.script_pump().is_none(), "the run pauses at the first update()");
        if value(&s) > 0.0 {
            break;
        }
    }
    let first = value(&s);
    assert!(first > 0.0);
    TEST_ELAPSED.set(Some(Duration::from_millis(16)));
    assert!(s.script_pump().is_none(), "an update() a frame later pauses the run too");
    let second = value(&s);
    assert!(second > first, "the palette shows the second update()");
    assert!(s.script_pump().expect("an update() within the same frame does not pause the run").is_ok());
    assert!(value(&s) > second);
    TEST_ELAPSED.set(None);
}

#[test]
fn update_hands_a_click_given_during_the_run_to_its_handler_so_cancel_stops_the_loop() {
    TEST_ELAPSED.set(Some(Duration::ZERO));
    let mut s = one_doc();
    s.script_frames = true;
    let source = "#targetengine progress\nvar p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 100000); \
                  var cancel = p.add('button', undefined, 'Cancel'); var stopped = false; cancel.onClick = function () { stopped = true; }; \
                  p.show(); var k = 0; while (!stopped && k < 100000) { k++; bar.value = k; p.update(); } vc.log(stopped ? 'canceled' : 'ran out');";
    assert_eq!(run(&mut s, source).unwrap()["running"], true);
    for _ in 0..100 {
        if !s.script_palettes().is_empty() {
            break;
        }
        assert!(s.script_pump().is_none(), "the run pauses at the first update()");
    }
    let id = only_palette(&s);
    assert_eq!(s.script_palette_event(id, UiEvent::Click(2)), Ok(Waiting::Added));
    let report = pump(&mut s).expect("the run ended").unwrap();
    assert_eq!(report["log"], json!(["canceled"]), "{report}");
    assert_eq!(s.script_palette_events_waiting(), 0, "the click was handled in the run, not left for a run of its own");
    TEST_ELAPSED.set(None);
}

#[test]
fn update_drops_a_waiting_click_on_a_control_an_earlier_handler_disabled() {
    TEST_ELAPSED.set(Some(Duration::ZERO));
    let mut s = one_doc();
    s.script_frames = true;
    let source = "#targetengine progress\nvar p = new Window('palette'); var stop = p.add('button', undefined, 'Stop'); \
                  var other = p.add('button', undefined, 'Other'); var stopped = false; var log = []; \
                  stop.onClick = function () { stopped = true; other.enabled = false; log.push('stop'); }; \
                  other.onClick = function () { log.push('other'); }; \
                  p.show(); var k = 0; while (!stopped && k < 100000) { k++; p.update(); } vc.log(log.join());";
    assert_eq!(run(&mut s, source).unwrap()["running"], true);
    for _ in 0..100 {
        if !s.script_palettes().is_empty() {
            break;
        }
        assert!(s.script_pump().is_none(), "the run pauses at the first update()");
    }
    let id = only_palette(&s);
    assert_eq!(s.script_palette_event(id, UiEvent::Click(1)), Ok(Waiting::Added));
    assert_eq!(s.script_palette_event(id, UiEvent::Click(2)), Ok(Waiting::Added));
    let report = pump(&mut s).expect("the run ended").unwrap();
    assert_eq!(report["log"], json!(["stop"]), "the click on the disabled button runs no handler: {report}");
    assert_eq!(s.script_palette_events_waiting(), 0, "the click on the disabled button is dropped");
    TEST_ELAPSED.set(None);
}

#[test]
fn update_in_a_handler_pauses_the_run_so_the_app_draws_the_palette() {
    TEST_ELAPSED.set(Some(Duration::ZERO));
    let mut s = one_doc();
    run_in_app(
        &mut s,
        "#targetengine progress\nvar p = new Window('palette'); var bar = p.add('progressbar', undefined, 0, 3); \
         var go = p.add('button', undefined, 'Go'); \
         go.onClick = function () { for (var k = 1; k <= 3; k++) { bar.value = k; p.update(); } vc.log('done'); }; p.show();",
    );
    let id = only_palette(&s);
    assert_eq!(s.script_palette_event(id, UiEvent::Click(2)), Ok(Waiting::Added));
    assert!(s.script_palette_start().expect("the click starts its run").is_ok());
    let bar = |s: &Session| s.script_palettes()[0].dialog.nodes[1].value;
    for _ in 0..100 {
        assert!(s.script_pump().is_none(), "the handler pauses at its first update()");
        if bar(&s) > 0.0 {
            break;
        }
    }
    assert_eq!(bar(&s), 1.0);
    let report = pump(&mut s).expect("the handler ended").unwrap();
    assert_eq!(report["log"], json!(["done"]));
    assert_eq!(bar(&s), 3.0);
    TEST_ELAPSED.set(None);
}

#[test]
fn many_update_calls_within_one_interval_give_the_controls_once() {
    TEST_ELAPSED.set(Some(Duration::ZERO));
    let mut s = one_doc();
    let report = run_in_app(
        &mut s,
        "#targetengine progress\nvar names = []; for (var n = 0; n < 500; n++) { names.push('a long list item name ' + n); } \
         var p = new Window('palette'); var list = p.add('listbox', undefined, names); var bar = p.add('progressbar', undefined, 0, 1000); \
         p.show(); for (var k = 1; k <= 1000; k++) { bar.value = k; p.update(); }",
    );
    let calls = report["hostCalls"].as_u64().unwrap();
    assert!(calls < 1000, "an update() the app does not draw costs no host call: {calls}");
    let bar = s.script_palettes()[0].dialog.nodes[2].value;
    assert_eq!(bar, 1000.0, "the palette shows the last value once the run ends");
    TEST_ELAPSED.set(None);
}

#[test]
fn a_line_of_clicks_that_can_no_longer_run_does_not_settle_the_open_edit() {
    let mut s = one_doc();
    run_in_app(
        &mut s,
        "#targetengine switches\nvar p = new Window('palette'); var off = p.add('button', undefined, 'Off'); \
         var go = p.add('button', undefined, 'Go'); off.onClick = function () { go.enabled = false; vc.log('off'); }; \
         go.onClick = function () { vc.log('go'); }; p.show();",
    );
    let id = only_palette(&s);
    assert_eq!(run(&mut s, "confirm('Go?');").unwrap()["running"], true);
    assert!(pump(&mut s).is_none());
    assert_eq!(s.script_palette_event(id, UiEvent::Click(1)), Ok(Waiting::Added));
    assert_eq!(s.script_palette_event(id, UiEvent::Click(2)), Ok(Waiting::Added));
    assert!(s.script_answer(DialogAnswer::Confirm(true)));
    pump(&mut s).unwrap().unwrap();
    assert!(s.script_palette_start().expect("the first click starts its run").is_ok());
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!(["off"]));
    // Settling would fail here, so a start that tries to settle gives an error.
    SETTLE_FAILS.with(|f| f.set(true));
    let started = s.script_palette_start();
    SETTLE_FAILS.with(|f| f.set(false));
    assert!(started.is_none(), "the stale click does not settle the open edit: {:?}", started.map(|r| r.map_err(|e| e.to_string())));
    assert_eq!(s.script_palette_events_waiting(), 0);
}

#[test]
fn closing_a_palette_id_in_another_engine_keeps_that_palette_s_waiting_events() {
    let mut s = one_doc();
    run_in_app(&mut s, TOOLS);
    run_in_app(&mut s, "#targetengine other\nvar q = new Window('palette', 'Other'); q.add('button', undefined, 'B'); q.show();");
    let tools = s.script_palettes().iter().find(|p| p.engine == "tools").expect("the tools palette").id;
    assert_eq!(s.script_palette_event(tools, UiEvent::Click(1)), Ok(Waiting::Added));
    assert!(!s.script_palettes.close(tools, "other"), "the other engine has no palette with that id");
    assert_eq!(s.script_palette_events_waiting(), 1, "the tools palette's click still waits");
    assert!(s.script_palette_start().expect("the click starts its run").is_ok());
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!(["click 1"]));
}

#[test]
fn with_nobody_to_ask_an_event_whose_run_cannot_begin_ends_with_its_error_and_the_next_waits() {
    let mut s = one_doc();
    run(&mut s, TOOLS).unwrap();
    let id = only_palette(&s);
    assert_eq!(s.script_palette_event(id, UiEvent::Change(2, crate::script::UiValue::Text("a".into()))), Ok(Waiting::Added));
    // The document has changes, and the session has nowhere to keep a recovery copy of it.
    s.script_copy_first = true;
    let e = s.execute("script.palette.event", &json!({"palette": id, "event": "click", "control": 1})).unwrap_err().to_string();
    assert!(e.contains("recovery copy"), "{e}");
    assert_eq!(s.script_palette_events_waiting(), 1, "the click after the change whose run could not begin still waits");
    s.script_copy_first = false;
    assert_eq!(s.script_palette_run_waiting().unwrap()["log"], json!(["click 1"]));
}

#[test]
fn with_nobody_to_ask_an_event_whose_open_edit_cannot_be_settled_ends_with_that_error_and_does_not_wait() {
    let mut s = one_doc();
    run(&mut s, TOOLS).unwrap();
    let id = only_palette(&s);
    SETTLE_FAILS.with(|f| f.set(true));
    let r = s.execute("script.palette.event", &json!({"palette": id, "event": "click", "control": 1}));
    let waiting = s.script_palette_events_waiting();
    SETTLE_FAILS.with(|f| f.set(false));
    let e = r.unwrap_err().to_string();
    assert!(e.contains("could not be settled"), "{e}");
    assert_eq!(waiting, 0, "the refused click does not wait to run later");
    let clicked = s.execute("script.palette.event", &json!({"palette": id, "event": "click", "control": 1})).unwrap();
    assert_eq!(clicked["log"], json!(["click 1"]), "only the click given after it ran");
}

#[test]
fn a_waiting_event_whose_open_edit_cannot_be_settled_gives_the_app_that_error_and_keeps_waiting() {
    let mut s = one_doc();
    run(&mut s, TOOLS).unwrap();
    let id = only_palette(&s);
    assert_eq!(s.script_palette_event(id, UiEvent::Click(1)), Ok(Waiting::Added));
    SETTLE_FAILS.with(|f| f.set(true));
    let started = s.script_palette_start();
    SETTLE_FAILS.with(|f| f.set(false));
    let e = started.expect("the start gives the app its error").unwrap_err().to_string();
    assert!(e.contains("could not be settled"), "{e}");
    assert_eq!(s.script_palette_events_waiting(), 1, "the click waits for a later start");
    assert!(s.script_palette_start().expect("the click starts its run").is_ok());
}

#[test]
fn a_change_does_not_take_the_place_of_a_change_that_waits_before_a_click() {
    let mut s = one_doc();
    run(&mut s, TOOLS).unwrap();
    let id = only_palette(&s);
    let text = |t: &str| UiEvent::Change(2, crate::script::UiValue::Text(t.into()));
    assert_eq!(s.script_palette_event(id, text("a")), Ok(Waiting::Added));
    assert_eq!(s.script_palette_event(id, UiEvent::Click(1)), Ok(Waiting::Added));
    assert_eq!(s.script_palette_event(id, text("b")), Ok(Waiting::Added), "the text typed after the click waits after it");
    assert_eq!(s.script_palette_event(id, text("c")), Ok(Waiting::Merged), "changes with no click between them still merge");
    let log = s.script_palette_run_waiting().unwrap()["log"].clone();
    assert_eq!(log, json!(["change c"]));
    assert_eq!(s.script_palette_events_waiting(), 0);
}

/// The engine's heap is full but for the 16 KiB of `spare`: room for the handler, its prompt and the
/// palette's controls, and not for the longest answer, which takes 32 KiB.
#[test]
fn a_palette_shows_what_a_handler_set_before_an_answer_that_could_not_reach_it() {
    use crate::script::{TEST_ENGINE_HEAP, dialogs::MAX_PROMPT_BYTES};
    TEST_ENGINE_HEAP.with(|h| h.set(Some(8 << 20)));
    let mut s = one_doc();
    let id = asking(&mut s, "b.text = 'Working'; prompt('Name', ''); b.text = 'Done';");
    let fill = "#targetengine asks\nvar spare = new Array(8193).join('x'), head = null, c = 'x';\nwhile (c.length < 4096) c += c;\n\
                for (var i = 0; ; i++) head = {s: c + i, n: head};";
    s.execute("script.run", &json!({"source": fill, "name": "fill.js"})).unwrap();
    let filled = pump(&mut s).expect("the run ended");
    run_in_app(&mut s, "#targetengine asks\nspare = null;");
    let waited = click(&mut s, id).is_none();
    let answered = s.script_answer(DialogAnswer::Prompt(Some("x".repeat(MAX_PROMPT_BYTES))));
    let ended = pump(&mut s);
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    assert!(filled.unwrap_err().to_string().contains("Heap"));
    assert!(waited && answered);
    assert!(ended.expect("the run ended").is_err(), "the answer did not fit in the heap");
    assert_eq!(s.script_report().unwrap()["dialogs"][0]["answer"], "error");
    assert_eq!(s.script_palettes()[0].dialog.nodes[1].text, "Working");
}
