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
//!   (`….collect::<HashSet<_>>().len()`), which is how a test counts distinct items. The assertion
//!   has to state the number (`got.len() % 2` and `got.len() as u8` do not) of the same local,
//!   which nothing changes between the two reads, not even an operand of either assertion.
//! - Items that cannot repeat: map keys, a numbered list, a result of set operations and a local
//!   that is a set. One such list is enough, on either side: the source does not show which operand
//!   the code under test gave.
//! - A comparison with a value the test does not build, such as the set the code under test returns.
//! - A set collected into a local before the assertion: some lists repeat items by design (the
//!   colors of a mesh's vertices), and the local states that the set is meant.

use super::{
    File, Hit, MacroCall, Rule, TestFn, integer_literal, is_assert_macro, is_assignment, is_ident, let_binding, let_pattern_end, macro_calls,
    matching, norm, runs_with_assertion_within, shadow_binding, skip_turbofish, skip_ws, split_args, statement_end, top_level_at, words,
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
        // Each assertion with the values it states.
        let checks: Vec<(&MacroCall, Vec<String>)> = asserts.iter().map(|a| (a, stated(m, a))).collect();
        for a in asserts.iter().filter(|a| a.name.ends_with("assert_eq")) {
            let [left, right, ..] = a.args[..] else { continue };
            let found = [(left, right), (right, left)].into_iter().any(|(set, other)| {
                let Some(list) = collected_list(&norm(&m[set.0..set.1])) else { return false };
                let Some(other) = built(m, t, other, a.at) else { return false };
                // Either operand can be the one under test.
                let sees = |list: &str| {
                    distinct(m, t, list, a.at)
                        || checks.iter().any(|(check, values)| counts(values, list, &|read, count| same_state(m, t, read, (check, count), (a, list))))
                };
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
    let set = || local(m, t, head(chain), at).is_some_and(|text| text.contains("Set<") || starts_as_set(&text)).then(|| head(chain).len());
    step.or_else(set).is_some_and(|from| keeps_items(&chain[from..]))
}

/// Whether the value of a `let` statement without whitespace is one call of a set's constructor
/// (`HashSet::from([1, 2])`, `BTreeSet::new()`).
fn starts_as_set(statement: &str) -> bool {
    let Some((_, value)) = statement.split_once('=') else { return false };
    let Some(&open) = top_level_at(value, "(").last() else { return false };
    let call = &value[..open];
    matching(value.as_bytes(), open) == Some(value.len() - 1) && !call.contains('.') && call.split("::").any(|part| part.ends_with("Set"))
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
    maps && [".chain(", ".flatten()", ".flat_map(", ".filter_map(", ".map_while(", ".scan(", ".cycle()"]
        .iter()
        .all(|step| top_level_at(steps, step).is_empty())
}

/// The values (without whitespace) that the assertion `a` states to be equal to something: the
/// operands of `assert_eq!`, and the sides of each `==` that `assert!` requires. A bound
/// (`list.len() > 0`) states no value.
fn stated(m: &[u8], a: &MacroCall) -> Vec<String> {
    if a.name.ends_with("assert_eq") {
        return a.args.iter().take(2).flat_map(|&(from, to)| values(&norm(&m[from..to]))).collect();
    }
    let Some(&(from, to)) = a.args.first().filter(|_| a.name.ends_with("assert")) else { return vec![] };
    required(&norm(&m[from..to]))
}

/// The values that `condition` (without whitespace) needs to be equal to something.
fn required(condition: &str) -> Vec<String> {
    let mut condition = condition;
    while condition.starts_with('(') && matching(condition.as_bytes(), 0) == Some(condition.len() - 1) {
        condition = &condition[1..condition.len() - 1];
    }
    // One side of an `||` can fail.
    if !top_level_at(condition, "||").is_empty() {
        return vec![];
    }
    if let Some(&and) = top_level_at(condition, "&&").iter().find(|&&at| at > 0) {
        return [&condition[..and], &condition[and + 2..]].into_iter().flat_map(required).collect();
    }
    let equal = top_level_at(condition, "==").first().map(|&at| [&condition[..at], &condition[at + 2..]]);
    equal.into_iter().flatten().flat_map(values).collect()
}

/// The values that the operand `e` (without whitespace) holds: the items of a tuple, an array or a
/// `Some`, or `e` itself.
fn values(e: &str) -> Vec<String> {
    let e = e.trim_start_matches(['&', '*']);
    let group = ["Some", "vec!"].iter().find_map(|name| e.strip_prefix(name)).unwrap_or(e);
    let b = group.as_bytes();
    if matches!(b.first(), Some(b'(' | b'[')) && matching(b, 0) == Some(b.len() - 1) {
        return split_args(b, 1, b.len() - 1).into_iter().flat_map(|(from, to)| values(&group[from..to])).collect();
    }
    vec![e.to_owned()]
}

/// Integer types that hold every length. A list has at most `isize::MAX` items.
const WIDE: &[&str] = &["usize", "isize", "u64", "i64", "u128", "i128"];

/// Whether the stated `value` gives the number `count` (`got.len()`): the number itself, a cast of
/// it to a type that holds every length, or a sum, difference or product of it with integers.
/// `got.len() % 2` does not, and neither does `got.len() as u8`.
fn gives_number(value: &str, count: &str) -> bool {
    let is_count = |part: &str| {
        // `as u64` without its spaces. No type in [`WIDE`] has `as` in its name.
        let mut casts = part.strip_prefix(count).into_iter().flat_map(|rest| rest.split("as"));
        casts.next() == Some("") && casts.all(|kind| WIDE.contains(&kind))
    };
    let mut parts = vec![];
    let mut start = 0;
    let mut ends: Vec<usize> = ["+", "-", "*"].iter().flat_map(|op| top_level_at(value, op)).collect();
    ends.sort_unstable();
    for end in ends.into_iter().chain([value.len()]) {
        parts.push(&value[start..end]);
        start = end + 1;
    }
    parts.iter().filter(|part| is_count(part)).count() == 1
        && parts.iter().all(|part| is_count(part) || integer_literal(part).is_some_and(|n| n != 0))
}

/// Whether one of the stated `values` is the number of items `chain` gives. `same` says whether an
/// expression has the value in that assertion, where the number is read, that it has in the
/// comparison.
fn counts(values: &[String], chain: &str, same: &dyn Fn(&str, &str) -> bool) -> bool {
    let head = head(chain);
    let states = |count: &str, read: &str| values.iter().any(|value| gives_number(value, count)) && same(read, count);
    // The length of the list is the number of items only when no step leaves some out or adds some.
    let one_each =
        !["filter", "flat", "take", "skip", "chain", "zip", "step_by", "scan", "map_while"].iter().any(|step| chain.contains(&format!(".{step}")));
    states(&format!("{chain}.count()"), chain)
        || one_each && (states(&format!("{head}.len()"), head) || states(&format!("{head}.iter().count()"), head))
}

/// Methods of `Vec`, `VecDeque`, `LinkedList` and slices that change how many items a list holds.
const RESIZES: &[&str] = &[
    "append",
    "clear",
    "clone_from",
    "dedup",
    "dedup_by",
    "dedup_by_key",
    "drain",
    "extend",
    "extend_from_slice",
    "extend_from_within",
    "extract_if",
    "insert",
    "insert_mut",
    "pop",
    "pop_back",
    "pop_back_if",
    "pop_front",
    "pop_front_if",
    "pop_if",
    "push",
    "push_back",
    "push_back_mut",
    "push_front",
    "push_front_mut",
    "push_mut",
    "remove",
    "resize",
    "resize_with",
    "retain",
    "retain_mut",
    "splice",
    "split_off",
    "split_off_first",
    "split_off_last",
    "swap_remove",
    "swap_remove_back",
    "swap_remove_front",
    "truncate",
];

/// Whether `list` reads the same locals in the assertion that states `count`, the number of its
/// items, and in the one that compares the iterator `chain` of it. The test does not change them
/// between the two reads, and it can run the assertion of the number.
fn same_state(m: &[u8], t: &TestFn, list: &str, (check, count): (&MacroCall, &str), (compared, chain): (&MacroCall, &str)) -> bool {
    let start = t.open + 1;
    let body = &m[start..t.close];
    let (check_first, a, b) = (check.at <= compared.at, (check, count), (compared, chain));
    let ((first, first_read), (last, last_read)) = if check_first { (a, b) } else { (b, a) };
    // The message runs only when the assertion fails.
    let end = |a: &MacroCall, args: usize| a.args[..args.min(a.args.len())].last().map_or(a.at, |arg| arg.1) - start;
    let operands = |a: &MacroCall| (a.at - start, end(a, if a.name.ends_with("assert") { 1 } else { 2 }));
    // An operand can change the list after the first assertion reads it (`{ got.push(1); 2 }`), or
    // before the last one does.
    let (from, to) = operands(first);
    let after_first = (reads(body, first_read, (from, to)).next().unwrap_or(from), to);
    let between = (end(first, usize::MAX), last.at - start);
    let (from, to) = operands(last);
    let before_last = (from, reads(body, last_read, (from, to)).last().unwrap_or(to));
    places(list).into_iter().all(|place| {
        let name = place.split('.').next().unwrap_or(place);
        let bound = shadow_binding(body, name, last.at - start);
        bound == shadow_binding(body, name, first.at - start)
            && ![after_first, between, before_last].into_iter().any(|span| changes(body, place, bound, span))
    }) && runs_with_assertion_within(m, start, t.close, check.at, &[], true)
}

/// Where `body[from..to]` has the expression `text`, which is without whitespace.
fn reads<'a>(body: &'a [u8], text: &'a str, (from, to): Span) -> impl Iterator<Item = usize> + 'a {
    let starts = move |at: usize| !body[at].is_ascii_whitespace() && !body[..at].last().is_some_and(|&c| is_ident(c));
    (from..to).filter(move |&at| starts(at) && norm(&body[at..to]).starts_with(text))
}

/// Whether the test can run code in `body[from..to]` that changes the list at `place` (`s.objects`)
/// of the local bound at `bound`: it lends the list or what holds it as `&mut`, assigns to it, or
/// calls one of [`RESIZES`].
fn changes(body: &[u8], place: &str, bound: Option<usize>, (from, to): Span) -> bool {
    let name = place.split('.').next().unwrap_or(place);
    let holds = |outer: &str, inner: &str| inner.strip_prefix(outer).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'));
    words(body, name.as_bytes(), from, to).into_iter().any(|at| {
        let before = body[..at].trim_ascii_end();
        let (end, method) = place_end(body, at);
        let written = norm(&body[at..end]);
        if before.ends_with(b".") || !(holds(&written, place) || holds(place, &written)) || shadow_binding(body, name, at) != bound {
            return false;
        }
        let lent = before.strip_suffix(b"mut").is_some_and(|b| b.trim_ascii_end().ends_with(b"&"));
        // `let got = …` in an inner block makes another local.
        let assigned = is_assignment(body, skip_ws(body, end)) && !before.ends_with(b"let") && !before.ends_with(b"mut");
        (lent || assigned || method.is_some_and(|method| RESIZES.contains(&method.as_str())))
            && runs_with_assertion_within(body, 0, body.len(), at, &[], true)
    })
}

/// The locals, with the fields read of them (`s.objects`), that `text` (without whitespace) names.
fn places(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut found = vec![];
    let mut at = 0;
    while at < b.len() {
        let end = at + b[at..].iter().take_while(|&&c| is_ident(c)).count();
        if end == at {
            at += 1;
            continue;
        }
        let field = b[..at].ends_with(b".");
        let end = if field { end } else { place_end(b, at).0 };
        if !field && !b[at].is_ascii_digit() {
            found.push(&text[at..end]);
        }
        at = end;
    }
    found
}

/// The end of the local and its fields that start at `at`, and the method called on them.
fn place_end(b: &[u8], at: usize) -> (usize, Option<String>) {
    let name_end = |from: usize| from + b[from..].iter().take_while(|&&c| is_ident(c)).count();
    let mut end = name_end(at);
    loop {
        let dot = skip_ws(b, end);
        if b.get(dot) != Some(&b'.') {
            return (end, None);
        }
        let from = skip_ws(b, dot + 1);
        let to = name_end(from);
        if to == from {
            return (end, None);
        }
        if b.get(skip_turbofish(b, to)) == Some(&b'(') {
            return (end, Some(String::from_utf8_lossy(&b[from..to]).into_owned()));
        }
        end = to;
    }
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
    fn a_length_counts_when_the_assertion_states_it() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), want.iter().collect());";
        for (check, hits) in [
            ("assert_eq!(got.len() + 1, 3);", 0),
            ("assert_eq!(got.len() as u64, 2);", 0),
            ("assert_eq!(2, got.len() as i64 + 1);", 0),
            ("assert_eq!(got.len() as u64 as usize, 2);", 0),
            ("assert_eq!(got.iter().count() as u128, 2);", 0),
            ("assert_eq!(got.len() as u8, 2);", 1),
            ("assert_eq!(got.len() as u32, 2);", 1),
            ("assert_eq!(got.len() as f64, 2.0);", 1),
            ("assert_eq!(got.len() as u8 as usize, 2);", 1),
            ("assert_eq!(got.iter().count() as i16, 2);", 1),
            ("assert_eq!((got.len(), kind), (2, 1));", 0),
            ("assert_eq!(count(), Some(got.len()));", 0),
            ("assert!(on && got.len() == 2);", 0),
            ("assert!(on && (got.len() == 2));", 0),
            ("assert!(on && (ready || got.len() == 2));", 1),
            ("assert_eq!(got.len() % 2, 0);", 1),
            ("assert_eq!(got.len() / 2, 1);", 1),
            ("assert_eq!(got.len().min(2), 2);", 1),
            ("assert_eq!(got.len() + want.len(), 4);", 1),
            ("assert!(got.len() % 2 == 0);", 1),
            ("assert!(on || got.len() == 2);", 1),
            ("let later = || assert_eq!(got.len(), 2);\ndrop(later);", 1),
        ] {
            assert_eq!(in_test(&format!("{same}\n{check}")), hits, "{check}");
        }
    }

    #[test]
    fn a_length_counts_for_the_list_it_was_read_from() {
        let same = "assert_eq!(s.got.iter().collect::<HashSet<_>>(), [A, B].iter().collect());";
        for (between, hits) in [
            ("", 0),
            ("s.show();", 0),
            ("s.other.push(3);", 0),
            ("add(&s.got, &mut s.other);", 0),
            ("{\n    let mut s = second();\n    s.got.push(3);\n}", 0),
            ("let later = || s.got.push(3);\ndrop(later);", 0),
            ("let mut now = || s.got.push(3);\nnow();", 1),
            ("let s = second();", 1),
            ("s = second();", 1),
            ("s.got = second();", 1),
            ("s.got.push(3);", 1),
            ("s.got.extend::<Vec<_>>(more);", 1),
            ("add(&mut s);", 1),
            ("add(&mut s.got);", 1),
            ("s.got.resize_with(3, || A);", 1),
            ("s.got.extend_from_within(..1);", 1),
            ("s.got.pop_if(|n| *n == A);", 1),
            ("s.got.swap_remove_front(0);", 1),
            ("s.got.swap_remove_back(0);", 1),
        ] {
            let body = format!("let mut s = first();\nassert_eq!(s.got.len(), 2);\n{between}\n{same}");
            assert_eq!(in_test(&body), hits, "{between}");
        }
        assert_eq!(in_test(&format!("let mut s = first();\n{same}\ns.got.push(3);\nassert_eq!(s.got.len(), 3);")), 1, "a later length");
        assert_eq!(in_test(&format!("let s = first();\n{same}\nfor s in all() {{\n    assert_eq!(s.got.len(), 2);\n}}")), 1, "another list");
    }

    #[test]
    fn a_length_does_not_count_when_an_assertion_changes_the_list() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), [1, 2].iter().collect());";
        // The hits with the length before the comparison and after it.
        for (check, before, after) in [
            ("assert_eq!(got.len(), { other.push(1); 2 });", 0, 0),
            ("assert_eq!(got.len(), { got.push(1); 2 });", 1, 0),
            ("assert_eq!(got.len(), add(&mut got));", 1, 0),
            ("assert!(got.len() == 2 && got.pop() == Some(2));", 1, 0),
            ("assert_eq!({ got.push(1); 3 }, got.len());", 0, 1),
            ("assert!(got.len() == 2 && got.pop() == Some(2) && got[0] == 1);", 1, 0),
            ("assert!(got[0] == 1 && got.pop() == Some(2) && got.len() == 1);", 0, 1),
            // The message runs only when the assertion fails.
            ("assert_eq!(got.len(), 2, \"{got:?}\", got = got);", 0, 0),
            ("assert!(got.len() == 2, \"{}\", describe(&mut got));", 0, 0),
        ] {
            for (body, hits) in [(format!("{check}\n{same}"), before), (format!("{same}\n{check}"), after)] {
                assert_eq!(in_test(&format!("let mut got = read();\n{body}")), hits, "{body}");
            }
        }
        // The comparison reads the list first.
        let changed = "assert_eq!(got.iter().copied().collect::<HashSet<_>>(), { got.push(1); [1, 2] }.into());";
        for (body, hits) in [(format!("assert_eq!(got.len(), 2);\n{changed}"), 0), (format!("{changed}\nassert_eq!(got.len(), 3);"), 1)] {
            assert_eq!(in_test(&format!("let mut got = read();\n{body}")), hits, "{body}");
        }
    }

    #[test]
    fn a_local_that_starts_as_a_set_has_no_repeats() {
        for (value, hits) in [
            ("HashSet::from([1, 2])", 0),
            ("std::collections::BTreeSet::from_iter(read())", 0),
            ("HashSet::<(u8, u8)>::new()", 0),
            ("Vec::from([1, 2])", 1),
            ("read(HashSet::new())", 1),
            ("HashSet::from([1, 2]).iter().map(kind).to_vec()", 1),
        ] {
            let body = format!("let got = {value};\nassert_eq!(got.iter().copied().collect::<BTreeSet<_>>(), [1, 2].into());");
            assert_eq!(in_test(&body), hits, "{value}");
        }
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
            ("map.keys().scan((), |_, _| Some(0))", 1),
            ("map.keys().cycle().take(4)", 1),
            ("map.keys().rev().take(4)", 0),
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
