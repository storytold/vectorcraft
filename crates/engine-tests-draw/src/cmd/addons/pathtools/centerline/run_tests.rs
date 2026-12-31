//! A centerline traced away from its command and handed to it.

use super::CenterlineRun;
use crate::Session;
use serde_json::json;
use vectorcraft_doc::NodeId;

include!("../../../../../../engine/src/tests/support/cmd/addons/pathtools/centerline/run_tests.rs");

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
