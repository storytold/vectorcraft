//! The `fixed-length` rule: a test checks the length of an array whose type already gives it.
//!
//! `let kept = [first(), second()]; assert_eq!(kept.len(), 2);` passes whatever the two functions do, because the
//! type of `kept` is `[_; 2]`. The assertion reads like a check of the result, and it checks nothing.
//!
//! The rule reports an assertion whose whole condition compares `name.len()` with a number, or is
//! `name.is_empty()` or its negation. `name` is a local whose `let` gives it an array literal, a `.map(…)` of one,
//! or the type `[T; 4]`. The rule does not report:
//!
//! - a comparison with a constant or with another length, such as `assert_eq!(rows.len(), Kind::ALL.len())`, which
//!   shows that a written list is complete;
//! - an array whose length is a constant, or that has an entry under a `cfg`;
//! - a `vec![…]`, a slice, or a name that a pattern, a loop or a later assignment gives a value.
//!
//! `all-unguarded` does not take such an assertion as a sign that the lists inside the array have entries
//! ([`is_about_entries`]).

use super::flow::{Callable, Source, binding, callables};
use super::{
    Hit, MacroCall, PLAIN_ASSERTS, Rule, View, contains, guard_arg_count, has_top_level, int_literal, let_pattern_end, matching, norm, plain_local,
    skip_ws, split_args, statement_end,
};

/// What the code around a local says about its array.
struct Array {
    len: usize,
    /// Its entries are arrays, or lists that the test writes out with something in them.
    nested: bool,
    start: usize,
}

pub(super) fn hits(v: &View) -> Vec<Hit> {
    let found: Vec<(&MacroCall, String)> = v.asserts.iter().filter_map(|a| Some((a, checked_local(v, a)?))).collect();
    if found.is_empty() {
        return vec![];
    }
    let m = &v.file.m;
    let all = callables(m);
    let hit = |(a, name): (&MacroCall, String)| {
        let Array { len, start, .. } = array_of(m, &all, &name, a.at)?;
        let compared = a.args.iter().take(guard_arg_count(&a.name)).next_back().copied()?;
        let hit = v.hit_through(a.at, compared, Rule::FixedLength, format!("`{name}` is an array of {len}, whatever the code under test does"));
        let lines = &v.file.lines;
        let open = skip_ws(m, a.at + a.name.len() + 1);
        let last = matching(m, open).map_or(hit.last, |close| lines.of(close));
        let gates = (hit.first..=last).chain(lines.of(start)..=lines.of(statement_end(m, start))).collect();
        Some(Hit { gates, ..hit })
    };
    found.into_iter().filter_map(hit).collect()
}

/// The local whose length is all that the assertion checks.
fn checked_local(v: &View, a: &MacroCall) -> Option<String> {
    let condition = v.first_arg(a);
    if a.name.ends_with("_eq") || a.name.ends_with("_ne") {
        let &(from, to) = a.args.get(1)?;
        return compared(&condition, &norm(&v.file.m[from..to]));
    }
    if !PLAIN_ASSERTS.contains(&a.name.as_str()) {
        return None;
    }
    match ["==", "!=", ">=", "<=", ">", "<"].iter().find_map(|op| condition.split_once(op)) {
        Some((left, right)) => compared(left, right),
        None => condition.strip_prefix('!').unwrap_or(&condition).strip_suffix(".is_empty()").filter(|name| plain_local(name)).map(str::to_owned),
    }
}

/// The local of `name.len()` when the other of the two operands is a number.
fn compared(left: &str, right: &str) -> Option<String> {
    let of = |length: &str, number: &str| {
        let name = length.strip_suffix(".len()").filter(|name| plain_local(name))?;
        int_literal(number).map(|_| name.to_owned())
    };
    of(left, right).or_else(|| of(right, left))
}

/// Whether the check of every item with the receiver `root` + `chain` reads what is inside the entries of the array
/// `root`, or only some of them, so the length of the array does not show that there is an item. `at` is where
/// the local is read.
pub(super) fn is_about_entries(m: &[u8], root: &str, chain: &str, at: usize) -> bool {
    let (opens, filters) = steps(chain);
    // The entries that the test writes out show what is inside them, and not what a filter keeps.
    (opens || filters) && array_of(m, &callables(m), root, at).is_some_and(|array| filters || !array.nested)
}

