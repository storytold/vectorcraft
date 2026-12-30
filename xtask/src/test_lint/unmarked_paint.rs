//! The `unmarked-clip-paint` rule: what a clipping path paints, taken apart from it for the effects of a
//! symbol instance, without the mark that keeps those effects off it.
//!
//! The effects on an instance's fill and stroke go to the fills and strokes of the art in its symbol, but
//! not to what clipping type paints. That art is found by its mark
//! (`NodeExtras::clip_type_paint`), which `mark_clip_paint` in `crates/effects/src/reshape.rs` sets.
//! Paint without the mark takes the effects of the instance on top of its own.
//!
//! The rule reads the code of `crates/effects/src` that ships. In `reshape.rs`, and in every function that
//! names one of the types that such an evaluation holds ([`FOR_INSTANCE`]), it reports each call that takes
//! the paint from the clipping path, unless the function also names `mark_clip_paint`. A function that
//! gives each part to a `visit` of its caller leaves the mark to the caller. The rule does not check that
//! every part is marked, or which parts such a `visit` gets. In another file it does not find a function
//! that names none of the types and is called while such an evaluation runs.

use super::flow::{Callable, arguments, callables};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, words};

/// The code that applies the effects of an instance.
const RESHAPE: &str = "crates/effects/src/reshape";

/// What a function holds while the art it makes is for an instance with such effects.
const FOR_INSTANCE: [&str; 4] = ["RowTransfer", "MarkedStrokes", "MarkedCharacterStrokes", "TypeRows"];

