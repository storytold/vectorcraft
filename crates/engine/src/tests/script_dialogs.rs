//! `alert`, `confirm` and `prompt` in a script: their arguments and results, the answers a run with
//! nobody to ask takes from `answers`, the wait in the app, Stop, and the report's `dialogs`.

use serde_json::{Value, json};

use crate::script::{DialogAnswer, DialogKind, ScriptDialog, dialogs};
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
    s.execute("script.run", &json!({"source": source, "name": "d.js", "answers": answers}))
}

/// A run in the app of `source`, one slice in.
fn framed(s: &mut Session, source: &str) {
    s.script_frames = true;
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "d.js"})).unwrap()["running"], true);
    assert!(s.script_pump().is_none());
}

/// Pumps the run in the app until it ends or waits at a dialog (`None`).
fn pump(s: &mut Session) -> Option<Result<Value>> {
    for _ in 0..10_000 {
        if s.script_dialog().is_some() {
            return None;
        }
        if let Some(r) = s.script_pump() {
            return Some(r);
        }
    }
    panic!("the run neither ended nor waited");
}

fn answers(list: &[Value]) -> Value {
    Value::Array(list.to_vec())
}

#[test]
fn notification_signatures_and_returns() {
    let mut s = one_doc();
    let source = "vc.log(typeof alert('a')); alert(42, 'Title', 1);\
        vc.log(confirm('c')); vc.log(confirm('n', true, undefined));\
        vc.log(prompt('p', 'pre')); vc.log(prompt({toString: function () { return 'own'; }}, '', 'T'));";
    let r = headless(
        &mut s,
        source,
        answers(&[
            json!({"kind": "alert", "value": "ok"}),
            json!({"kind": "alert", "value": "ok"}),
            json!({"kind": "confirm", "value": true}),
            json!({"kind": "confirm", "value": false}),
            json!({"kind": "prompt", "value": "typed"}),
            json!({"kind": "prompt", "value": null}),
        ]),
    )
    .unwrap();
    assert_eq!(r["log"], json!(["undefined", true, false, "typed", null]), "{r}");
    assert_eq!(
        r["dialogs"],
        json!([
            {"kind": "alert", "message": "a", "title": "Script Alert", "errorIcon": false, "answer": "ok"},
            {"kind": "alert", "message": "42", "title": "Title", "errorIcon": true, "answer": "ok"},
            {"kind": "confirm", "message": "c", "title": "Script Alert", "noAsDefault": false, "answer": true},
            {"kind": "confirm", "message": "n", "title": "Script Alert", "noAsDefault": true, "answer": false},
            {"kind": "prompt", "message": "p", "title": "Script Alert", "preset": "pre", "answer": "typed"},
            {"kind": "prompt", "message": "own", "title": "T", "preset": "", "answer": null},
        ])
    );
    assert_eq!((r["dialogCount"].clone(), r["dialogsTruncated"].clone()), (json!(6), json!(false)));
    let has = headless(&mut s, "vc.log(vc.api.has('dialogs'));", json!([])).unwrap();
    assert_eq!(has["log"], json!([true]));
}

#[test]
fn headless_answers_follow_call_order() {
    let mut s = one_doc();
    let source = "var out = []; [1, 2].forEach(function (i) { out.push(confirm('q' + i)); }); out.push(prompt('r', 'x')); vc.log(out.join());";
    let r = headless(
        &mut s,
        source,
        answers(&[json!({"kind": "confirm", "value": false}), json!({"kind": "confirm", "value": true}), json!({"kind": "prompt", "value": "z"})]),
    )
    .unwrap();
    assert_eq!(r["log"], json!(["false,true,z"]), "a callback of a built-in takes its answer too: {r}");
    assert_eq!(headless(&mut s, "1", json!({})).unwrap()["dialogCount"], 0, "an empty object is an empty list");
}

