//! The `set-compare` rule: a list compared as a set, which hides an item that is there twice.
//!
//! `assert_eq!(names.iter().collect::<HashSet<_>>(), want.iter().collect())` passes when the code
//! under test gives a name twice. A sorted `Vec` on both sides fails, and so does an assertion of
//! the list's length next to the comparison of the sets.
//!
//! The rule reads `assert_eq!` calls in which one operand ends by collecting into a set
//! (`.collect::<BTreeSet<_>>()`) and the other is written as a collection for the comparison
//! (`.collect()`, `.into()`, `BTreeSet::from(…)`, or a local that starts as one).
//!
//! These are not reported:
//!
//! - A list whose length or count the test also asserts, and the length of a set
//!   (`….collect::<HashSet<_>>().len()`), which is how a test counts distinct items.
//! - Items that cannot repeat: map keys, a numbered list, a result of set operations and a local
//!   that is a set. One such list is enough, on either side: the source does not show which operand
//!   the code under test gave.
//! - A comparison with a value the test does not build, such as the set the code under test returns.
//! - A set collected into a local before the assertion: some lists repeat items by design (the
//!   colors of a mesh's vertices), and the local states that the set is meant.

use super::{
    File, Hit, Rule, TestFn, is_assert_macro, is_ident, let_binding, let_pattern_end, macro_calls, matching, norm, statement_end, top_level_at,
};

type Span = (usize, usize);

/// Steps of an iterator chain whose items are all different.
const DISTINCT: &[&str] =
    &[".keys()", ".into_keys()", ".enumerate()", ".union(", ".intersection(", ".difference(", ".symmetric_difference(", "Set<", "Set::"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.exec;
    let mut hits = vec![];
    for t in &file.tests {
        let asserts: Vec<_> = macro_calls(m, t.open, t.close).into_iter().filter(|c| is_assert_macro(&c.name)).collect();
        // What the test asserts to be equal to something: the operands, without the message.
        let operands = asserts.iter().flat_map(|a| {
            let equal = a.name.ends_with("assert_eq");
            a.args.iter().take(if equal { 2 } else { 1 }).map(move |&(from, to)| (equal, norm(&m[from..to])))
        });
        let checks: Vec<String> = operands.filter(|(equal, operand)| *equal || operand.contains("==")).map(|(_, operand)| operand).collect();
        for a in asserts.iter().filter(|a| a.name.ends_with("assert_eq")) {
            let [left, right, ..] = a.args[..] else { continue };
            let found = [(left, right), (right, left)].into_iter().any(|(set, other)| {
                let Some(list) = collected_list(&norm(&m[set.0..set.1])) else { return false };
                let Some(other) = built(m, t, other, a.at) else { return false };
                // Either operand can be the one under test.
                let sees = |list: &str| distinct(m, t, list, a.at) || checks.iter().any(|c| counts(c, list));
                !sees(&list) && !collected(&other).is_some_and(sees)
            });
            if found {
                let mut hit = file.hit(a.at, Rule::SetCompare, &t.name, "compares lists as sets, so an item that is there twice passes".into());
                hit.last = file.lines.of(right.1);
                hits.push(hit);
            }
        }
    }
    hits
}

/// The iterator chain (without whitespace) that `operand` collects into a set as its last step.
fn collected_list(operand: &str) -> Option<String> {
    const COLLECT: &str = ".collect::<";
    let operand = operand.trim_start_matches(['&', '*']);
    let at = *top_level_at(operand, COLLECT).last()?;
    let kind = operand[at + COLLECT.len()..].strip_suffix(">()")?;
    let (name, _) = kind.split_once('<')?;
    // The turbofish is the last thing in the operand, not the start of a longer chain.
    let balanced = kind.bytes().try_fold(0usize, |depth, c| match c {
        b'<' => Some(depth + 1),
        b'>' => depth.checked_sub(1),
        _ => Some(depth),
    });
    (name.ends_with("Set") && balanced == Some(0)).then(|| operand[..at].to_owned())
}

/// The list an iterator chain reads: what comes before its first `.iter()` or `.into_iter()`.
fn head(chain: &str) -> &str {
    let at = [".iter()", ".into_iter()"].iter().filter_map(|step| top_level_at(chain, step).first().copied()).min();
    chain[..at.unwrap_or(chain.len())].trim_start_matches(['&', '*'])
}

