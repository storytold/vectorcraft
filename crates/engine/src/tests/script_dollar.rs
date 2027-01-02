//! The `$` object's members besides `$.write` and `$.writeln`, the global `localize`, `toSource`
//! and `UnitValue`, and what of them one run keeps to itself.

use std::time::Duration;

use serde_json::{Value, json};

use crate::cancel::{self, CancelToken};
use crate::script::{TEST_ELAPSED, TEST_NO_CLOCK};
use crate::*;

include!("support/script_dollar.rs");

#[test]
fn sleep_waits_between_slices_until_its_time_has_passed() {
    let mut s = Session::new();
    s.script_frames = true;
    TEST_ELAPSED.set(Some(Duration::ZERO));
    s.execute("script.run", &json!({"source": "vc.log(1); $.sleep(250); vc.log(2);", "name": "t.js"})).unwrap();
    let logs =
        |s: &mut Session| s.execute("script.console", &json!({})).unwrap()["lines"].as_array().unwrap().iter().filter(|l| l["kind"] == "log").count();
    assert!(s.script_pump().is_none());
    assert_eq!(logs(&mut s), 1);
    TEST_ELAPSED.set(Some(Duration::from_millis(249)));
    assert!(s.script_pump().is_none());
    assert!(s.script_pump().is_none());
    assert_eq!(logs(&mut s), 1, "the run waits");
    assert_eq!(s.script_sleep_left(), Some(Duration::from_millis(1)), "the app can wait this long before the next frame");
    TEST_ELAPSED.set(Some(Duration::from_millis(250)));
    let r = s.script_pump().unwrap().unwrap();
    assert_eq!(r["log"], json!([1, 2]));
    TEST_ELAPSED.set(None);
}

#[test]
fn a_sleeping_run_stops_when_asked() {
    let mut s = Session::new();
    s.script_frames = true;
    TEST_ELAPSED.set(Some(Duration::ZERO));
    s.execute("script.run", &json!({"source": "$.sleep(1000); vc.log(2);", "name": "t.js"})).unwrap();
    assert!(s.script_pump().is_none());
    assert_eq!(s.script_sleep_left(), Some(Duration::from_secs(1)));
    s.execute("script.stop", &json!({})).unwrap();
    assert_eq!(s.script_sleep_left(), None, "a run asked to stop does not wait");
    assert!(s.script_pump().unwrap().is_err());
    assert_eq!(s.script_report().unwrap()["kind"], "stopped");
    TEST_ELAPSED.set(None);
}

#[test]
fn a_sleeping_run_stops_at_the_next_slice_once_its_work_is_canceled() {
    for (asleep_until, when) in
        [(None, "before its first slice"), (Some(Duration::ZERO), "while it sleeps"), (Some(Duration::from_secs(1)), "at its wake time")]
    {
        let mut s = Session::new();
        s.execute("file.new", &json!({})).unwrap();
        let before = (format!("{:?}", s.documents()[0].doc.layers), s.documents()[0].history.undo.len());
        s.script_frames = true;
        TEST_ELAPSED.set(Some(Duration::ZERO));
        let source = "vc.run('shape.rectangle', {x: 0, y: 0, width: 5, height: 5}); $.sleep(1000); vc.log('woke'); \
                      vc.run('shape.rectangle', {x: 9, y: 0, width: 5, height: 5});";
        s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
        let token = CancelToken::new();
        if let Some(at) = asleep_until {
            assert!(cancel::scope(&token, None, || s.script_pump()).is_none(), "{when}");
            assert_eq!(s.script_sleep_left(), Some(Duration::from_secs(1)), "{when}");
            TEST_ELAPSED.set(Some(at));
        }
        token.cancel();
        let ended = cancel::scope(&token, None, || s.script_pump());
        TEST_ELAPSED.set(None);
        assert!(ended.unwrap_or_else(|| panic!("{when}: the run goes on waiting")).is_err(), "{when}");
        let report = s.script_report().unwrap();
        assert_eq!((report["kind"].as_str(), &report["log"]), (Some("stopped"), &json!([])), "{when}: {report}");
        assert!(!s.script_running(), "{when}");
        assert_eq!((format!("{:?}", s.documents()[0].doc.layers), s.documents()[0].history.undo.len()), before, "{when}");
    }
}

#[test]
fn sleep_throws_where_the_run_cannot_wait_instead_of_running_on() {
    let mut s = Session::new();
    s.script_frames = true;
    TEST_ELAPSED.set(Some(Duration::ZERO));
    let source = "var o = {}; Object.defineProperty(o, 'x', { get: function () { $.sleep(250); vc.log('after'); return 1; } });
        try { o.x; } catch (e) { vc.log(e.name + ': ' + e.message); }
        try { [1].map(function () { $.sleep(250); vc.log('after'); }); } catch (e) { vc.log(e.name + ': ' + e.message); }
        [1].map(function () { $.sleep(0); });
        vc.log('done');";
    s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap();
    let r = s.script_pump().expect("the run does not wait").unwrap();
    TEST_ELAPSED.set(None);
    let message = "Error: $.sleep: a run cannot wait inside a callback of a built-in function, a getter, a conversion or a file $.evalFile runs; call it from the script's own code";
    assert_eq!(r["log"], json!([message, message, "done"]));
}

#[test]
fn sleep_throws_where_the_run_cannot_wait_without_a_clock_too() {
    let mut s = Session::new();
    TEST_NO_CLOCK.set(true);
    let source = "var o = {}; Object.defineProperty(o, 'x', { get: function () { $.sleep(250); return 1; } });
        try { o.x; vc.log('no error'); } catch (e) { vc.log(e.name); }
        $.sleep(250);
        vc.log('done');";
    let log = logged(&mut s, source);
    TEST_NO_CLOCK.set(false);
    assert_eq!(log, json!(["Error", "done"]), "the script's own code does not wait without a clock");
}