#[test]
fn missing_or_mismatched_answer_rolls_back() {
    let mut s = one_doc();
    let before = art(&s);
    let edit = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5});";
    for (source, given, says) in [
        (format!("{edit} try {{ alert('x'); }} catch (e) {{ vc.log('caught'); }}"), json!([]), "no answer left"),
        (format!("{edit} alert('x');"), answers(&[json!({"kind": "confirm", "value": true})]), "is for confirm, not alert"),
        (format!("{edit} alert('x');"), answers(&[json!({"kind": "alert", "value": "ok"}), json!({"kind": "alert", "value": "ok"})]), "1 answer"),
    ] {
        let e = headless(&mut s, &source, given).unwrap_err().to_string();
        assert!(e.contains(says), "{e}");
        assert_eq!(art(&s), before, "{source}");
        let report = s.script_report().unwrap();
        assert_eq!(report["kind"], "limit", "{report}");
        assert_eq!(report["log"], json!([]), "a missing answer cannot be caught");
        assert_eq!(report["dialogCount"], 1);
    }
    assert_eq!(s.script_report().unwrap()["dialogs"][0]["answer"], "ok");
    headless(&mut s, "alert('x')", json!([])).unwrap_err();
    assert_eq!(s.script_report().unwrap()["dialogs"][0]["answer"], "missing");
}

/// The error about answers left over names their count with the matching noun.
#[test]
fn unused_answers_are_counted_in_the_singular_and_the_plural() {
    let mut s = one_doc();
    let ok = json!({"kind": "alert", "value": "ok"});
    for (extra, says) in [(1, "`answers` has 1 answer the script did not use"), (2, "`answers` has 2 answers the script did not use")] {
        let given = Value::Array(vec![ok.clone(); extra + 1]);
        let e = headless(&mut s, "alert('x');", given).unwrap_err().to_string();
        assert!(e.contains(says), "{e}");
    }
}

#[test]
fn invalid_answers_are_rejected_before_run() {
    let mut s = one_doc();
    let before = art(&s);
    let many: Vec<Value> = (0..=dialogs::MAX_ANSWERS).map(|_| json!({"kind": "alert", "value": "ok"})).collect();
    let big: Vec<Value> = (0..80).map(|_| json!({"kind": "prompt", "value": "x".repeat(16_000)})).collect();
    for given in [
        json!({"a": 1}),
        json!("ok"),
        json!([1]),
        json!([{"kind": "alert"}]),
        json!([{"kind": "alert", "value": true}]),
        json!([{"kind": "confirm", "value": "yes"}]),
        json!([{"kind": "prompt", "value": 3}]),
        json!([{"kind": "prompt", "value": "x".repeat(dialogs::MAX_PROMPT_BYTES + 1)}]),
        json!([{"kind": "other", "value": "ok"}]),
        json!([{"kind": "alert", "value": "ok", "extra": 1}]),
        Value::Array(many),
        Value::Array(big),
    ] {
        let source = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5});";
        let r = s.execute("script.run", &json!({"source": source, "answers": given}));
        assert!(matches!(r, Err(EngineError::BadParams { .. })), "{r:?}");
        assert_eq!(art(&s), before);
    }
    s.script_frames = true;
    let r = s.execute("script.run", &json!({"source": "1", "answers": [{"kind": "alert", "value": "ok"}]}));
    assert!(matches!(r, Err(EngineError::BadParams { .. })), "a run in the app takes no answers: {r:?}");
    assert!(!s.script_running());
}

#[test]
fn a_framed_run_waits_at_each_dialog_and_takes_the_persons_answer() {
    let mut s = one_doc();
    framed(
        &mut s,
        "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5}); var a = confirm('Go?', true, 'Ask'); var b = prompt('Name', 'n'); vc.log([a, b]);",
    );
    let want = ScriptDialog {
        kind: DialogKind::Confirm,
        message: "Go?".into(),
        title: Some("Ask".into()),
        error_icon: false,
        no_as_default: true,
        preset: String::new(),
        color: None,
        cmyk_document: false,
        profiles: (None, None),
        picker_document: None,
    };
    assert_eq!(s.script_dialog(), Some(want));
    assert!(!s.script_answer(DialogAnswer::Ok), "an answer for another kind of dialog is refused");
    assert!(s.script_answer(DialogAnswer::Confirm(true)));
    assert!(!s.script_answer(DialogAnswer::Confirm(true)), "nothing waits until the run goes on");
    assert!(pump(&mut s).is_none());
    assert_eq!(s.script_dialog().unwrap().preset, "n");
    assert!(!s.script_answer(DialogAnswer::Prompt(Some("x".repeat(dialogs::MAX_PROMPT_BYTES + 1)))));
    assert!(s.script_answer(DialogAnswer::Prompt(Some("Ann".into()))));
    let r = pump(&mut s).unwrap().unwrap();
    assert_eq!(r["log"], json!([[true, "Ann"]]));
    assert_eq!(s.documents()[0].history.undo.last().unwrap().label, "Run Script", "a finished run is one undo step");
    assert_eq!(r["dialogs"][1]["answer"], "Ann");
}

