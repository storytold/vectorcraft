//! The `refused-boolean` rule: the result of a boolean operation that gives an empty path when it refuses
//! its input, measured or tested for being empty.
//!
//! `po::area(&po::boolean(&art, rule, &region, rule, BoolOp::Intersect), rule) > 1e-6` asks whether the art
//! reaches the region. `boolean` gives an empty path for shapes that cross too often to combine, and
//! `area` gives 0 for a path it cannot resolve, so art that covers the whole region counts as away from
//! it. `po::boolean(&art, rule, &region, rule, BoolOp::Difference).is_empty()` takes such art for art that the
//! region covers. `try_boolean` and `try_area` give an error, and the caller decides what it means there: a
//! command that changes art stops with it, and a check that must not lose art takes the two to overlap.
//!
//! In code that ships, the rule reads five-argument `boolean` and two-argument `boolean_n` calls, either
//! directly or through one local. It reports the result as an argument of two-argument `area` or of
//! `nonempty`, and before `.is_empty()`, `.subpaths.is_empty()`, `.bounds().is_some()` and
//! `.bounds().is_none()`. It does not follow a second local, a parameter, the result of another function, or
//! a value that a branch gives.

use super::flow::{Callable, Source, Span, arguments, callables, receiver, source, unborrowed, whole_call};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, is_ident, matching};

/// What code that tests for an empty path takes a refusal for.
const NOTHING: &str = "and this takes it for a result with nothing in it";

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"boolean") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let calls = calls_at(m, 0, m.len());
    if !calls.iter().any(|(at, name, method)| !method && is_operation(m, *at, name)) {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for (at, name, method) in calls {
        let Some((path, meaning)) = read_result(m, at, &name, method) else { continue };
        let path = bare(m, path);
        let value = local_value(m, &all, path, at).map_or(path, |value| bare(m, value));
        let Some((callee, operation)) = whole_call(m, value) else { continue };
        if !is_operation(m, callee, &operation) {
            continue;
        }
        let note = format!("`{operation}` gives an empty path for shapes it refuses, {meaning}");
        let mut hit = file.hit(at, Rule::RefusedBoolean, "", note);
        for (from, to) in [path, value] {
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to.saturating_sub(1)));
        }
        hits.push(hit);
    }
    hits
}

/// Whether the function `name`, called at `at`, combines paths and gives an empty one for those it refuses.
fn is_operation(m: &[u8], at: usize, name: &str) -> bool {
    let count = match name {
        "boolean" => 5,
        "boolean_n" => 2,
        _ => return false,
    };
    arguments(m, at).len() == count
}

/// The path that the call of `name` at `at` measures or tests for being empty, and how the note on the hit
/// ends.
fn read_result(m: &[u8], at: usize, name: &str, method: bool) -> Option<(Span, &'static str)> {
    match (name, method) {
        ("area", false) => match arguments(m, at).as_slice() {
            [path, _] => Some((*path, "and the area is then 0")),
            _ => None,
        },
        ("nonempty", false) => match arguments(m, at).as_slice() {
            [path] => Some((*path, NOTHING)),
            _ => None,
        },
        ("is_empty", true) => {
            let tested = receiver(m, at);
            Some((without(m, tested, &[b".", b"subpaths"]).unwrap_or(tested), NOTHING))
        }
        ("is_some" | "is_none", true) => Some((without(m, receiver(m, at), &[b".", b"bounds", b"(", b")"])?, NOTHING)),
        _ => None,
    }
}

/// The expression without `end`, the tokens that it ends with. `None` when it does not end with them.
fn without(m: &[u8], (from, to): Span, end: &[&[u8]]) -> Option<Span> {
    let left = end.iter().rev().try_fold(&m[from..to], |left, token| left.trim_ascii_end().strip_suffix(*token))?;
    Some((from, from + left.trim_ascii_end().len()))
}

/// The expression without the `&` in front of it and the parentheses around it.
fn bare(m: &[u8], span: Span) -> Span {
    let (mut from, mut to) = unborrowed(m, span);
    while from < to && m[from] == b'(' && matching(m, from) == Some(to - 1) {
        (from, to) = unborrowed(m, (from + 1, to - 1));
    }
    (from, to)
}

