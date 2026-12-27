//! The `private-guides` rule: a test of a tool that checks the guides its snapping keeps, and not what
//! the tool draws.
//!
//! `t.snap.guides()` is a private list of the tool. `overlays` gives what the canvas shows, and can leave
//! a guide out, move it, or draw it for another point, so a test of the list passes when the user sees
//! another guide or none.
//!
//! The rule reports a test that reads `….snap.guides()` of a value and calls `overlays` nowhere, each itself
//! or through a test function of the file. The hit is at the read, or at the call of the test that leads to it. A
//! nested function or a closure that the test never uses does not count. A call of a method counts for each
//! method of the name, and a call that the file does not lead to a function counts for each function of the
//! name. The tests of the snapping itself, which have no tool around it (`snap.guides()`), are left out, as
//! are what the code under test reads and what a method of the test code reads.

use super::flow::{Callable, Span, callables, called, import_lines, is_method, receiver};
use super::reach::run_code;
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
    let all = callables(m);
    let drawn = |(from, to): Span| calls_at(&run, from, to).iter().any(|(_, name, method)| *method && name == "overlays");
    let mut hits = vec![];
    for t in &file.tests {
        let body = (t.open, t.close);
        let Some(at) = leads(file, &run, &all, &reads, body, 0) else { continue };
        let helpers = reached(file, &run, &all, body);
        if drawn(body) || helpers.iter().any(|&own| drawn(all[own].body)) {
            continue;
        }
        let note = "checks the private guides of the tool's snapping, and not what the tool draws".to_owned();
        let mut hit = super::shared_process::anywhere_in(file, t, file.hit(at, Rule::PrivateGuides, &t.name, note));
        // A change of any of them, or of an import that leads to one, can add the read, or take away the last
        // call of `overlays`.
        hit.gates.extend(helpers.iter().flat_map(|&own| file.lines.of(all[own].span.0)..=file.lines.of(all[own].span.1)));
        let code: Vec<Span> = helpers.iter().map(|&own| all[own].body).chain([body]).collect();
        // `run` leaves out what never runs.
        hit.gates.extend(import_lines(file, &run, &all, &code, &|_, _| true));
        hits.push(hit);
    }
    hits
}

/// The first of `reads` in the code, or the first call there that leads to one through the functions of the
/// test code.
fn leads(file: &File, run: &[u8], all: &[Callable], reads: &[usize], (from, to): Span, steps: usize) -> Option<usize> {
    if let Some(&at) = reads.iter().find(|at| (from..=to).contains(at)) {
        return Some(at);
    }
    let calls = calls_at(run, from, to).into_iter().filter(|(_, _, method)| !method && steps < STEPS);
    calls.into_iter().find_map(|(at, name, _)| {
        let mut helpers = called(file, all, &name, at).into_iter().filter(|&own| in_regions(&file.regions, all[own].span.0));
        helpers.any(|own| leads(file, run, all, reads, all[own].body, steps + 1).is_some()).then_some(at)
    })
}