/// A run goes on with the file access of the caller that answers its dialog as well: inside the automation roots after an
/// answer given in them, and as it began after a person's.
#[test]
fn a_run_goes_on_in_the_scope_of_the_caller_that_answers_its_dialog() {
    let dir = vectorcraft_testkit::TempDir::new("script-dialog-scope");
    let roots = crate::file_access::AutomationRoots::new(&[&dir], &[&dir]).unwrap();
    let window = "var w = new Window('dialog', 'Go?'); w.add('button', undefined, 'OK'); w.show();";
    for waits in ["confirm('Go?');", window, "File.openDialog('Go?');"] {
        for confined in [true, false] {
            let mut s = one_doc();
            framed(&mut s, &format!("var t = Folder.temp.fsName + '/t.svg'; {waits} vc.run('document.export', {{path: t, format: 'svg'}});"));
            let window = s.script_window().map(|w| w.find("OK").expect("the dialog's button"));
            crate::file_access::confine(roots.as_ref().filter(|_| confined), || match window {
                Some(ok) => s.script_window_answer(crate::script::UiEvent::Click(ok)).unwrap(),
                None if s.script_picker().is_some() => assert!(s.script_pick(crate::script::files::PickAnswer::Deny)),
                None => assert!(s.script_answer(DialogAnswer::Confirm(true))),
            });
            let r = pump(&mut s).expect("the run ends");
            assert_eq!(r.is_err(), confined, "a file outside the roots is written only after a person's answer: {r:?}");
        }
    }
}

/// A file that the run has open outside the automation roots keeps what the script wrote before an answer given in them,
/// and takes no more writes; one open for reading gives no more of its text. After a person's answer both go on.
#[test]
fn files_open_outside_the_roots_are_held_to_them_after_an_answer_in_them() {
    let dir = vectorcraft_testkit::TempDir::new("script-open-roots");
    let roots = crate::file_access::AutomationRoots::new(&[&dir], &[&dir]).unwrap();
    for confined in [true, false] {
        let outside = vectorcraft_testkit::TempDir::new("script-open-outside");
        std::fs::write(outside.join("in.txt"), "secret").unwrap();
        let mut s = one_doc();
        framed(
            &mut s,
            "var d = Folder.selectDialog('p').fsName, o = new File(d + '/out.txt'), i = new File(d + '/in.txt');\
             o.open('w'); o.write('a'); i.open('r'); var c = i.readch(); confirm('Go?');\
             var w = o.write('b'), e = o.error; vc.log([w, e, c, i.read()]);",
        );
        let paths = vec![outside.to_string_lossy().into_owned()];
        assert!(s.script_pick(crate::script::files::PickAnswer::Allow { paths, always: false }));
        assert!(pump(&mut s).is_none(), "the run waits at its confirm");
        crate::file_access::confine(roots.as_ref().filter(|_| confined), || assert!(s.script_answer(DialogAnswer::Confirm(true))));
        let r = pump(&mut s).expect("the run ends").unwrap();
        let (log, text) = if confined {
            (json!([[false, "Script file is not open for writing", "s", ""]]), "a")
        } else {
            (json!([[true, "", "s", "ecret"]]), "ab")
        };
        assert_eq!(r["log"], log, "confined: {confined}");
        assert_eq!(std::fs::read_to_string(outside.join("out.txt")).unwrap(), text, "confined: {confined}");
    }
}