/// Whether the items of `chain`, read at `at`, cannot repeat.
fn distinct(m: &[u8], t: &TestFn, chain: &str, at: usize) -> bool {
    let step = DISTINCT.iter().flat_map(|step| top_level_at(chain, step).into_iter().map(|at| at + step.len())).max();
    let set = || local(m, t, head(chain), at).is_some_and(|text| text.contains("Set<")).then(|| head(chain).len());
    step.or_else(set).is_some_and(|from| keeps_items(&chain[from..]))
}

/// Whether the iterator steps `steps` give different items for different items: they add none, and
/// map one only to another form of itself (`.map(String::as_str)`, `.map(|k| k.to_string())`).
fn keeps_items(steps: &str) -> bool {
    const SAME: &[&str] = &["", ".as_str()", ".as_ref()", ".as_bytes()", ".clone()", ".into()", ".to_owned()", ".to_string()"];
    let maps = top_level_at(steps, ".map(").into_iter().all(|at| {
        let open = at + ".map".len();
        let Some(close) = matching(steps.as_bytes(), open) else { return false };
        let f = steps[open + 1..close].trim_end_matches(',');
        match f.strip_prefix('|').and_then(|f| f.split_once('|')) {
            Some((name, body)) => {
                let name = name.trim_start_matches('&');
                body.trim_start_matches(['&', '*']).strip_prefix(name).is_some_and(|rest| SAME.contains(&rest))
            }
            None => SAME.contains(&format!(".{}()", f.rsplit("::").next().unwrap_or(f)).as_str()) || f.ends_with("String::from"),
        }
    });
    maps && [".chain(", ".flatten()", ".flat_map(", ".filter_map(", ".map_while("].iter().all(|step| top_level_at(steps, step).is_empty())
}

