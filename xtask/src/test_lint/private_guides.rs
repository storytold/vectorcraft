//! The `private-guides` rule: a test of a tool that checks the guides its snapping keeps, and not what
//! the tool draws.
//!
//! `t.snap.guides()` is a private list of the tool. `overlays` gives what the canvas shows, and can leave
//! a guide out, move it, or draw it for another point, so a test of the list passes when the user sees
//! another guide or none.
//!
//! The rule reports a test that reads `….snap.guides()` of a value and calls `overlays` nowhere, each itself
//! or through a function of the file. The hit is at the read, or at the call of the test that leads to it. A
//! nested function or a closure that the test never uses does not count. The tests of the snapping itself,
//! which have no tool around it (`snap.guides()`), are left out, as are what the code under test reads and
//! what a method of the test code reads.

use super::flow::{Callable, callables, called, receiver};
use super::reach::{Functions, run_code};
use super::{File, Hit, Rule, calls_at, contains, in_regions, norm};

/// How many functions of the file a test is followed through to a read.
const STEPS: usize = 4;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"guides") || !contains(m, b"snap") {
        return vec![];
    }
    let run = run_code(m);
    let private = calls_at(&run, 0, run.len()).into_iter().filter(|(at, name, method)| {
        let (from, to) = receiver(m, *at);
        *method && name == "guides" && in_regions(&file.regions, *at) && norm(&m[from..to]).ends_with(".snap")
    });
    let reads: Vec<usize> = private.map(|(at, ..)| at).collect();
    if reads.is_empty() {
        return vec![];
    }
    let (functions, all) = (Functions::of(&run), callables(m));
    let drawn = |body| functions.calls_in(body).iter().any(|call| call.method && call.name == "overlays");
    let mut hits = vec![];
    for t in &file.tests {
        let body = (t.open, t.close);
        let Some((at, through)) = leads(file, &run, &all, &reads, body, 0) else { continue };
        if functions.reached(body).into_iter().any(drawn) {
            continue;
        }
        let note = "checks the private guides of the tool's snapping, and not what the tool draws".to_owned();
        let mut hit = super::shared_process::anywhere_in(file, t, file.hit(at, Rule::PrivateGuides, &t.name, note));
        hit.gates.extend(through.into_iter().flat_map(|own| file.lines.of(all[own].span.0)..=file.lines.of(all[own].span.1)));
        hits.push(hit);
    }
    hits
}

/// The first of `reads` in the code, or the first call there that leads to one, with the indexes in `all` of
/// the functions of the test code on the way.
fn leads(file: &File, run: &[u8], all: &[Callable], reads: &[usize], (from, to): (usize, usize), steps: usize) -> Option<(usize, Vec<usize>)> {
    if let Some(&at) = reads.iter().find(|at| (from..=to).contains(at)) {
        return Some((at, vec![]));
    }
    let calls = calls_at(run, from, to).into_iter().filter(|(_, _, method)| !method && steps < STEPS);
    calls.into_iter().find_map(|(at, name, _)| {
        let helpers = called(file, all, &name, at).into_iter().filter(|&own| in_regions(&file.regions, all[own].span.0));
        helpers.into_iter().find_map(|own| {
            let (_, mut through) = leads(file, run, all, reads, all[own].body, steps + 1)?;
            through.push(own);
            Some((at, through))
        })
    })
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
    fn a_function_of_the_file_that_reads_the_private_guides_is_followed() {
        let test = "#[test]\nfn t() {\n    t.pointer(&cx, &hover);\n    assert!(has(&t, \"anchor\"));\n}\n";
        let has = "fn has(t: &Tool, l: &str) -> bool {\n    kept(t).any(|o| label(o) == l)\n}\n\
                   fn kept(t: &Tool) -> impl Iterator<Item = &Overlay> {\n    t.snap.guides().iter()\n}\n";
        let found = hits(&format!("{test}{has}"));
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [4], "the call of the test");
        for line in [3, 7, 10] {
            assert!(touches(&found[0], Some(&BTreeSet::from([line]))), "line {line}");
        }
        assert_eq!(hits(&format!("{test}{}", has.replace("t.snap.guides()", "t.overlays(&cx())"))), []);
        let both = has.replace("    t.snap", "    assert_eq!(t.overlays(&cx()), t.snap.guides());\n    t.snap");
        assert_eq!(hits(&format!("{test}{both}")), []);
        // Two tests that each have a closure of the name.
        let other =
            "#[test]\nfn u() {\n    let has = |t: &Tool| !t.snap.guides().is_empty();\n    assert_eq!(has(&t), !t.overlays(&cx).is_empty());\n}\n";
        let own = "#[test]\nfn t() {\n    let has = |s: &str| list.contains(s);\n    assert!(has(\"x\"));\n}\n";
        assert_eq!(hits(&format!("{other}{own}")), []);
        // The tool reads its own guides, and the test calls the tool.
        let tool = "impl Tool {\n    fn pointer(&mut self) {\n        self.shown = self.snap.guides().len();\n    }\n}\n";
        let inline = |body: &str| {
            let src = format!("{tool}#[cfg(test)]\nmod tests {{\n    #[test]\n    fn t() {{\n        t.pointer();\n        {body}\n    }}\n}}\n");
            lint_file("crates/x/src/tool.rs", &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "private-guides").count()
        };
        assert_eq!(inline("assert_eq!(t.shown, 1);"), 0);
        assert_eq!(inline("assert_eq!(t.snap.guides().len(), 1);"), 1);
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
