//! The `settled-copies` rule: code that gives every object in some art its own random values, also the keys of a
//! blend and the sources of a repeat.
//!
//! `settle_own` replaces Random in the Transform effects of an object with the values that its id gives. The
//! steps of a blend and the copies of a repeat are drawn with the effects of their keys and sources under id 0.
//! After `settle_own` on a key, the steps have the values of that key, and they move.
//!
//! In code that ships, the rule reports a call of `settle_own` that every object in some art gets:
//!
//! - one at the top level of a function that reads `children_mut` and calls itself;
//! - one at the top level of a `for` over `children_mut`, or of a closure that a method gets on it.
//!
//! These are not reported:
//!
//! - A function that names both `Blend` and `Repeat`, as one that leaves out what is in them does.
//! - A call in an `if` or a `match`, which can choose the objects by their id or their kind.
//!
//! The rule does not find a function that calls itself through another one, and it does not know which objects the
//! art can have.

use super::flow::{Callable, callables, receiver};
use super::loops::{loops, shipped};
use super::name_scopes::binders;
use super::{File, Hit, Rule, calls_at, closure_body_start, contains, enclosing_block, enclosing_open, is_ident, words};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"settle_own") || !contains(&file.m, b"children_mut") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let functions: Vec<Callable> = callables(m).into_iter().filter(|c| c.scope.is_none()).collect();
    let owner = |at: usize| functions.iter().filter(|c| c.body.0 < at && at < c.body.1).max_by_key(|c| c.body.0);
    let is_run = |at: usize| !m[..at].trim_ascii_end().ends_with(b"fn");
    let mut hits = vec![];
    for (at, name, _) in calls_at(m, 0, m.len()) {
        if name != "settle_own" || !is_run(at) {
            continue;
        }
        let Some(own) = owner(at) else { continue };
        let names = |word: &str| !words(m, word.as_bytes(), own.body.0, own.body.1).is_empty();
        if names("Blend") && names("Repeat") {
            continue;
        }
        let calls_itself = || {
            let is_own = |at: usize| is_run(at) && owner(at).is_some_and(|other| other.span == own.span);
            calls_at(m, own.body.0, own.body.1).into_iter().any(|(at, name, _)| name == own.name && is_own(at))
        };
        let of_function = enclosing_block(m, at).is_some_and(|(open, _)| open == own.body.0);
        if is_for_each_member(m, at) || of_function && names("children_mut") && calls_itself() {
            let note = "gives the keys of a blend and the sources of a repeat the random values of their own ids".to_owned();
            hits.push(file.hit(at, Rule::SettledCopies, "", note));
        }
    }
    hits
}

/// Whether the code at `at` is at the top level of a `for` over `children_mut`, or of a closure that a method gets on
/// what `children_mut` gives.
fn is_for_each_member(m: &[u8], at: usize) -> bool {
    let Some((block, _)) = enclosing_block(m, at) else { return false };
    let reads_members = |from: usize, to: usize| !words(m, b"children_mut", from, to).is_empty();
    if loops(m).iter().any(|l| l.open == block && reads_members(l.start, l.open)) {
        return true;
    }
    let binders = binders(m);
    let around = binders.closures().iter().rev().find(|c| c.close < at && c.end.is_some_and(|end| at < end));
    around.is_some_and(|closure| {
        // The block of the closure, or one around the closure when its body is an expression.
        let is_top = block < closure.open || block == closure_body_start(m, closure.close, m.len());
        let method = enclosing_open(m, closure.open).map(|open| {
            let head = m[..open].trim_ascii_end();
            head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()
        });
        is_top && method.map(|name| receiver(m, name)).is_some_and(|(from, to)| reads_members(from, to))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
    use super::Hit;

    const FILE: &str = "crates/flatten/src/copies.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "settled-copies").collect()
    }

    fn lines_of(src: &str) -> Vec<usize> {
        hits_in(FILE, src).iter().map(|h| h.line).collect()
    }

    const PLAIN: &str = "fn settle(n: &mut Node) {\n    random_transform::settle_own(n);\n    \
         n.children_mut().into_iter().flatten().for_each(|c| settle(Arc::make_mut(c)));\n}\n";

    #[test]
    fn a_walk_that_settles_every_object_is_reported() {
        assert_eq!(lines_of(PLAIN), [2]);
        // In a function of another one, and a member kept out for another reason.
        assert_eq!(lines_of(&format!("fn copied(d: &mut Document, n: &mut Node) {{\n{PLAIN}    settle(n);\n}}\n")), [3]);
        let compound = PLAIN.replace("    n.children_mut()", "    if !matches!(n.kind, NodeKind::Compound { .. }) { n.children_mut()") + "}\n";
        assert_eq!(lines_of(&compound), [2]);
        for members in [
            "    for c in n.children_mut().into_iter().flatten() {\n        settle_own(Arc::make_mut(c));\n    }\n",
            "    n.children_mut().into_iter().flatten().for_each(|c|\n        settle_own(Arc::make_mut(c)));\n",
            "    n.children_mut().into_iter().flatten().for_each(|c| {\n        settle_own(Arc::make_mut(c));\n    });\n",
        ] {
            assert_eq!(lines_of(&format!("fn settle(n: &mut Node) {{\n{members}}}\n")), [3], "{members}");
        }
    }

    #[test]
    fn a_walk_that_chooses_its_objects_is_not_reported() {
        let kept = "    if matches!(n.kind, NodeKind::Blend { .. } | NodeKind::Repeat(_)) {\n        return;\n    }\n    n.children_mut()";
        let only_generated = "    if n.id == NodeId(0) {\n        random_transform::settle_own(n);\n    }\n";
        for src in [
            PLAIN.replace("    n.children_mut()", kept),
            PLAIN.replace("    random_transform::settle_own(n);\n", only_generated),
            // The object alone, and a function that has nothing to do with it.
            "fn copied(n: &mut Node) {\n    settle_own(n);\n    n.children_mut();\n}\n".to_owned(),
            "fn copied(n: &mut Node) {\n    settle_own(n);\n    names.iter().for_each(|c| copied(c));\n}\n".to_owned(),
            "fn copied(n: &mut Node) {\n    names.iter().for_each(|c| settle_own(c));\n    n.children_mut();\n}\n".to_owned(),
            "pub fn settle_own(n: &mut Node) {\n    n.children_mut();\n}\n".to_owned(),
        ] {
            assert_ne!(src, PLAIN);
            assert_eq!(lines_of(&src).len(), 0, "{src}");
        }
        assert_eq!(hits_in("crates/flatten/src/tests.rs", PLAIN).len(), 0, "a test");
    }

    #[test]
    fn a_call_takes_a_reason() {
        let failed = finish(&hits_in(FILE, PLAIN), 0, 1, "main").unwrap_err();
        assert!(failed.contains("settled-copies") && failed.contains("settle_random"), "{failed}");
        let allowed = PLAIN.replace("    random", "    // test-lint: allow settled-copies the art is made of paths\n    random");
        assert_ne!(allowed, PLAIN);
        assert_eq!(lines_of(&allowed).len(), 0);
    }
}