/// Whether the method chain takes one entry by its index or opens the entries, and whether it keeps only some.
fn steps(chain: &str) -> (bool, bool) {
    let b = chain.as_bytes();
    let maps = |at: usize, method: &str| {
        b[at..].strip_prefix(method.as_bytes()).is_some_and(|args| !args.starts_with(b"Some)") && !args.starts_with(b"Some,)"))
    };
    let (mut opens, mut filters, mut at) = (false, false, 0);
    while at < b.len() {
        opens |= b[at..].starts_with(b".flatten(") || maps(at, ".flat_map(");
        filters |= b[at..].starts_with(b".filter(") || maps(at, ".filter_map(");
        at = match b[at] {
            b'(' | b'[' | b'{' => {
                let Some(close) = matching(b, at) else { break };
                // `[1..]` is a part of the array, and `[0]` is an entry.
                opens |= b[at] == b'[' && !contains(&b[at..close], b"..");
                close + 1
            }
            _ => at + 1,
        };
    }
    (opens, filters)
}

/// The array that the local `name` is at `at`, when its `let` says how many entries it has.
fn array_of(m: &[u8], all: &[Callable], name: &str, at: usize) -> Option<Array> {
    let (start, Some(Source::Let((from, to)))) = binding(m, all, name, at)? else { return None };
    let pattern = start + "let".len();
    let pattern = norm(&m[pattern..let_pattern_end(m, pattern)]);
    let annotation = pattern.split_once(':').map(|(_, ty)| ty);
    if let Some(ty) = annotation.filter(|ty| !ty.ends_with(";_]")) {
        let inner = ty.strip_prefix('[')?.strip_suffix(']').filter(|_| matching(ty.as_bytes(), 0) == Some(ty.len() - 1))?;
        let (entry, len) = inner.rsplit_once(';')?;
        let inner_len = entry.strip_suffix(']').and_then(|entry| entry.rsplit_once(';')).and_then(|(_, len)| int_literal(len));
        return Some(Array { len: int_literal(len)?, nested: entry.starts_with('[') && inner_len != Some(0), start });
    }
    let close = matching(m, from).filter(|_| m[from] == b'[')?;
    let entries = &m[from + 1..close];
    // Each build can have other entries.
    if contains(entries, b"#") {
        return None;
    }
    let mapped = only_maps(m, close + 1, to)?;
    let written = split_args(m, from + 1, close);
    let is_filled_list = |entry: &str| {
        let list = entry.strip_prefix("vec!").unwrap_or(entry);
        let whole = matching(list.as_bytes(), 0) == Some(list.len().saturating_sub(1));
        let inside = list.strip_prefix('[').and_then(|inside| inside.strip_suffix(']')).filter(|_| whole);
        inside.is_some_and(|inside| match inside.rsplit_once(';').filter(|_| has_top_level(inside.as_bytes(), b';')) {
            Some((_, count)) => int_literal(count).is_some_and(|count| count > 0),
            None => !inside.is_empty(),
        })
    };
    let (filled, len) = if has_top_level(entries, b';') {
        let repeated = norm(entries);
        let (entry, count) = repeated.rsplit_once(';')?;
        (is_filled_list(entry), int_literal(count)?)
    } else {
        (written.iter().all(|&(from, to)| is_filled_list(&norm(&m[from..to]))), written.len())
    };
    Some(Array { len, nested: filled && !mapped, start })
}