/// The functions and the closures of the test code that the code calls, itself or through another one, as
/// indexes in `all`. The call of a method, and one that [`called`] leads to none, stand for each one of the name.
fn reached(file: &File, run: &[u8], all: &[Callable], body: Span) -> Vec<usize> {
    let mut found: Vec<usize> = vec![];
    let (mut code, mut next) = (body, 0);
    loop {
        for (at, name, method) in calls_at(run, code.0, code.1) {
            let mut own = if method { vec![] } else { called(file, all, &name, at) };
            if own.is_empty() {
                own = (0..all.len()).filter(|&i| all[i].name == name && (!method || is_method(&all[i]))).collect();
            }
            own.retain(|i| in_regions(&file.regions, all[*i].span.0) && !found.contains(i));
            found.extend(own);
        }
        let Some(&own) = found.get(next) else { return found };
        (code, next) = (all[own].body, next + 1);
    }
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
        // The tool draws its own overlays, and the test does not look at them.
        let tool = tool.replace("self.snap.guides()", "self.overlays(&cx())");
        let src = format!(
            "{tool}#[cfg(test)]\nmod tests {{\n    #[test]\n    fn t() {{\n        t.pointer();\n        assert!(t.snap.guides().is_empty());\n    }}\n}}\n"
        );
        let found: Vec<_> =
            lint_file("crates/x/src/tool.rs", &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "private-guides").collect();
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [11]);
        assert!(!touches(&found[0], Some(&BTreeSet::from([3]))), "a change of the tool is no change of the test");
    }

    #[test]
    fn a_function_of_the_same_name_that_the_test_does_not_call_does_not_count() {
        let module =
            |name: &str, value: &str| format!("mod {name} {{\n    pub fn has(t: &Tool) -> bool {{\n        !{value}.is_empty()\n    }}\n}}\n");
        let modules = [module("a", "t.snap.guides()"), module("b", "t.overlays(&cx())")].concat();
        let test = |body: &str| format!("{modules}#[test]\nfn t() {{\n    {body}\n}}\n");
        assert_eq!(hits(&test("assert!(a::has(&t));")).iter().map(|h| h.line).collect::<Vec<_>>(), [13]);
        assert_eq!(hits(&test("assert!(a::has(&t));\n    assert!(b::has(&t));")), []);
        // Another test that calls the other function changes nothing.
        let other = "#[test]\nfn u() {\n    assert!(b::has(&t));\n}\n";
        assert_eq!(hits(&format!("{}{other}", test("assert!(a::has(&t));"))).len(), 1);
        // A function that a method of the name stands beside.
        let kit = "impl Kit {\n    fn has(&self) -> bool {\n        !self.0.overlays(&cx()).is_empty()\n    }\n}\n\
                   fn has(t: &Tool) -> bool {\n    !t.snap.guides().is_empty()\n}\n";
        let test = |body: &str| format!("{kit}#[test]\nfn t() {{\n    {body}\n}}\n");
        assert_eq!(hits(&test("assert!(has(&t));")).len(), 1);
        assert_eq!(hits(&test("assert!(has(&t) && kit.has());")), []);
    }

    #[test]
    fn a_change_of_a_function_that_drew_the_overlays_is_a_change_of_the_hit() {
        let source = |shown: &str| {
            format!(
                "#[test]\nfn t() {{\n    assert!(has(&t));\n    assert!(shown(&t));\n}}\n\
                 fn has(t: &Tool) -> bool {{\n    !t.snap.guides().is_empty()\n}}\n\
                 fn shown(t: &Tool) -> bool {{\n    {shown}\n}}\n\
                 fn other() -> bool {{\n    true\n}}\n"
            )
        };
        assert_eq!(hits(&source("!t.overlays(&cx()).is_empty()")), []);
        let found = hits(&source("true"));
        assert_eq!(found.len(), 1);
        for (line, own) in [(7, true), (10, true), (13, false)] {
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), own, "line {line}");
        }
    }

    #[test]
    fn a_change_of_the_import_that_led_to_the_overlays_is_a_change_of_the_hit() {
        let module = |name: &str, value: &str| format!("mod {name} {{\n    pub fn shown(t: &Tool) -> bool {{\n        {value}\n    }}\n}}\n");
        let modules = [module("plain", "true"), module("drawn", "!t.overlays(&cx()).is_empty()")].concat();
        let far = "mod far {\n    use super::drawn::*;\n}\n";
        for (import, second, call, both) in [
            ("use plain::shown;", "use drawn::other;", "shown", false),
            ("use plain as kit;", "use drawn::other;", "self::kit::shown", false),
            ("use plain as kit;", "use kit::shown;", "shown", true),
            // The second line can have named the function before the change.
            ("use plain::*;", "use drawn::other;", "shown", true),
        ] {
            let body = format!("assert!({call}(&t));\n    assert!(!t.snap.guides().is_empty());");
            let test = format!("{modules}{import}\n{second}\n#[test]\nfn t() {{\n    {body}\n}}\n{far}");
            let found = hits(&test);
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [16], "{import} {call}");
            for (line, own) in [(3, true), (8, false), (11, true), (12, both), (19, false)] {
                assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), own, "{import} {call} line {line}");
            }
            assert_eq!(hits(&test.replace("use plain", "use drawn")), [], "{import} {call}");
        }
        // A field or a module of the name is not the function.
        for (line, own) in [
            ("let _ = Flag { shown: true };", false),
            ("let _ = Flag { shown : true };", false),
            ("shown::other();", false),
            ("let _ = Flag { shown: shown };", true),
            ("let _ = Flag { shown };", true),
            ("shown::<u8>(&t);", true),
        ] {
            let test = format!("{modules}use plain::shown;\n#[test]\nfn t() {{\n    {line}\n    assert!(!t.snap.guides().is_empty());\n}}\n");
            let found = hits(&test);
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [15], "{line}");
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([11]))), own, "{line}");
        }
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
