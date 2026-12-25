//! The `private-guides` rule: a test of a tool that checks the guides its snapping keeps, and not what
//! the tool draws.
//!
//! `t.snap.guides()` is a private list of the tool. `overlays` gives what the canvas shows, and can leave
//! a guide out, move it, or draw it for another point, so a test of the list passes when the user sees
//! another guide or none.
//!
//! The rule reports a test that reads `….snap.guides()` of a value and calls `overlays` nowhere, itself or
//! through a function of the file. A nested function or a closure that the test never uses does not count. The tests of the snapping itself, which have no tool around it
//! (`snap.guides()`), are left out.

use super::flow::receiver;
use super::reach::{Functions, run_code};
use super::{File, Hit, Rule, calls_at, contains, norm};

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"guides") || !contains(m, b"snap") {
        return vec![];
    }
    let mut functions = None;
    let mut hits = vec![];
    for t in &file.tests {
        let private = calls_at(&file.exec, t.open, t.close).into_iter().find(|(at, name, method)| {
            let (from, to) = receiver(m, *at);
            *method && name == "guides" && norm(&m[from..to]).ends_with(".snap")
        });
        let Some((at, ..)) = private else { continue };
        let functions = functions.get_or_insert_with(|| Functions::of(&run_code(m)));
        let drawn = |body| functions.calls_in(body).iter().any(|call| call.method && call.name == "overlays");
        if !functions.reached((t.open, t.close)).into_iter().any(drawn) {
            let note = "checks the private guides of the tool's snapping, and not what the tool draws".to_owned();
            hits.push(super::shared_process::anywhere_in(file, t, file.hit(at, Rule::PrivateGuides, &t.name, note)));
        }
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "private-guides").collect()
    }

    #[test]
    fn a_tool_test_of_the_private_guides_is_found_and_one_of_the_overlays_passes() {
        let test = |body: &str| format!("#[test]\nfn t() {{\n    t.pointer(&cx, &hover);\n    {body}\n}}\n");
        let found = hits(&test("assert!(!t.snap.guides().is_empty());"));
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [4]);
        assert!(touches(&found[0], Some(&BTreeSet::from([3]))), "a change of any line of the test is a change of the hit");
        assert!(finish(&found, 0, 1, "main").is_err());
        let closure = "let has = |t: &Tool, l: &str| t.snap.guides().iter().any(|o| label(o) == l);\n    assert!(has(&t, \"anchor\"));";
        assert_eq!(hits(&test(closure)).len(), 1);
        for pass in [
            "assert_eq!(labels(&t.overlays(&cx)), [\"anchor\"]);",
            "assert_eq!(labels(&t.overlays(&cx)), labels(t.snap.guides()));",
            "assert!(snap.guides().is_empty());",
        ] {
            assert_eq!(hits(&test(pass)), [], "{pass}");
        }
        let helper = format!("fn shown(t: &Tool) -> Vec<Overlay> {{\n    t.overlays(&cx())\n}}\n{}", test("assert_eq!(shown(&t), t.snap.guides());"));
        assert_eq!(hits(&helper), []);
    }

    #[test]
    fn overlays_in_a_function_or_a_closure_that_never_runs_do_not_count() {
        let test = |body: &str| format!("#[test]\nfn t() {{\n    {body}\n    assert!(!t.snap.guides().is_empty());\n}}\n");
        let nested = "fn shown(t: &Tool) -> Vec<Overlay> {\n        t.overlays(&cx())\n    }";
        let closure = "let shown = |t: &Tool| t.overlays(&cx);";
        for unused in [nested, closure] {
            assert_eq!(hits(&test(unused)).len(), 1, "{unused}");
            assert_eq!(hits(&test(&format!("{unused}\n    assert_eq!(shown(&t).len(), 1);"))), [], "{unused}");
        }
    }
}