/// Of two objects open on one file outside the automation roots, the one opened last keeps what it wrote there at an
/// answer given in them: the other, whose write failed then, does not write its older contents over it at the run's end.
#[test]
fn a_write_that_fails_at_an_answer_does_not_replace_a_newer_one_later() {
    let dir = vectorcraft_testkit::TempDir::new("script-two-objects-roots");
    let outside = vectorcraft_testkit::TempDir::new("script-two-objects-outside");
    let roots = crate::file_access::AutomationRoots::new(&[&dir], &[&dir]).unwrap();
    let mut s = one_doc();
    framed(
        &mut s,
        "var d = Folder.selectDialog('p').fsName, a = new File(d + '/out.txt'), b = new File(d + '/out.txt');\
         a.open('w'); b.open('w'); a.write('older'); b.write('newer'); confirm('Go?'); vc.log([a.write('x'), b.write('x')]);",
    );
    let paths = vec![outside.to_string_lossy().into_owned()];
    assert!(s.script_pick(crate::script::files::PickAnswer::Allow { paths, always: false }));
    assert!(pump(&mut s).is_none(), "the run waits at its confirm");
    crate::script::files::FLUSH_WRITE_FAILS.set(1);
    crate::file_access::confine(roots.as_ref(), || assert!(s.script_answer(DialogAnswer::Confirm(true))));
    assert_eq!(crate::script::files::FLUSH_WRITE_FAILS.replace(0), 0, "the first write at the answer fails");
    let r = pump(&mut s).expect("the run ends").unwrap();
    assert_eq!(r["log"], json!([[false, false]]), "neither object takes more writes");
    assert_eq!(std::fs::read_to_string(outside.join("out.txt")).unwrap(), "newer");
}

/// A file that the run has open inside the write roots and outside the read roots gives no more of the text it had after
/// an answer given in the roots, and can still be written, and one that a file was copied over gives none of the copy.
/// What the script wrote to a new file it can still read.
#[test]
fn files_open_in_the_write_roots_alone_give_no_text_after_an_answer_in_the_roots() {
    let read = vectorcraft_testkit::TempDir::new("script-open-read-root");
    for confined in [true, false] {
        let write = vectorcraft_testkit::TempDir::new("script-open-write-root");
        std::fs::write(write.join("old.txt"), "secret").unwrap();
        let roots = crate::file_access::AutomationRoots::new(&[&read], &[&write]).unwrap();
        let mut s = one_doc();
        framed(
            &mut s,
            "var d = Folder.selectDialog('p').fsName, o = new File(d + '/old.txt'), n = new File(d + '/new.txt');\
             var p = new File(d + '/copy.txt'); p.open('w'); o.copy(d + '/copy.txt');\
             o.open('e'); var c = o.readch(); n.open('w'); n.write('own'); confirm('Go?');\
             var t = o.read(), w = o.write('S'); n.seek(0); vc.log([c, t, w, n.read(), p.read()]);",
        );
        let paths = vec![write.to_string_lossy().into_owned()];
        assert!(s.script_pick(crate::script::files::PickAnswer::Allow { paths, always: false }));
        assert!(pump(&mut s).is_none(), "the run waits at its confirm");
        crate::file_access::confine(roots.as_ref().filter(|_| confined), || assert!(s.script_answer(DialogAnswer::Confirm(true))));
        let r = pump(&mut s).expect("the run ends").unwrap();
        let (text, copied, old) = if confined { ("", "", "sScret") } else { ("ecret", "secret", "secretS") };
        assert_eq!(r["log"], json!([["s", text, true, "own", copied]]), "confined: {confined}");
        assert_eq!(std::fs::read_to_string(write.join("old.txt")).unwrap(), old, "confined: {confined}");
    }
}

/// An event queued in the automation roots, which the run takes later and outside them, holds the run to them as well.
#[test]
fn an_event_queued_in_the_automation_roots_confines_the_run() {
    let dir = vectorcraft_testkit::TempDir::new("script-queued-scope");
    let roots = crate::file_access::AutomationRoots::new(&[&dir], &[&dir]).unwrap();
    let mut s = one_doc();
    framed(&mut s, "var t = Folder.temp.fsName + '/t.svg'; confirm('Go?'); vc.run('document.export', {path: t, format: 'svg'});");
    crate::file_access::confine(roots.as_ref(), || s.script_answer_queued());
    assert!(s.script_answer(DialogAnswer::Confirm(true)));
    let r = pump(&mut s).expect("the run ends");
    assert!(r.is_err(), "the file outside the roots is not written: {r:?}");
}

