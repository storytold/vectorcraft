//! Type in the script object model: `textFrames`, text ranges, their attributes and `textFonts`.

use serde_json::{Value, json};

use crate::*;

include!("support/script_text.rs");

/// Making a frame's offset tables again after they were given up under the index budget counts
/// toward the data a run passes, so reading two long frames in turn, when only one frame's tables
/// fit, ends the run where the same reads with room for both do not.
#[test]
fn index_rebuilds_count_toward_the_data_a_run_passes() {
    let text = "ab ".repeat(700);
    let (mut s, _) = doc_with(&text);
    s.execute("text.create", &json!({"x": 20, "y": 200, "text": text, "size": 12})).unwrap();
    let source = "var f = app.activeDocument.textFrames, n = 0;\
                  for (var i = 0; i < 100; i++) n += f[0].textRange.length + f[1].textRange.length;";
    // 200 reads of 2,100 characters made again are about 420 KB, over a 128 KiB limit.
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(1 << 17)));
    let room = run(&mut s, source);
    // One frame's tables are about 50 KB, so the budget holds one frame's and not both.
    crate::script::TEST_INDEX_BUDGET.with(|b| b.set(Some(80 << 10)));
    let tight = run(&mut s, source);
    crate::script::TEST_INDEX_BUDGET.with(|b| b.set(None));
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    room.unwrap();
    let e = tight.unwrap_err().to_string();
    assert!(e.contains("passed more data"), "{e}");
}

#[test]
fn type_made_with_a_large_id_is_the_new_type() {
    let mut s = Session::new();
    s.execute("file.new", &json!({"width": 400, "height": 300})).unwrap();
    // The second frame's id, 2^53 + 1, is not exact as a number.
    let big = 1u64 << 53;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let out = log(
        &mut s,
        "var d = app.activeDocument, a = d.textFrames.add(), b = d.textFrames.pointText([5, 5]); b.contents = 'second';\
         vc.log([a === b, a.contents, b.createOutline().typename]);",
    );
    assert_eq!(out, vec![json!([false, "", "GroupItem"])]);
    assert_eq!(plain(&s, NodeId(big)), "");
}
