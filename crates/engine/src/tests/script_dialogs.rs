//! `alert`, `confirm` and `prompt` in a script: their arguments and results, the answers a run with
//! nobody to ask takes from `answers`, the wait in the app, Stop, and the report's `dialogs`.

use serde_json::{Value, json};

use crate::script::{DialogAnswer, dialogs};
use crate::*;

include!("support/script_dialogs.rs");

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