#[test]
fn prompt_cancel_returns_null() {
    let mut s = one_doc();
    framed(&mut s, "vc.log(prompt('Name', '') === null);");
    assert!(s.script_answer(DialogAnswer::Prompt(None)));
    assert_eq!(pump(&mut s).unwrap().unwrap()["log"], json!([true]));
}

/// A prompt's answer that the engine's nearly full heap cannot hold ends the run, and the report
/// lists the prompt with the answer `"error"`, not the text that did not reach the script.
#[test]
fn a_prompt_answer_that_cannot_reach_the_script_is_listed_as_an_error() {
    use crate::script::TEST_ENGINE_HEAP;
    TEST_ENGINE_HEAP.with(|h| h.set(Some(8 << 20)));
    let mut s = one_doc();
    let filled = headless(
        &mut s,
        "#targetengine full\nvar head = null, c = 'x';\nwhile (c.length < 4096) c += c;\nfor (var i = 0; ; i++) head = {s: c + i, n: head};",
        json!([]),
    );
    framed(&mut s, "#targetengine full\nvar a = prompt('Name', '');");
    let waited = pump(&mut s).is_none();
    let answered = s.script_answer(DialogAnswer::Prompt(Some("x".repeat(dialogs::MAX_PROMPT_BYTES))));
    let ended = pump(&mut s);
    let report = s.script_report();
    TEST_ENGINE_HEAP.with(|h| h.set(None));
    assert!(filled.unwrap_err().to_string().contains("Heap"));
    assert!(waited && answered);
    assert!(ended.unwrap().is_err(), "the answer did not fit in the heap");
    assert_eq!(report.unwrap()["dialogs"][0]["answer"], "error");
}

#[test]
fn dialog_loop_stops_or_exhausts() {
    let mut s = one_doc();
    let before = art(&s);
    let source = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5}); while (1) { alert('x'); }";
    let three: Vec<Value> = (0..3).map(|_| json!({"kind": "alert", "value": "ok"})).collect();
    let e = headless(&mut s, source, Value::Array(three)).unwrap_err().to_string();
    assert!(e.contains("no answer left"), "{e}");
    assert_eq!(s.script_report().unwrap()["dialogCount"], 4);
    assert_eq!(art(&s), before);
    framed(&mut s, source);
    for _ in 0..3 {
        assert!(s.script_answer(DialogAnswer::Ok));
        assert!(pump(&mut s).is_none());
    }
    assert_eq!(s.execute("script.stop", &json!({})).unwrap()["stopped"], true);
    assert_eq!(s.script_dialog(), None, "a run asked to stop no longer waits");
    assert!(!s.script_answer(DialogAnswer::Ok));
    assert!(s.script_pump().unwrap().is_err());
    let report = s.script_report().unwrap();
    assert_eq!((report["kind"].as_str(), report["dialogCount"].as_u64()), (Some("stopped"), Some(4)), "{report}");
    assert_eq!(report["dialogs"][3]["answer"], "stop");
    assert_eq!(art(&s), before, "Stop at the first or any later dialog leaves no undo step");
    framed(&mut s, source);
    assert!(s.script_abandon(), "quitting while a dialog waits abandons the run");
    assert_eq!(s.script_report().unwrap()["dialogs"][0]["answer"], "stop");
    assert_eq!(art(&s), before);
}

