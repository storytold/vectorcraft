//! A centerline traced away from its command and handed to it.
use super::{COMMAND, CenterlineFound, CenterlineRun, TRACES};
use crate::{EngineError, Session};
use serde_json::{Value, json};
use std::sync::Arc;
use vectorcraft_doc::NodeId;
use vectorcraft_doc::cancel::CancelToken;

/// A document with a bar selected → the bar's id.
fn bar() -> (Session, u64) {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":400,"height":400})).unwrap();
    let id = s.execute("shape.rectangle", &json!({"x":40,"y":40,"width":100,"height":16})).unwrap()["id"].as_u64().unwrap();
    (s, id)
}

/// What `run` traces, on another thread.
fn traced(run: CenterlineRun) -> Arc<CenterlineFound> {
    Arc::new(std::thread::spawn(move || run.run(&CancelToken::new())).join().unwrap())
}

/// Runs the command → its answer and how many times it traced.
fn execute(s: &mut Session, p: &Value) -> (crate::Result<Value>, usize) {
    let before = TRACES.get();
    let answer = s.execute(COMMAND, p);
    (answer, TRACES.get() - before)
}

#[test]
fn a_handed_in_result_is_applied_once_without_tracing_again() {
    let (mut s, source) = bar();
    let found = traced(CenterlineRun::prepare(&s, &json!({})).unwrap());
    found.hand_in(&mut s);
    // What is traced does not depend on `keepOriginal`.
    let (answer, traces) = execute(&mut s, &json!({"keepOriginal":true}));
    let handed = answer.unwrap()["ids"][0].as_u64().unwrap();
    assert_eq!(traces, 0);
    let doc = s.doc().unwrap().doc.clone();
    assert!(doc.node(NodeId(source)).is_some());

    s.execute("edit.undo", &json!({})).unwrap();
    let (answer, traces) = execute(&mut s, &json!({"keepOriginal":true,"ids":[source]}));
    assert_eq!(traces, 1, "the result was used up");
    let own = answer.unwrap()["ids"][0].as_u64().unwrap();
    let (own, handed) = (s.doc().unwrap().doc.node(NodeId(own)).unwrap(), doc.node(NodeId(handed)).unwrap());
    assert_eq!((own.path_data(), own.appearance.stroke()), (handed.path_data(), handed.appearance.stroke()));
}

#[test]
fn a_result_for_other_settings_shapes_or_art_is_not_applied() {
    let (mut s, source) = bar();
    let found = traced(CenterlineRun::prepare(&s, &json!({"tolerance":1})).unwrap());
    found.hand_in(&mut s);
    let (answer, traces) = execute(&mut s, &json!({"tolerance":2}));
    assert!(answer.is_ok());
    assert_eq!(traces, 1, "other settings");

    s.execute("edit.undo", &json!({})).unwrap();
    let second = s.execute("shape.rectangle", &json!({"x":40,"y":200,"width":100,"height":16})).unwrap()["id"].clone();
    let found = traced(CenterlineRun::prepare(&s, &json!({"ids":[source]})).unwrap());
    found.hand_in(&mut s);
    let (answer, traces) = execute(&mut s, &json!({"ids":[second]}));
    assert!(answer.is_ok());
    assert_eq!(traces, 1, "another shape");

    s.execute("edit.undo", &json!({})).unwrap();
    let found = traced(CenterlineRun::prepare(&s, &json!({"ids":[source]})).unwrap());
    s.execute("object.move", &json!({"ids":[source],"dx":0,"dy":30})).unwrap();
    found.hand_in(&mut s);
    let (answer, traces) = execute(&mut s, &json!({"ids":[source]}));
    assert!(answer.is_ok());
    assert_eq!(traces, 1, "the shape moved since");
}

