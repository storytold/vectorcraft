//! Fonts that a host's font index lists (storytold/craft-contrib RFC-0034): `text.missingFonts` says
//! which are on their way or couldn't be loaded, and `text.retryHostFont` asks again for one that
//! couldn't.

use serde_json::{Value, json};
use vectorcraft_text::{FontDb, Settled};

use crate::Session;

const FAMILY: &str = "Retry Host Family";

/// An index of [`FAMILY`] with a Regular face, whose file is never fetched.
fn index() -> Vec<u8> {
    json!({
        "schema": 1, "version": "1.0", "source": "test-host", "commit": "0".repeat(40),
        "source_info": {"id": "test-host", "name": "A test's fonts", "file_urls": ["https://fonts.test/{path}"]},
        "families": [{"family": FAMILY, "license": "OFL", "files": [
            {"path": "f/Regular.ttf", "size": 9, "sha256": "0".repeat(64), "style": "normal", "weight": 400}
        ]}]
    })
    .to_string()
    .into_bytes()
}

/// `hostFont` of the row of `family` in `text.missingFonts`' answer.
fn host_font(s: &mut Session, family: &str) -> Value {
    let answer = s.execute("text.missingFonts", &json!({})).unwrap();
    let row = answer["fonts"].as_array().unwrap().iter().find(|f| f["family"] == family);
    row.unwrap_or_else(|| panic!("{family} is listed: {answer}"))["hostFont"].clone()
}

/// The host's indexes are the whole process's, so this test has one of its own.
#[test]
fn a_host_font_that_could_not_be_loaded_is_asked_for_again() {
    if !crate::tests::in_own_process("tests::retry_host_font::a_host_font_that_could_not_be_loaded_is_asked_for_again") {
        return;
    }
    let db = FontDb::global();
    db.set_host_indexes(vec![("page".into(), index())]).unwrap();
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 300, "height": 300})).unwrap();
    for (y, font) in [(20.0, FAMILY), (60.0, "No Such Font Family")] {
        s.execute("text.create", &json!({"x": 10, "y": y, "text": "Ab", "font": font})).unwrap();
    }
    let retry = |s: &mut Session, family: &str| s.execute("text.retryHostFont", &json!({"family": family}));

    let face = db.take_face_requests(usize::MAX).pop().expect("type set in it asks for it");
    assert_eq!(host_font(&mut s, FAMILY), "pending");
    assert_eq!(host_font(&mut s, "No Such Font Family"), Value::Null, "no host has it");
    assert!(retry(&mut s, FAMILY).is_err(), "it is on its way");

    assert!(matches!(db.settle(&face, Err("HTTP 503".into())), Settled::Refused(_)));
    assert_eq!(host_font(&mut s, FAMILY), "failed");
    assert!(db.take_face_requests(usize::MAX).is_empty());
    // A batch played back once the font arrived would fail over this step, and lose the others.
    let retry_step = json!({"command": "text.retryHostFont", "params": {"family": FAMILY}});
    let type_step = json!({"command": "text.create", "params": {"x": 10, "y": 90, "text": "Ab"}});
    for (command, params) in
        [("command.batch", json!({"commands": [type_step, retry_step]})), ("action.batch", json!({"folder": ".", "commands": [retry_step]}))]
    {
        let e = s.execute(command, &params).unwrap_err().to_string();
        assert!(e.contains("`text.retryHostFont` runs on its own, not as a batch step"), "{command}: {e}");
    }
    s.begin_interaction("Preview").unwrap();
    let e = s.preview("text.retryHostFont", &retry_step["params"]).unwrap_err().to_string();
    s.cancel_interaction().unwrap();
    assert!(e.contains("`text.retryHostFont` runs on its own, not as a preview"), "{e}");
    assert_eq!(host_font(&mut s, FAMILY), "failed", "a refused step asks for nothing");
    let (steps, doc) = (crate::tests::history(&s), std::sync::Arc::clone(&s.active().unwrap().doc));
    let journaled = s.journal.len();
    retry(&mut s, FAMILY).unwrap();
    assert_eq!(s.journal.len(), journaled, "not journaled, so no action records it");
    assert!(!vectorcraft_engine::waits_for_tool_edit("text.retryHostFont"), "the active tool's edit goes on");
    assert_eq!(crate::tests::history(&s), steps, "no undo step");
    assert!(std::sync::Arc::ptr_eq(&doc, &s.active().unwrap().doc), "no edit");
    assert_eq!(host_font(&mut s, FAMILY), "pending");
    assert_eq!(db.take_face_requests(usize::MAX).len(), 1, "the host is asked for it once more");

    for junk in [json!({}), json!({"family": " "}), json!({"family": 3}), json!({"family": FAMILY, "style": 3}), json!({"family": "x".repeat(300)})] {
        assert!(s.execute("text.retryHostFont", &junk).is_err(), "{junk}");
    }
    assert!(retry(&mut s, "No Such Font Family").is_err(), "no host has it");
}