#[test]
fn a_run_waiting_at_a_dialog_stops_at_the_next_slice_once_its_work_is_canceled() {
    let mut s = one_doc();
    let before = art(&s);
    let token = crate::cancel::CancelToken::new();
    s.script_frames = true;
    let source = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5}); alert('x'); vc.log('answered');";
    assert_eq!(s.execute("script.run", &json!({"source": source, "name": "d.js"})).unwrap()["running"], true);
    assert!(crate::cancel::scope(&token, None, || s.script_pump()).is_none());
    assert!(s.script_dialog().is_some());
    token.cancel();
    let ended = crate::cancel::scope(&token, None, || s.script_pump());
    assert!(ended.expect("the run goes on waiting for an answer").is_err());
    let report = s.script_report().unwrap();
    assert_eq!((report["kind"].as_str(), &report["log"]), (Some("stopped"), &json!([])), "{report}");
    assert_eq!(report["dialogs"][0]["answer"], "stop");
    assert_eq!(s.script_dialog(), None);
    assert_eq!(art(&s), before);
}

#[test]
fn dialog_text_limits_and_controls() {
    let mut s = one_doc();
    let source = format!(
        "var out = [];\
         function t(f) {{ try {{ f(); out.push('opened'); }} catch (e) {{ out.push(e.name); }} }}\
         t(function () {{ alert('x'); }});\
         t(function () {{ alert(new Array({m}).join('m')); }});\
         t(function () {{ alert('m', new Array({t}).join('t')); }});\
         t(function () {{ prompt('m', new Array({m}).join('p')); }});\
         t(function () {{ alert(); }});\
         t(function () {{ prompt('m'); }});\
         t(function () {{ alert({{toString: function () {{ throw new Error('no'); }}}}); }});\
         t(function () {{ alert(undefined); }});\
         vc.log(out.join());",
        m = dialogs::MAX_MESSAGE_BYTES + 2,
        t = dialogs::MAX_TITLE_BYTES + 2,
    );
    let r = headless(&mut s, &source, answers(&[json!({"kind": "alert", "value": "ok"}), json!({"kind": "alert", "value": "ok"})])).unwrap();
    assert_eq!(r["log"], json!(["opened,RangeError,RangeError,RangeError,TypeError,TypeError,Error,opened"]), "{r}");
    assert_eq!(r["dialogs"][1]["message"], "undefined", "an explicit undefined message is a message");
    assert_eq!(dialogs::shown_text("a\r\nb\rc\nd\te\u{7}\u{7f}", true), "a\nb\nc\nd\u{2409}e\u{2407}\u{2421}");
    assert_eq!(dialogs::shown_text("a\nb", false), "a\u{240a}b", "a title stays on one line");
    assert_eq!(dialogs::cut_to("aé", 2), "a", "a cut keeps whole characters");
}

#[test]
fn dialog_transcript_on_success_and_failure() {
    let mut s = one_doc();
    let r = headless(&mut s, "alert('one'); throw new Error('later');", answers(&[json!({"kind": "alert", "value": "ok"})])).unwrap_err();
    assert!(r.to_string().contains("later"));
    let report = s.script_report().unwrap();
    assert_eq!(report["dialogs"], json!([{"kind": "alert", "message": "one", "title": "Script Alert", "errorIcon": false, "answer": "ok"}]));
    let ok = headless(&mut s, "1", json!([])).unwrap();
    assert_eq!((ok["dialogs"].clone(), ok["dialogCount"].clone()), (json!([]), json!(0)));
}

#[test]
fn dialog_wait_does_not_spend_fuel() {
    let mut s = one_doc();
    framed(&mut s, "alert('x'); 1");
    for _ in 0..20 {
        assert!(s.script_pump().is_none(), "the run waits");
    }
    assert!(s.script_answer(DialogAnswer::Ok));
    let r = pump(&mut s).unwrap().unwrap();
    let mut t = one_doc();
    let plain = headless(&mut t, "alert('x'); 1", answers(&[json!({"kind": "alert", "value": "ok"})])).unwrap();
    assert_eq!((r["fuelUsed"].clone(), r["hostCalls"].clone()), (plain["fuelUsed"].clone(), plain["hostCalls"].clone()), "{r}");
}

#[test]
fn second_run_is_busy_while_dialog_waits() {
    let mut s = one_doc();
    framed(&mut s, "alert('x');");
    assert!(s.execute("script.run", &json!({"source": "1"})).is_err());
    assert!(s.script_dialog().is_some(), "the first run still waits");
    assert!(s.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 1, "height": 1})).is_err(), "edits are refused while it waits");
}