#[test]
fn a_handed_in_refusal_or_cancellation_ends_the_command_without_a_change() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width":1200,"height":1200})).unwrap();
    s.execute("shape.rectangle", &json!({"x":0,"y":0,"width":1000,"height":1000})).unwrap();
    let before = s.doc().unwrap().doc.clone();
    let own = execute(&mut s, &json!({})).0.unwrap_err().to_string();
    traced(CenterlineRun::prepare(&s, &json!({})).unwrap()).hand_in(&mut s);
    let (answer, traces) = execute(&mut s, &json!({}));
    assert_eq!((answer.unwrap_err().to_string(), traces), (own, 0));

    let token = CancelToken::new();
    token.cancel();
    Arc::new(CenterlineRun::prepare(&s, &json!({"tolerance":2})).unwrap().run(&token)).hand_in(&mut s);
    let (answer, traces) = execute(&mut s, &json!({"tolerance":2}));
    assert!(matches!(answer, Err(EngineError::Cancelled)), "{answer:?}");
    assert_eq!(traces, 0);

    // A panic on the thread.
    let mut found = CenterlineRun::prepare(&s, &json!({})).unwrap().run(&token);
    found.strokes = Err(EngineError::Internal { cmd: COMMAND.into(), msg: "boom".into() });
    Arc::new(found).hand_in(&mut s);
    let (answer, traces) = execute(&mut s, &json!({}));
    assert!(matches!(&answer, Err(EngineError::Internal { msg, .. }) if msg == "boom"), "{answer:?}");
    assert_eq!(traces, 0);
    assert_eq!(s.doc().unwrap().doc, before);
}

/// Each preview starts from the art and the selection the interaction began with, whatever the last one left.
#[test]
fn a_run_prepared_during_a_preview_traces_the_art_before_it() {
    let (mut s, _) = bar();
    let before = CenterlineRun::prepare(&s, &json!({})).unwrap();
    s.begin_interaction("Centerline").unwrap();
    s.preview(COMMAND, &json!({})).unwrap();
    let during = CenterlineRun::prepare(&s, &json!({})).unwrap();
    assert!(during == before);
    traced(during).hand_in(&mut s);
    let traces = TRACES.get();
    s.preview(COMMAND, &json!({})).unwrap();
    assert_eq!(TRACES.get(), traces, "the next preview takes the result");
}

#[test]
fn a_run_is_for_its_own_settings_objects_and_art() {
    let (mut s, source) = bar();
    let run = CenterlineRun::prepare(&s, &json!({})).unwrap();
    assert!(run.is_for(&s, &json!({"keepOriginal":true})));
    for p in [json!({"tolerance":2}), json!({"tolerance":0}), json!({"tolerence":1}), json!({"ids":[source]})] {
        assert!(!run.is_for(&s, &p), "{p}");
    }
    s.execute("select.none", &json!({})).unwrap();
    assert!(!run.is_for(&s, &json!({})), "another selection");

    let run = CenterlineRun::prepare(&s, &json!({"ids":[source]})).unwrap();
    s.execute("object.move", &json!({"ids":[source],"dx":0,"dy":30})).unwrap();
    assert!(!run.is_for(&s, &json!({"ids":[source]})), "another version of the document");
}

#[test]
fn prepare_refuses_bad_values_and_objects() {
    let (mut s, source) = bar();
    for p in [
        json!({"tolerance":0}),
        json!({"tolerance":"wide"}),
        json!({"variableWidth":1}),
        json!({"keepOriginal":1}),
        json!({"tolerence":1}),
        json!({"ids":null}),
        json!({"ids":[source, 999_999]}),
    ] {
        assert!(CenterlineRun::prepare(&s, &p).is_err(), "{p}");
    }
    let run = CenterlineRun::prepare(&s, &json!({})).unwrap();
    s.doc_mut().unwrap().selection.symbol_part = Some(vectorcraft_doc::SymbolPart { instance: NodeId(source), path: vec![0] });
    assert!(CenterlineRun::prepare(&s, &json!({})).is_err(), "a part of a symbol instance");
    assert!(!run.is_for(&s, &json!({})));

    s.execute("guide.add", &json!({"vertical":true,"pos":60})).unwrap();
    let guide = s.doc().unwrap().doc.ruler_guides()[0].id.unwrap();
    assert!(CenterlineRun::prepare(&s, &json!({"ids":[guide.0]})).is_err(), "a ruler guide");

    s.execute("select.none", &json!({})).unwrap();
    assert!(CenterlineRun::prepare(&s, &json!({})).is_err(), "nothing selected");
    assert!(CenterlineRun::prepare(&s, &json!({"ids":[source]})).is_ok());
}