/// The functions that take the paint from a clipping path.
const TAKES_PAINT: [&str; 6] = [
    "separate_clip",
    "separate_clip_with",
    "separate_type_clip",
    "separate_type_clip_with",
    "try_separate_type_clip",
    "try_separate_type_clip_reserving",
];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let takes_any = || contains(&file.m, b"clip_paint") || contains(&file.m, b"separate_");
    if !file.path.starts_with("crates/effects/src/") || !takes_any() {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut functions = callables(m);
    // A named closure has a scope, and it belongs to the function around it.
    functions.retain(|c| c.scope.is_none());
    let owner = |at: usize| functions.iter().filter(|c| c.body.0 < at && at < c.body.1).max_by_key(|c| c.body.0);
    // In the signature of a function or in its own body.
    let names = |c: &Callable, word: &str| {
        words(m, word.as_bytes(), c.span.0, c.body.1).into_iter().any(|at| at < c.body.0 || owner(at).is_some_and(|own| own.body == c.body))
    };
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !(if method { name == "clip_paint" } else { TAKES_PAINT.contains(&name.as_str()) }) {
            continue;
        }
        let Some(own) = owner(at) else { continue };
        let for_instance = file.path.starts_with(RESHAPE) || FOR_INSTANCE.iter().any(|word| names(own, word));
        // The caller's `visit` gets the parts: in the arguments of the call, or in calls after `clip_paint`.
        let handed_on = if method {
            calls_at(m, at, own.body.1).iter().any(|(_, name, _)| name == "visit")
        } else {
            arguments(m, at).iter().any(|&(from, to)| !words(m, b"visit", from, to).is_empty())
        };
        if !for_instance || handed_on || names(own, "mark_clip_paint") {
            continue;
        }
        let note = format!("`{name}` takes what a clipping path paints from it, and nothing marks that art");
        hits.push(file.hit(at, Rule::UnmarkedClipPaint, "", note));
    }
    hits
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/effects/src/reshape.rs";
    const OTHER: &str = "crates/effects/src/group.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unmarked-clip-paint").collect()
    }

    fn lines(path: &str, src: &str) -> Vec<usize> {
        hits_in(path, src).iter().map(|h| h.line).collect()
    }

    const FRAME: &str = "fn frame(n: &Node) -> Option<Node> {\n    let paint = n.clipping_path()?.clip_paint();\n    Some(wrap(n, paint.background, paint.stroke))\n}\n";

    #[test]
    fn paint_taken_from_a_clipping_path_without_the_mark_is_reported() {
        assert_eq!(lines(FILE, FRAME), [2]);
        assert_eq!(lines("crates/effects/src/reshape/print.rs", FRAME), [2]);
        for call in [
            "separate_type_clip_with(n, Some(&charge), outline)",
            "try_separate_type_clip_reserving(n, charge, outline)",
            "crate::reshape::separate_clip(n)",
            "separate_type_clip(n)",
        ] {
            let src = format!("fn print(n: &mut Node) -> bool {{\n    let member = 1;\n    done({call})\n}}\n");
            assert_eq!(lines(FILE, &src), [3], "{call}");
        }
        // Another function of the file marks its paint.
        let marked = "fn other(n: &mut Node) {\n    mark_clip_paint(n);\n}\n";
        assert_eq!(lines(FILE, &format!("{marked}{FRAME}")), [5]);
        let nested = FRAME.replace("    Some(", "    fn other(n: &mut Node) { mark_clip_paint(n); }\n    Some(");
        assert_eq!(lines(FILE, &nested), [2]);
    }

    #[test]
    fn another_file_is_read_where_a_function_makes_art_for_an_instance() {
        assert_eq!(hits_in(OTHER, FRAME), []);
        let signature = FRAME.replace("n: &Node", "n: &Node, transfer: RowTransfer<'_>");
        assert_eq!(lines(OTHER, &signature), [2]);
        let held = FRAME.replace("    let paint", "    let _marked = MarkedStrokes::enter();\n    let paint");
        assert_eq!(lines(OTHER, &held), [3]);
        // The type is held by the next function only.
        assert_eq!(hits_in(OTHER, &format!("{FRAME}fn next() {{\n    let _marked = MarkedStrokes::enter();\n}}\n")), []);
    }

    #[test]
    fn marked_paint_and_paint_given_to_the_caller_pass() {
        let marked = FRAME.replace("    Some(", "    paint.stroke.iter_mut().for_each(mark_clip_paint);\n    Some(");
        assert_ne!(marked, FRAME);
        assert_eq!(hits_in(FILE, &marked), []);
        let within =
            FRAME.replace("    Some(", "    let mark = |mut part: Node| {\n        mark_clip_paint(&mut part);\n        part\n    };\n    Some(");
        assert_ne!(within, FRAME);
        assert_eq!(hits_in(FILE, &within), []);
        let visited =
            "fn separate(n: &Node, mut visit: impl FnMut(&mut Node)) -> Option<Node> {\n    separate_clip_with(n, None, |part, _| visit(part))\n}\n";
        assert_eq!(hits_in(FILE, visited), []);
        // A `visit` that does not get the parts.
        assert_eq!(lines(FILE, &visited.replace("|part, _| visit(part)", "|_, _| ()")), [2]);
        let given = FRAME.replace("    Some(", "    visit(&mut paint.stroke);\n    Some(");
        assert_ne!(given, FRAME);
        assert_eq!(hits_in(FILE, &given), []);
        assert_eq!(lines(FILE, &FRAME.replace("n: &Node", "n: &Node, visit: Visit")), [2]);
    }

    #[test]
    fn other_code_is_not_read() {
        for path in ["crates/effects/src/reshape/tests.rs", "crates/flatten/src/analysis.rs", "crates/engine/src/cmd/printadvanced.rs"] {
            assert_eq!(hits_in(path, FRAME), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{FRAME}}}\n")), []);
        // The definitions of the functions, and a field of the name.
        let src = "fn separate_clip_with<E>(n: &Node) -> bool {\n    n.clip_paint\n}\npub fn separate_type_clip(n: &Node) -> bool {\n    false\n}\n";
        assert_eq!(hits_in(FILE, src), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, FRAME);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unmarked-clip-paint") && failed.contains("mark_clip_paint"), "{failed}");
        let allowed = FRAME.replace("    let paint", "    // test-lint: allow unmarked-clip-paint the paint is only counted\n    let paint");
        assert_ne!(allowed, FRAME);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