#[test]
fn a_dialog_in_a_callback_throws_in_the_app() {
    let mut s = one_doc();
    s.script_frames = true;
    let source = "var m = ''; [1].forEach(function () { try { alert('x'); } catch (e) { m = e.message; } }); vc.log(m);";
    s.execute("script.run", &json!({"source": source})).unwrap();
    let r = pump(&mut s).unwrap().unwrap();
    assert!(r["log"][0].as_str().unwrap().contains("callback"), "{r}");
    assert_eq!(r["dialogCount"], 0);
}

/// `showColorPicker` with an RGB red, the answer, and the run's log line for the color it returns.
const PICK_RED: &str = "var c = new RGBColor(); c.red = 255; var p = app.showColorPicker(c); vc.log([p.typename, p.red, p.green, p.blue].join());";

#[test]
fn a_run_with_nobody_to_ask_takes_the_picked_color_from_answers() {
    let mut s = one_doc();
    let source = format!("{PICK_RED} var g = new GrayColor(); g.gray = 40; var q = app.showColorPicker(g); vc.log([q.typename, q.gray].join());");
    let r = headless(&mut s, &source, answers(&[json!({"kind": "colorPicker", "value": "#00FF00"}), json!({"kind": "colorPicker", "value": null})]))
        .unwrap();
    assert_eq!(r["log"], json!(["RGBColor,0,255,0", "GrayColor,40"]), "OK gives the picked color, Cancel the color given: {r}");
    let dialogs = r["dialogs"].as_array().unwrap();
    assert_eq!(dialogs.len(), 2);
    assert!(dialogs.iter().all(|d| d["kind"] == "colorPicker" && d["color"].is_object() && d.get("message").is_none()), "{r}");
    assert_eq!(dialogs[1]["answer"], Value::Null, "Cancel is listed as null");
    let cmyk = headless(
        &mut s,
        "var c = new CMYKColor(); c.cyan = 20; vc.log(app.showColorPicker(c).typename);",
        answers(&[json!({"kind": "colorPicker", "value": {"c": 0, "m": 100, "y": 100, "k": 0}})]),
    )
    .unwrap();
    assert_eq!(cmyk["log"], json!(["CMYKColor"]), "the picked color keeps its own model: {cmyk}");
}

#[test]
fn the_color_picker_ends_the_run_when_no_answer_is_left() {
    let mut s = one_doc();
    let before = art(&s);
    let edit = "vc.run('shape.rectangle', {x: 20, y: 0, width: 5, height: 5});";
    for (given, says) in [(json!([]), "no answer left"), (answers(&[json!({"kind": "prompt", "value": "x"})]), "is for prompt, not colorPicker")] {
        let source = format!("{edit} try {{ {PICK_RED} }} catch (e) {{ vc.log('caught'); }}");
        let e = headless(&mut s, &source, given).unwrap_err().to_string();
        assert!(e.contains("showColorPicker") && e.contains(says), "{e}");
        assert_eq!(art(&s), before, "the run's edit goes back");
        let report = s.script_report().unwrap();
        assert_eq!(report["log"], json!([]), "a missing answer cannot be caught");
        assert_eq!(report["dialogs"][0]["answer"], "missing", "{report}");
    }
    let a = headless(&mut s, "alert('x');", answers(&[json!({"kind": "colorPicker", "value": null})])).unwrap_err().to_string();
    assert!(a.contains("is for colorPicker, not alert"), "{a}");
}

