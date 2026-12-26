//! The text a script selects: `TextRange.select` and `deSelect`, `textSelection`, and `selection`
//! while text is selected.

use serde_json::{Value, json};

use crate::*;

include!("support/script_text_selection.rs");

/// The pasted text is counted before anything else of the paste, so a text past the limit ends the
/// run where a short one gives the error of the locked frame, which the script catches.
#[test]
fn pasted_text_counts_toward_the_runs_data_limit_before_it_is_put_in() {
    let ends = |text: &str| {
        let (mut s, ..) = threaded();
        s.execute("clipboard.importText", &json!({"text": text})).unwrap();
        let source = "var st = app.activeDocument.stories[0]; st.textFrames[1].locked = true; st.textRange.select();\
                      try { app.paste(); vc.log('pasted'); } catch (e) { vc.log(e.message.indexOf('Cannot edit TextFrame')); }";
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 15)));
        let r = run(&mut s, source);
        crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
        r.map(|r| r["log"].clone()).map_err(|e| e.to_string())
    };
    assert_eq!(ends("ab cd"), Ok(json!([0])));
    let e = ends(&"ab ".repeat(11_000)).unwrap_err();
    assert!(e.contains("more data"), "{e}");
}

/// Selecting text and reading the text selection of a long frame count the frame's text toward the
/// data a run passes, and the same calls on a short one do not reach the limit.
#[test]
fn text_selections_count_the_text_they_read_toward_the_runs_data_limit() {
    for call in ["a.select();", "a.textSelection;", "b.deSelect();", "d.selection;"] {
        let source = format!("{FRAME} var a = t.words[0], b = t.words[1]; a.select(); for (var i = 0; i < 50; i++) {{ {call} }}");
        let ends = |text: &str| {
            let (mut s, _) = doc_with(text);
            crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 17)));
            let r = run(&mut s, &source);
            crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
            r.err().map(|e| e.to_string())
        };
        assert_eq!(ends("ab cd"), None, "{call}");
        let e = ends(&"ab ".repeat(1400)).unwrap_or_default();
        assert!(e.contains("more data"), "{call} {e}");
    }
}