/// The value of the `let` that binds the local `path` at `at`, or `None` for any other expression.
fn local_value(m: &[u8], all: &[Callable], (from, to): Span, at: usize) -> Option<Span> {
    let name = &m[from..to];
    if name.is_empty() || !name.iter().all(|&c| is_ident(c)) {
        return None;
    }
    match source(m, all, &String::from_utf8_lossy(name), at)? {
        Source::Let(value) => Some(value),
        Source::Param(..) => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "refused-boolean").collect()
    }

    fn in_tool(body: &str) -> usize {
        hits_in("crates/x/src/cut.rs", &format!("fn reaches(art: &PathData, region: &PathData) -> bool {{\n{body}\n}}\n")).len()
    }

    const NESTED: &str = "    po::area(&po::boolean(art, RULE, region, RULE, BoolOp::Intersect), RULE) > 1e-6";

    const LOCAL: &str = "    let hit = po::boolean(art, RULE, region, RULE, BoolOp::Intersect);\n    po::area(&hit, RULE) > 1e-6";

    #[test]
    fn the_area_of_a_boolean_that_can_be_refused_is_reported() {
        for body in [
            NESTED,
            LOCAL,
            "    po::area(\n        &po::boolean(art, RULE, &shapes::rectangle(r), RULE, BoolOp::Intersect),\n        RULE,\n    ) > 1e-6",
            "    let hit: PathData = craft_pathops::boolean(art, RULE, region, RULE, BoolOp::Difference);\n    craft_pathops::area(&hit, RULE) > 0.0",
            "    regions.iter().any(|r| po::area(&po::boolean(art, RULE, r, RULE, BoolOp::Intersect), RULE) > 1e-6)",
            "    parts.iter().any(|p| {\n        let hit = boolean(p, RULE, region, RULE, Intersect);\n        area(&hit, RULE) > 1e-6\n    })",
            "    po::area(&(po::boolean(art, RULE, region, RULE, BoolOp::Intersect)), RULE) > 1e-6",
            "    let hit = (po::boolean(art, RULE, region, RULE, BoolOp::Intersect));\n    po::area((&hit), RULE) > 1e-6",
            "    po::area(&po::boolean_n(&[(art, RULE), (region, RULE)], |inside| inside.len() == 2), RULE) > 1e-6",
        ] {
            assert_eq!(in_tool(body), 1, "{body}");
        }
    }

    #[test]
    fn a_boolean_that_can_be_refused_tested_for_being_empty_is_reported() {
        const CUT: &str = "po::boolean(art, RULE, region, RULE, BoolOp::Difference)";
        const BOTH: &str = "po::boolean_n(&[(art, RULE), (region, RULE)], |inside| inside.len() == 2)";
        for cut in [CUT, BOTH] {
            for test in
                [".is_empty()", ".subpaths.is_empty()", ".bounds().is_some()", ".bounds().is_none()", "\n        .subpaths\n        .is_empty()"]
            {
                assert_eq!(in_tool(&format!("    {cut}{test}")), 1, "{cut}{test}");
                assert_eq!(in_tool(&format!("    let left = {cut};\n    !left{test}")), 1, "{test} of a local that holds {cut}");
            }
            assert_eq!(in_tool(&format!("    nonempty({cut}).is_some()")), 1, "{cut}");
            assert_eq!(in_tool(&format!("    let left = {cut};\n    keep(nonempty(left))")), 1, "{cut}");
        }
        let two = format!("    let left = {CUT};\n    let right = {CUT};\n    left.is_empty() || right.is_empty()");
        assert_eq!(in_tool(&two), 2);
    }

    #[test]
    fn a_test_of_another_value_is_not_reported() {
        const HIT: &str = "    let hit = po::boolean(art, RULE, region, RULE, BoolOp::Intersect);\n";
        for body in [
            "    art.is_empty()",
            "    art.bounds().is_none()",
            "    hit.closed.is_empty()",
            "    hit.name().is_some()",
            "    hit.is_some()",
            "    hit.inflated().bounds().is_some()",
            "    tidy(&hit).is_empty()",
            "    grid.nonempty(hit)",
            "    grid::nonempty(hit, 0)",
        ] {
            assert_eq!(in_tool(&format!("{HIT}{body}")), 0, "{body}");
        }
        for body in [
            "    let Ok(hit) = po::try_boolean(art, RULE, region, RULE, Intersect, EPS) else { return true };\n    hit.is_empty()",
            "    po::try_boolean(art, RULE, region, RULE, Intersect, EPS).is_ok_and(|hit| hit.subpaths.is_empty())",
            "    grid::boolean(art, region).is_empty()",
        ] {
            assert_eq!(in_tool(body), 0, "{body}");
        }
    }

    #[test]
    fn a_boolean_that_reports_a_refusal_is_not_reported() {
        for body in [
            "    po::try_boolean(art, RULE, region, RULE, Intersect, EPS).and_then(|hit| po::try_area(&hit, RULE)).map_or(true, |a| a > 1e-6)",
            "    let Ok(hit) = po::try_boolean(art, RULE, region, RULE, Intersect, EPS) else { return true };\n    po::area(&hit, RULE) > 1e-6",
            "    po::area(art, RULE) > 1e-6",
            // Another value than the one that is measured.
            "    let hit = po::boolean(art, RULE, region, RULE, BoolOp::Intersect);\n    draw(&hit);\n    po::area(art, RULE) > 1e-6",
            "    let hit = po::boolean(art, RULE, region, RULE, BoolOp::Intersect);\n    let hit = tidy(&hit);\n    po::area(&hit, RULE) > 1e-6",
            "    po::area(&tidy(&po::boolean(art, RULE, region, RULE, BoolOp::Intersect)), RULE) > 1e-6",
            // A field and a method of the same names.
            "    grid.area(&grid.boolean(art, region)) > 1e-6",
            "    grid::area(&grid::boolean(art, region), 0) > 1e-6",
            "    grid::area(&grid::boolean_n(art, region, 0), 0) > 1e-6",
            "    grid::area(&po::boolean(art, RULE, region, RULE, BoolOp::Intersect)) > 1e-6",
        ] {
            assert_eq!(in_tool(body), 0, "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = format!("fn reaches(art: &PathData, region: &PathData) -> bool {{\n{NESTED}\n}}\n");
        assert_eq!(hits_in("crates/x/src/cut.rs", &src).len(), 1);
        for path in ["xtask/src/main.rs", "crates/x/examples/bench.rs", "crates/x/src/tests.rs", "crates/x/tests/it/cut.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        for test in [format!("#[cfg(test)]\nmod tests {{\n{src}}}\n"), format!("#[test]\nfn cuts() {{\n    assert!({});\n}}\n", NESTED.trim())] {
            assert_eq!(hits_in("crates/x/src/cut.rs", &test), [], "{test}");
        }
    }

    #[test]
    fn the_hit_names_the_operation_and_takes_a_reason() {
        let src = format!("fn reaches(art: &PathData, region: &PathData) -> bool {{\n\n{LOCAL}\n}}\n");
        let found = hits_in("crates/x/src/cut.rs", &src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(4, "`boolean` gives an empty path for shapes it refuses, and the area is then 0")]);
        for line in [3, 4] {
            assert!(touches(&found[0], Some(&[line].into())), "line {line}: the operation or its area");
        }
        assert!(!touches(&found[0], Some(&[2].into())), "the line above the operation");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("refused-boolean") && failed.contains("try_boolean") && failed.contains("try_area"), "{failed}");
        let allowed = src.replace("    po::area", "    // test-lint: allow refused-boolean both paths are rectangles\n    po::area");
        assert_ne!(src, allowed);
        assert_eq!(hits_in("crates/x/src/cut.rs", &allowed), []);
        let empty = src.replace("po::area(&hit, RULE) > 1e-6", "hit.is_empty()");
        assert_ne!(src, empty);
        let found = hits_in("crates/x/src/cut.rs", &empty);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [4]);
        assert!(touches(&found[0], Some(&[3].into())) && touches(&found[0], Some(&[4].into())));
    }
}
