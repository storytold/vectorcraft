//! Threaded type in the script object model: `nextFrame`, `previousFrame`, `story`,
//! `document.stories`, and the text of a story of several frames.

use serde_json::{Value, json};

use crate::*;

include!("support/script_threads.rs");

/// Reading a story whose text is larger than what one run may pass to and from the host stops
/// the run when the story's text is joined.
#[test]
fn joining_a_storys_text_counts_toward_the_runs_data_limit() {
    let text = "word ".repeat(40_000);
    let (mut s, _, _) = threaded(&text);
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(Some(100_000)));
    let r = run(&mut s, "vc.log(app.activeDocument.stories[0].length);");
    crate::script::TEST_BRIDGE_BYTES.with(|b| b.set(None));
    let e = r.map(|r| panic!("the run read a 200 KB story within a 100 KB limit: {r}")).unwrap_err().to_string();
    assert!(e.contains("more data to and from commands"), "{e}");
}

/// A story and its range keep the exact id of the frame they were read from, also past 2^53.
#[test]
fn a_story_read_from_a_frame_with_a_large_id_stays_with_that_frame() {
    let mut s = new_doc();
    // The second frame's id, 2^53 + 1, is not exact as a number.
    let big = 1u64 << 53;
    s.active_mut().unwrap().change_unsaved(|d| std::sync::Arc::make_mut(d).raise_next_id(big));
    let a = area(&mut s, 10.0, 120.0, 60.0, "One.");
    let b = area(&mut s, 150.0, 120.0, 60.0, "Two.");
    assert_eq!((a.0, b.0), (big, big + 1));
    s.execute("text.thread.setNeighbor", &json!({"id": a.0, "side": "next", "neighbor": b.0})).unwrap();
    let out = log(
        &mut s,
        "var st = app.activeDocument.stories[0].textFrames[1].story, r = st.textRange; vc.log(r.contents);\
         st.textFrames[0].nextFrame = null; vc.log(st.textFrames.length); vc.log(st.textFrames[0].contents); vc.log(st.typename);",
    );
    // The whole story flows into the first frame, so the second is empty once the link is broken.
    assert_eq!(out, vec![json!("One.Two."), json!(1), json!(""), json!("Story")]);
}