/// Whether `m[at..to]` has a `.map(…)`, `None` when it has anything else.
fn only_maps(m: &[u8], at: usize, to: usize) -> Option<bool> {
    let mut at = skip_ws(m, at);
    let mut mapped = false;
    while at < to {
        let name = skip_ws(m, at + 1);
        let open = skip_ws(m, name + "map".len());
        if m[at] != b'.' || !m[name..].starts_with(b"map") || m.get(open) != Some(&b'(') {
            return None;
        }
        at = skip_ws(m, matching(m, open)? + 1);
        mapped = true;
    }
    Some(mapped)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, lint_file, touches};

    /// The line and the message of each hit of `rule` in a test with `body`, whose first line is line 3.
    fn found(rule: &str, body: &str) -> Vec<(usize, String)> {
        let src = format!("#[test]\nfn t() {{\n{body}\n}}\n");
        lint_file("crates/x/src/tests.rs", &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == rule).map(|h| (h.line, h.note)).collect()
    }

    fn array(line: usize, name: &str, len: usize) -> Vec<(usize, String)> {
        vec![(line, format!("`{name}` is an array of {len}, whatever the code under test does"))]
    }

    #[test]
    fn a_length_that_the_type_gives_is_reported() {
        for (value, len) in [
            ("kept = [first(), second()]", 2),
            ("mut kept = [\n    first(),\n    second(),\n]", 2),
            ("kept = [Point::new(1, 2), Point::new(3, 4), last()].map(|p| moved(p))", 3),
            ("kept = [1, 2]\n    .map(|n| [n, n])\n    .map(sum)", 2),
            ("kept = [0; 16]", 16),
            ("kept: [Vec<u8>; 4] = make()", 4),
            ("kept: [[u8; 2]; 3] = make()", 3),
            ("kept: [u8; _] = [1, 2, 3]", 3),
        ] {
            let line = 3 + value.lines().count();
            for assertion in [
                "assert_eq!(kept.len(), 2)",
                "assert_eq!(2, kept.len(), \"the two parts: {kept:?}\")",
                "assert_ne!(kept.len(), 0)",
                "assert!(kept.len() > 1)",
                "assert!(1 <= kept.len(), \"more than one\")",
                "assert!(!kept.is_empty())",
                "assert!(kept.is_empty())",
            ] {
                assert_eq!(found("fixed-length", &format!("let {value};\n{assertion};")), array(line, "kept", len), "{value} {assertion}");
            }
        }
    }

    #[test]
    fn a_change_of_the_let_or_assertion_counts() {
        let src = "#[test]\nfn t() {\n    let kept = [\n        first(),\n    ];\n    check();\n    assert_eq!(\n        kept.len(), 1,\n    );\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "fixed-length").unwrap();
        let counting: Vec<usize> = (1..=src.lines().count()).filter(|&line| touches(hit, Some(&[line].into()))).collect();
        assert_eq!(counting, [3, 4, 5, 7, 8, 9]);
    }

    #[test]
    fn a_length_that_can_vary_is_not_reported() {
        for body in [
            "let kept = parts(); assert_eq!(kept.len(), 2);",
            "let kept = vec![1, 2]; assert_eq!(kept.len(), 2);",
            "let kept = [1, 2].to_vec(); assert_eq!(kept.len(), 2);",
            "let kept = [1, 2].iter().filter(|n| odd(n)).collect::<Vec<_>>(); assert_eq!(kept.len(), 1);",
            "let kept: Vec<u8> = [1, 2].into(); assert_eq!(kept.len(), 2);",
            "let kept: &[u8] = &[1, 2]; assert_eq!(kept.len(), 2);",
            // Another value than the array.
            "let kept = [1, 2]; let kept = parts(kept); assert_eq!(kept.len(), 2);",
            "let kept = [[1], [2]]; for kept in parts(kept) { assert_eq!(kept.len(), 1); }",
            "let kept = [1, 2]; let (_, kept) = parts(kept); assert!(kept.is_empty());",
            "let kept = [text()]; assert_eq!(kept[0].len(), 4);",
            "let kept = [1, 2]; assert_eq!(other.kept.len(), 2);",
            // A list that has to be complete, and a length that is written elsewhere.
            "let kept = [Kind::A, Kind::B]; assert_eq!(kept.len(), Kind::ALL.len());",
            "let kept = [Kind::A, Kind::B]; assert_eq!(kept.len(), KINDS);",
            "let kept: [u8; KINDS] = make(); assert_eq!(kept.len(), 2);",
            "let kept = [0; KINDS]; assert_eq!(kept.len(), 2);",
            "let kept = [1, #[cfg(unix)] 2]; assert_eq!(kept.len(), 2);",
            // The length is a part of the condition.
            "let kept = [1, 2]; assert!(kept.len() == 2 && valid(kept));",
            "let kept = [1, 2]; assert_eq!(kept, [1, 2]);",
        ] {
            assert_eq!(found("fixed-length", body), [], "{body}");
        }
        let allowed = "let kept = [1, 2];\n// test-lint: allow fixed-length the macro under test makes the array\nassert_eq!(kept.len(), 2);";
        assert_eq!(found("fixed-length", allowed), []);
    }

    #[test]
    fn the_length_of_an_array_does_not_guard_the_lists_in_it() {
        let lines = |body: &str| found("all-unguarded", body).into_iter().map(|(line, _)| line).collect::<Vec<_>>();
        for receiver in
            ["kept.iter().flatten()", "kept[0].iter()", "kept.iter().flat_map(|k| &k.rows)", "kept.iter().filter(|k| k.on)", "kept[1].rows.iter()"]
        {
            let all = format!("assert!({receiver}.all(|x| valid(x)));");
            for value in [
                "kept = [rows(1), rows(2)]",
                "kept = [vec![1], rows(2)]",
                "kept = [[], []]",
                "kept = [vec![0; 0], vec![0; 0usize]]",
                "kept = [vec![0; count()], vec![1]]",
                "kept = [[]; 2]",
                "kept = [rows(1); 2]",
                "kept = [vec![1].split_off(1), vec![1]]",
                "kept = [1, 2].map(rows)",
                "kept: [Vec<u8>; 2] = rows()",
                "kept: [[u8; 0]; 2] = rows()",
            ] {
                assert_eq!(lines(&format!("let {value};\nassert_eq!(kept.len(), 2);\n{all}")), [5], "{value} {receiver}");
                assert_eq!(lines(&format!("let {value};\nlet n = kept.len();\nassert_eq!(n, 2);\n{all}")), [6], "{value} {receiver}");
            }
            // The length of a list that the code under test makes counts as before.
            assert_eq!(lines(&format!("let kept = rows();\nassert_eq!(kept.len(), 2);\n{all}")), [0; 0], "{receiver}");
        }
        for (value, receiver) in [
            ("[rows(1), rows(2)]", "kept.iter()"),
            ("[rows(1), rows(2)]", "kept.iter().map(|k| k[0])"),
            ("[rows(1), rows(2)]", "kept.iter().flat_map(Some).filter_map(Some,)"),
            ("[1, 2, 3]", "kept[1..].iter()"),
            ("[[1, 2], [3, 4]]", "kept.iter().flatten()"),
            ("[vec![1], vec![2]]", "kept[0].iter()"),
            ("[vec![0; 2], vec![1]]", "kept.iter().flatten()"),
            ("[[1, 2]; 3]", "kept.iter().flatten()"),
            ("[vec![1]; 3]", "kept[0].iter()"),
        ] {
            assert_eq!(
                lines(&format!("let kept = {value};\nassert_eq!(kept.len(), 2);\nassert!({receiver}.all(|x| valid(x)));")),
                [0; 0],
                "{value} {receiver}"
            );
        }
        let filtered = "let kept = [[1, 2], [3, 4]];\nassert_eq!(kept.len(), 2);\nassert!(kept.iter().filter(|k| on(k)).all(|x| valid(x)));";
        assert_eq!(lines(filtered), [5]);
        // An assertion on an entry shows what the array holds.
        for entry in ["assert_eq!(kept[0].len(), 4);", "assert!(kept.iter().any(|k| !k.is_empty()));", "assert_eq!(kept[0], first);"] {
            let body =
                format!("let kept = [rows(1), rows(2)];\nassert_eq!(kept.len(), 2);\n{entry}\nassert!(kept.iter().flatten().all(|x| valid(x)));");
            assert_eq!(lines(&body), [0; 0], "{entry}");
        }
    }
}