#[test]
fn the_color_picker_refuses_what_is_not_a_solid_color() {
    let mut s = one_doc();
    let source = "var out = []; [undefined, 'red', new NoColor(), {typename: 'SpotColor', tint: 100}].forEach(function (c) {\
        try { app.showColorPicker(c); out.push('opened'); } catch (e) { out.push(e.name); } });\
        try { var big = new RGBColor(); big.red = 300; app.showColorPicker(big); } catch (e) { out.push(e.name); } vc.log(out.join());";
    let r = headless(&mut s, source, json!([])).unwrap();
    assert_eq!(r["log"], json!(["TypeError,TypeError,TypeError,TypeError,RangeError"]), "{r}");
    assert_eq!(r["dialogCount"], 0, "no picker opened");
    for bad in [
        json!("not a color"),
        json!([255, 0, 0]),
        json!({"model": "lab", "l": 120, "a": 0, "b": 0}),
        json!(true),
        json!("rgb 300 0 0"),
        json!("cmyk 0 0 0 101"),
        json!("gray -1"),
        json!("lab 50 200 0"),
        json!("rgb 255.000001 0 0"),
        json!([1.00000001, 0, 0]),
        json!({"c": 100.000001, "m": 0, "y": 0, "k": 0}),
        json!({"gray": 100.000001}),
        json!({"l": 100.000001, "a": 0, "b": 0}),
        json!({"model": "rgb", "r": 1.00000001, "g": 0, "b": 0}),
        json!({"model": "lab", "l": 50, "a": -128.000001, "b": 0}),
    ] {
        let e = headless(&mut s, PICK_RED, answers(&[json!({"kind": "colorPicker", "value": bad})])).unwrap_err().to_string();
        assert!(e.contains("color picker's answer"), "{bad}: {e}");
    }
    for good in [
        json!("rgb 255 0 0"),
        json!("cmyk 0 100 100 0"),
        json!("gray 100"),
        json!("lab 50 -128 128"),
        json!([1, 0, 0]),
        json!({"c": 0, "m": 100, "y": 100, "k": 0}),
        json!({"gray": 100}),
        json!({"l": 100, "a": -128, "b": 128}),
        json!({"model": "rgb", "r": 1, "g": 0, "b": 0}),
    ] {
        assert!(headless(&mut s, PICK_RED, answers(&[json!({"kind": "colorPicker", "value": good})])).is_ok(), "{good}");
    }
}

#[test]
fn a_framed_run_waits_at_the_color_picker() {
    let mut s = one_doc();
    framed(&mut s, &format!("{PICK_RED} var q = app.showColorPicker(p); vc.log(q.green);"));
    let d = s.script_dialog().unwrap();
    assert_eq!((d.kind, d.color), (DialogKind::ColorPicker, Some(vectorcraft_color::Color::rgb(1.0, 0.0, 0.0))));
    assert!(!s.script_answer(DialogAnswer::Ok), "an answer for another kind of dialog is refused");
    assert!(s.script_answer(DialogAnswer::ColorPicker(Some(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)))));
    assert!(pump(&mut s).is_none());
    assert_eq!(s.script_dialog().unwrap().color, Some(vectorcraft_color::Color::rgb(0.0, 0.0, 1.0)), "it opens on the color it is given");
    assert!(s.script_answer(DialogAnswer::ColorPicker(None)));
    let r = pump(&mut s).unwrap().unwrap();
    assert_eq!(r["log"], json!(["RGBColor,0,0,255", 0]), "{r}");
}

#[test]
fn a_script_color_picker_captures_swatches_from_its_working_document() {
    let mut s = one_doc();
    s.execute("file.new", &json!({})).unwrap();
    s.execute("swatch.new", &json!({"name": "Front document only", "color": "#3366cc"})).unwrap();
    framed(
        &mut s,
        "app.activeDocument = app.documents[1]; \
         vc.run('swatch.new', {name: 'Script document only', color: '#112233'}); \
         var color = new RGBColor(); color.red = 255; app.showColorPicker(color);",
    );

    let picker = s.script_dialog().unwrap();
    let source = picker.picker_document.expect("the picker carries the working document");
    assert!(
        source.swatches.iter().any(|swatch| swatch.name == "Script document only"),
        "picker swatches: {:?}",
        source.swatches.iter().map(|swatch| &swatch.name).collect::<Vec<_>>()
    );
    assert!(!source.swatches.iter().any(|swatch| swatch.name == "Front document only"));
    let front = &s.active().unwrap().doc;
    assert!(front.swatches.iter().any(|swatch| swatch.name == "Front document only"));
    assert!(s.script_answer(DialogAnswer::ColorPicker(None)));
    pump(&mut s).unwrap().unwrap();
}
