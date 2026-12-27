//! The `lines`, `insertionPoints` and `textRanges` of text frames, text ranges and stories in the
//! script object model.

use serde_json::{Value, json};
use vectorcraft_text::FontDb;
use vectorcraft_text::test_fonts::{layouts_on_this_thread, steady_fonts};

use crate::*;

include!("support/script_text_lists.rs");

/// Laying the text out counts toward the data a run passes, as reading the text does.
#[test]
fn laying_out_lines_counts_toward_the_data_a_run_passes() {
    let (mut s, _) = doc_with(&"ab ".repeat(700));
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 17)));
    let read = run(&mut s, "app.activeDocument.textFrames[0].words.length;");
    let laid_out = run(&mut s, "app.activeDocument.textFrames[0].lines.length;");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    read.unwrap();
    let e = laid_out.unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

/// With no room to keep two frames' lines, each is laid out again and reads the same.
#[test]
fn lines_given_up_under_the_budget_read_the_same() {
    let _steady = steady_fonts(FontDb::global());
    let (mut s, _) = doc_with("one\ntwo");
    s.execute("text.create", &json!({"x": 20, "y": 200, "text": "six", "size": 12})).unwrap();
    let source = format!("{HELPERS} var g = app.activeDocument.textFrames[1]; for (var i = 0; i < 2; i++) vc.log([all(f.lines), all(g.lines)]);");
    let mut read = |budget: Option<usize>| {
        crate::script::TEST_INDEX_BUDGET.with(|b| b.set(budget));
        let before = layouts_on_this_thread();
        let out = run(&mut s, &source);
        crate::script::TEST_INDEX_BUDGET.with(|b| b.set(None));
        (layouts_on_this_thread() - before, out.unwrap()["log"].clone())
    };
    let (room, kept) = read(None);
    let (tight, again) = read(Some(1));
    let both = json!([["six"], ["one", "two"]]);
    assert_eq!(kept, json!([both, both]));
    assert_eq!(again, kept);
    // Four texts are read in turn, and only the first two are laid out when both are kept.
    assert_eq!(tight - room, 2);
}