/// Whether the assertion operand `check` states how many items `chain` gives.
fn counts(check: &str, chain: &str) -> bool {
    let head = head(chain);
    // A bound (`list.len() > 0`) states no number.
    let states = |list: &str| {
        check.match_indices(list).any(|(at, _)| {
            let before = check[..at].chars().next_back();
            !before.is_some_and(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.')) && !check[at + list.len()..].starts_with(['<', '>', '!'])
        })
    };
    // The length of the list is the number of items only when no step leaves some out or adds some.
    let one_each =
        !["filter", "flat", "take", "skip", "chain", "zip", "step_by", "scan", "map_while"].iter().any(|step| chain.contains(&format!(".{step}")));
    states(&format!("{chain}.count()")) || one_each && (states(&format!("{head}.len()")) || states(&format!("{head}.iter().count()")))
}

/// The iterator chain of an expression without whitespace that ends in `collect`.
fn collected(e: &str) -> Option<&str> {
    let at = *top_level_at(e, ".").last()?;
    e[at..].starts_with(".collect").then(|| &e[..at])
}

/// The operand `other` without whitespace, or the value its local starts with, when the test writes
/// it as a collection of its own.
fn built(m: &[u8], t: &TestFn, other: Span, at: usize) -> Option<String> {
    let text = norm(&m[other.0..other.1]);
    let text = text.trim_start_matches(['&', '*']);
    let value = match local(m, t, text, at) {
        Some(statement) => statement.split_once('=')?.1.to_owned(),
        None => text.to_owned(),
    };
    makes_collection(&value).then_some(value)
}

/// Whether an expression without whitespace ends in `collect` or `into`, or calls a set's `from`.
fn makes_collection(e: &str) -> bool {
    collected(e).is_some() || e.ends_with(".into()") || e.split_once('(').is_some_and(|(call, _)| call.ends_with("Set::from"))
}

/// The `let` statement (without whitespace) of the local `name` in scope at `at`.
fn local(m: &[u8], t: &TestFn, name: &str, at: usize) -> Option<String> {
    if name.is_empty() || !name.bytes().all(is_ident) {
        return None;
    }
    let body = &m[t.open + 1..t.close];
    let start = let_binding(body, name.as_bytes(), at - (t.open + 1))?;
    (body.get(let_pattern_end(body, start + "let".len())) == Some(&b'=')).then(|| norm(&body[start..statement_end(body, start)]))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "set-compare").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn lists_compared_as_sets_are_found() {
        for body in [
            "assert_eq!(names(&s).iter().collect::<HashSet<_>>(), want.iter().collect::<HashSet<_>>());",
            "assert_eq!(s.objects.iter().copied().collect::<std::collections::HashSet<_>>(), [region, art].into());",
            "assert_eq!(s.rows().map(|r| r.name).collect::<BTreeSet<&str>>(), BTreeSet::from([\"a\", \"b\"]), \"{s:?}\");",
            "let want = [\"a\", \"b\"].into_iter().collect();\nassert_eq!(want, s.rows().map(|r| r.name).collect::<BTreeSet<_>>());",
            "let want: BTreeSet<(u8, u8)> = [(1, 2)].into();\nassert_eq!(s.pairs().collect::<BTreeSet<(u8, u8)>>(), want);",
            "assert_eq!(\n    s.objects.iter().copied()\n        .collect::<BTreeSet<_>>(),\n    ids.iter().copied().collect(),\n);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn comparisons_that_see_a_repeated_item_pass() {
        for body in [
            // Compared as lists.
            "let mut got = names(&s);\ngot.sort();\nassert_eq!(got, [\"a\", \"b\"]);",
            // The length is asserted too.
            "assert_eq!(got.iter().collect::<HashSet<_>>(), want.iter().collect::<HashSet<_>>());\nassert_eq!(got.len(), want.len());",
            "assert!(s.names().len() == 2);\nassert_eq!(s.names().iter().collect::<HashSet<_>>(), [\"a\", \"b\"].iter().collect());",
            // Distinct items are counted.
            "assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());",
            // Items that cannot repeat.
            "assert_eq!(map.keys().collect::<BTreeSet<_>>(), [\"a\", \"b\"].iter().collect::<BTreeSet<_>>());",
            "let got: HashSet<u8> = read();\nassert_eq!(got.iter().copied().collect::<BTreeSet<_>>(), [1, 2].into());",
            // The code under test returns the set.
            "assert_eq!(held(&page), drawn.iter().map(|d| d.id).collect::<BTreeSet<_>>());",
            // The local states that a set is meant.
            "let colors: HashSet<_> = vertices.iter().map(|v| v.color).collect();\nassert_eq!(colors, [RED, BLUE].into());",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn only_the_number_of_the_items_compared_counts() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), want.iter().collect());";
        for (check, hits) in [("got.len()", 0), ("forgot.len()", 1), ("s.got.len()", 1)] {
            assert_eq!(in_test(&format!("{same}\nassert_eq!({check}, 2);")), hits, "{check}");
        }
        assert_eq!(in_test(&format!("{same}\nassert!(got.len() > 0);")), 1, "a bound");
        assert_eq!(in_test(&format!("{same}\nassert_ne!(got.len(), 0);")), 1, "a number it is not");
        assert_eq!(in_test(&format!("{same}\nassert_eq!(status, 0, \"{{}}\", got.len());")), 1, "a message");
        assert_eq!(in_test(&format!("{same}\nassert!(got.len() == 2);")), 0);
        let some = "assert_eq!(got.iter().filter(|n| n.on).collect::<HashSet<_>>(), want.iter().collect());";
        assert_eq!(in_test(&format!("{some}\nassert_eq!(got.len(), 2);")), 1, "the length of the whole list");
        assert_eq!(in_test(&format!("{some}\nassert_eq!(got.iter().filter(|n| n.on).count(), 2);")), 0);
    }

    #[test]
    fn a_map_can_make_different_items_equal() {
        for (chain, hits) in [
            ("map.keys()", 0),
            ("map.keys().map(String::as_str)", 0),
            ("map.keys().map(|k| k.to_string())", 0),
            ("map.keys().map(|&k| k)", 0),
            ("map.keys().map(|k| k.kind)", 1),
            ("map.keys().chain(more.keys())", 1),
            ("rows.iter().enumerate()", 0),
            ("rows.iter().enumerate().map(|(_, row)| row.name)", 1),
        ] {
            assert_eq!(in_test(&format!("assert_eq!({chain}.collect::<HashSet<_>>(), [A, B].into());")), hits, "{chain}");
        }
    }

    #[test]
    fn the_hit_covers_both_operands_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nassert_eq!(\n    s.names().collect::<HashSet<_>>(),\n    [\"a\"].into(),\n);\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(3, "t")]);
        assert!(touches(&found[0], Some(&[5].into())), "the second operand");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("set-compare") && failed.contains("sorted `Vec`"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow set-compare a glyph repeats\nassert_eq!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
