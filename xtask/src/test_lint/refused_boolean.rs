//! The `refused-boolean` rule: the area of a boolean operation that gives an empty path when it refuses
//! its input.
//!
//! `po::area(&po::boolean(&art, rule, &region, rule, BoolOp::Intersect), rule) > 1e-6` asks whether the art
//! reaches the region. `boolean` gives an empty path for shapes that cross too often to combine, and
//! `area` gives 0 for a path it cannot resolve, so art that covers the whole region counts as away from
//! it. `try_boolean` and `try_area` give an error, and the caller decides what it means there: a command
//! that changes art stops with it, and a check that must not lose art takes the two to overlap.
//!
//! In code that ships, the rule reports two-argument `area` calls that measure five-argument `boolean`
//! or two-argument `boolean_n` calls, either directly or through one local. It does not follow a second
//! local, a parameter or the result of another function, and it does not report a result tested with `is_empty`.

use super::flow::{Callable, Source, Span, arguments, callables, source, unborrowed, whole_call};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, is_ident, matching};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"area") || !contains(&file.m, b"boolean") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| !method && name == "area");
    let measured: Vec<(usize, Span)> = calls
        .filter_map(|(at, ..)| match arguments(m, at).as_slice() {
            [path, _] => Some((at, *path)),
            _ => None,
        })
        .collect();
    if measured.is_empty() {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for (at, path) in measured {
        let path = bare(m, path);
        let value = local_value(m, &all, path, at).map_or(path, |value| bare(m, value));
        let Some((callee, operation)) = whole_call(m, value) else { continue };
        let count = match operation.as_str() {
            "boolean" => 5,
            "boolean_n" => 2,
            _ => continue,
        };
        if arguments(m, callee).len() != count {
            continue;
        }
        let note = format!("`{operation}` gives an empty path for shapes it refuses, and the area is then 0");
        let mut hit = file.hit(at, Rule::RefusedBoolean, "", note);
        for (from, to) in [path, value] {
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to.saturating_sub(1)));
        }
        hits.push(hit);
    }
    hits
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
    }
}
