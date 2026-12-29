//! The `tag-count` rule: a test that counts the elements of a file by tags it guesses, and compares
//! the counts only with each other.
//!
//! `assert_eq!(drawn(&whole), 4 * drawn(&one))`, where `drawn` counts `<rect` and `<path`, passes
//! when the writer uses neither tag for the art (0 is 4 times 0). An `assert!(drawn(&one) > 0)`
//! beside it does not say which of the two tags was found, so a tag of another part of the file
//! can carry the comparison. Assert the exact number of the element the writer emits.
//!
//! The rule reads the counts `text.matches("<tag").count()` and sums of them, times a number, through
//! locals, functions and closures of the file. It reports an `assert_eq!` or an `assert!(a == b)` in
//! which both sides count the same tags, unless the test shows elsewhere that the tags are the right ones:
//!
//! - an assertion expects a count of the tag to equal another value than a count, and not 0;
//! - an assertion requires at least one element of a tag that it counts alone;
//! - an assertion requires two counts of the tag to differ;
//! - an assertion looks for the tag (`assert!(svg.contains("<mask"))`), and not for its absence, or the
//!   test unwraps `svg.find("<mask")`.
//!
//! The assertions of the functions of the file that the test calls count too.

use std::cell::LazyCell;
use std::collections::BTreeSet;

use super::flow::{Callable, Source, Span, arguments, callables, called, receiver, source, unborrowed, value_of, whole_call};
use super::{
    File, Hit, MacroCall, Rule, calls_at, contains, integer_literal, is_assert_macro, is_ident, literals_in, macro_calls, matching, norm, skip_ws,
    split_args, statement_end, top_level_at,
};

type Tags = BTreeSet<Vec<u8>>;

/// How many locals and calls the rule follows from an operand.
const DEPTH: usize = 6;

/// Two values that an assertion compares, and how.
type Compared = (&'static str, Span, Span);

/// A comparison of the assertion at `at`, with the tags its left and its right side count.
struct Counted {
    at: usize,
    compared: Compared,
    first: Option<Tags>,
    last: Option<Tags>,
    /// The values of the locals, the functions and the closures that the sides count through.
    read: Vec<Span>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !contains(file.src, b"matches(\"<") {
        return vec![];
    }
    let all = LazyCell::new(|| callables(&file.m));
    let mut hits = vec![];
    for t in &file.tests {
        let compared = counted(file, &all, &file.exec, (t.open, t.close));
        let shown = LazyCell::new(|| {
            let mut tags = shown_by(file, &all, &compared, &file.exec, (t.open, t.close));
            for callee in reached(file, &all, (t.open, t.close)) {
                let body = all[callee].body;
                tags.extend(shown_by(file, &all, &counted(file, &all, &file.m, body), &file.m, body));
            }
            tags
        });
        for Counted { at, compared: (op, _, right), first, last, read } in &compared {
            let (Some(first), Some(last)) = (first, last) else { continue };
            if *op != "==" || first != last || first.is_subset(&shown) {
                continue;
            }
            let named = first.iter().map(|tag| format!("`<{}`", String::from_utf8_lossy(tag))).collect::<Vec<_>>().join(" and ");
            let mut hit = file.hit(*at, Rule::TagCount, &t.name, format!("compares counts of {named} only with each other"));
            hit.last = file.lines.of(right.1);
            hit.gates.extend(read.iter().flat_map(|&(from, to)| file.lines.of(from)..=file.lines.of(to)));
            hits.push(hit);
        }
    }
    hits
}

/// The comparisons of the assertions in `m[from..to]`, with the tags that each side counts.
fn counted(file: &File, all: &[Callable], m: &[u8], (from, to): Span) -> Vec<Counted> {
    let asserts = macro_calls(m, from, to).into_iter().filter(|a| is_assert_macro(&a.name));
    let both = |a: MacroCall| {
        let of = |compared: Compared| {
            let mut read = vec![];
            let [first, last] = [compared.1, compared.2].map(|side| tags(file, all, side, 0, &mut read));
            Counted { at: a.at, compared, first, last, read }
        };
        comparisons(&file.m, &a).into_iter().map(of).collect::<Vec<_>>()
    };
    asserts.flat_map(both).collect()
}

/// The tags that the code in `span` shows to be in a file, through its comparisons `counted` and what
/// it looks for.
fn shown_by(file: &File, all: &[Callable], counted: &[Counted], m: &[u8], span: Span) -> Tags {
    let stated = counted.iter().filter_map(|c| states(&file.m, all, c.compared, (c.first.as_ref(), c.last.as_ref())));
    looked_for(file, counted, m, span).into_iter().chain(stated.flatten().cloned()).collect()
}

/// The functions of the file that the code in `span` calls, and the ones they call.
fn reached(file: &File, all: &[Callable], span: Span) -> Vec<usize> {
    let (mut found, mut spans) = (vec![], vec![span]);
    while let Some((from, to)) = spans.pop() {
        let calls = calls_at(&file.m, from, to).into_iter().filter(|(_, _, method)| !method);
        for callee in calls.flat_map(|(at, name, _)| called(file, all, &name, at)) {
            if !found.contains(&callee) {
                found.push(callee);
                spans.push(all[callee].body);
            }
        }
    }
    found
}

/// The tags that a comparison shows to be in the file, given the tags each side counts.
fn states<'a>(m: &[u8], all: &[Callable], (op, left, right): Compared, (first, last): (Option<&'a Tags>, Option<&'a Tags>)) -> Option<&'a Tags> {
    // The comparison with the count on the left.
    let (tags, op, other) = match (first, last) {
        // Two counts that differ are not both 0.
        (Some(first), Some(last)) => return (matches!(op, "!=" | "<" | ">") && first == last).then_some(first),
        (Some(first), None) => (first, op, right),
        (None, Some(last)) => (last, [("<", ">"), ("<=", ">="), (">", "<"), (">=", "<=")].into_iter().find(|o| o.0 == op).map_or(op, |o| o.1), left),
        (None, None) => return None,
    };
    let zero = integer_literal(&norm(&m[other.0..other.1])) == Some(0);
    let shows = match op {
        // A count of another text (`</g>`) is 0 too when the tag is not there.
        "==" => !zero && !counts_text(m, all, other),
        // A bound shows one of the tags, and which one only when there is no other.
        "!=" => zero && tags.len() == 1,
        ">" => tags.len() == 1,
        ">=" => !zero && tags.len() == 1,
        _ => false,
    };
    shows.then_some(tags)
}

/// The comparisons that an assertion requires: the operands of `assert_eq!` and `assert_ne!`, or the
/// sides of each comparison in `assert!`. The items of two tuples are compared one by one.
pub(super) fn comparisons(m: &[u8], a: &MacroCall) -> Vec<Compared> {
    let op = [("assert_eq", "=="), ("assert_ne", "!=")].into_iter().find(|(name, _)| a.name.ends_with(name)).map(|(_, op)| op);
    if let Some(op) = op {
        let [left, right, ..] = a.args[..] else { return vec![] };
        return pairs(m, left, right).into_iter().map(|(left, right)| (op, left, right)).collect();
    }
    let sides = |(from, to): Span| {
        let part = std::str::from_utf8(&m[from..to]).ok()?;
        let at = ["==", "!=", ">=", "<=", ">", "<"].into_iter().find_map(|op| Some((op, *top_level_at(part, op).first()?)));
        at.map(|(op, at)| (op, (from, from + at), (from + at + op.len(), to)))
    };
    conditions(m, a).into_iter().filter_map(sides).collect()
}

/// The conditions that `assert!` requires, each one side of its `&&`. Either side of a `||` can be false.
pub(super) fn conditions(m: &[u8], a: &MacroCall) -> Vec<Span> {
    let Some(&(from, to)) = a.args.first() else { return vec![] };
    let Ok(text) = std::str::from_utf8(&m[from..to]) else { return vec![] };
    if !top_level_at(text, "||").is_empty() {
        return vec![];
    }
    let ends = top_level_at(text, "&&").into_iter().map(|at| from + at).chain([to]);
    let mut start = from;
    ends.map(|end| (std::mem::replace(&mut start, (end + 2).min(to)), end)).collect()
}

/// Whether the expression counts the matches of a text, whatever the text is (`svg.matches("</g>").count()`).
fn counts_text(m: &[u8], all: &[Callable], span: Span) -> bool {
    let (from, to) = unborrowed(m, span);
    let text = String::from_utf8_lossy(&m[from..to]);
    let (from, to) = match source(m, all, &text, from) {
        Some(Source::Let(value)) if text.bytes().all(is_ident) => value,
        _ => (from, to),
    };
    let text = norm(&m[from..to]);
    text.contains(".matches(") && text.ends_with(".count()")
}

/// The operands, or the items of each when both are tuples or arrays of one length. A tuple beside
/// another expression gives each of its items with that expression.
fn pairs(m: &[u8], left: Span, right: Span) -> Vec<(Span, Span)> {
    let items = |span: Span| {
        let (from, to) = unborrowed(m, span);
        let group = from < to && matches!(m[from], b'(' | b'[') && matching(m, from) == Some(to - 1);
        if group { split_args(m, from + 1, to - 1) } else { vec![] }
    };
    let (first, last) = (items(left), items(right));
    match (first.len(), last.len()) {
        (0 | 1, 0 | 1) => vec![(left, right)],
        (a, b) if a == b => first.into_iter().zip(last).flat_map(|(left, right)| pairs(m, left, right)).collect(),
        _ => first.into_iter().map(|item| (item, right)).chain(last.into_iter().map(|item| (left, item))).collect(),
    }
}

/// The tags that the expression counts, when it is nothing but such counts, added or times a value.
/// `read` takes the values of the locals, the functions and the closures that it goes through.
fn tags(file: &File, all: &[Callable], span: Span, depth: usize, read: &mut Vec<Span>) -> Option<Tags> {
    let m = &file.m;
    if depth > DEPTH {
        return None;
    }
    let (from, to) = unborrowed(m, span);
    if from < to && m[from] == b'(' && matching(m, from) == Some(to - 1) {
        return tags(file, all, (from + 1, to - 1), depth + 1, read);
    }
    let text = std::str::from_utf8(&m[from..to]).ok()?;
    let parts = |op: &str| {
        let mut start = from;
        let ends = top_level_at(text, op).into_iter().map(|at| from + at).chain([to]);
        ends.map(|end| (std::mem::replace(&mut start, end + 1), end)).collect::<Vec<Span>>()
    };
    let sum = parts("+");
    if sum.len() > 1 {
        return sum.into_iter().map(|part| tags(file, all, part, depth + 1, read)).try_fold(Tags::new(), |found, part| Some(&found | &part?));
    }
    let product = parts("*");
    if product.len() > 1 {
        let mut counts = product.into_iter().filter_map(|part| tags(file, all, part, depth + 1, read));
        return counts.next().filter(|_| counts.next().is_none());
    }
    if text.bytes().all(is_ident) {
        let Source::Let(value) = source(m, all, text, from)? else { return None };
        read.push(value);
        return tags(file, all, value, depth + 1, read);
    }
    if let Some((at, name)) = whole_call(m, (from, to)) {
        let [callee] = called(file, all, &name, at)[..] else { return None };
        let value = value_of(m, &all[callee])?;
        read.push(value);
        return tags(file, all, value, depth + 1, read);
    }
    let open = from + top_level_at(text, ".matches").last()? + ".matches".len();
    let close = matching(m, open).filter(|&close| m[open] == b'(' && norm(&m[close + 1..to]) == ".count()")?;
    let literals = literals_in(file.src, m, open, close);
    let [literal] = literals.as_slice() else { return None };
    Some([tag(literal).filter(|_| norm(&m[open + 1..close]) == "\"\"")?].into())
}

/// The name of the element whose start tag the literal begins with (`rect` for `<rect x=`).
fn tag(literal: &[u8]) -> Option<Vec<u8>> {
    let name = literal.strip_prefix(b"<")?;
    let end = name.iter().position(|c| !(c.is_ascii_alphanumeric() || matches!(c, b':' | b'-' | b'_'))).unwrap_or(name.len());
    name.first().is_some_and(u8::is_ascii_alphabetic).then(|| name[..end].to_vec())
}

/// A search of a text for a tag: `svg.contains("<mask")`, `svg.find("<mask")`.
struct Look {
    /// Where the text starts, and where the call ends.
    span: Span,
    tag: Vec<u8>,
}

/// The searches in `m[from..to]`.
fn looks(file: &File, m: &[u8], (from, to): Span) -> Vec<Look> {
    let calls = calls_at(m, from, to).into_iter().filter(|(_, name, method)| *method && matches!(name.as_str(), "contains" | "find"));
    let look = |(at, name, _): (usize, String, bool)| {
        let args = arguments(m, at);
        let [arg] = args[..] else { return None };
        let literals = literals_in(file.src, m, arg.0, arg.1);
        let [literal] = literals.as_slice() else { return None };
        let end = matching(m, skip_ws(m, at + name.len()))? + 1;
        Some(Look { span: (receiver(m, at).0, end), tag: tag(literal)? })
    };
    calls.filter_map(look).collect()
}

/// The tag that the whole condition in `span` searches for, and whether the condition holds when the
/// tag is there (`svg.contains("<mask")`) or when it is not (`!svg.contains("<mask")`).
fn look(file: &File, m: &[u8], span: Span) -> Option<(Vec<u8>, bool)> {
    let (mut from, to) = unborrowed(m, span);
    let mut there = true;
    while m[from..to].starts_with(b"!") {
        from = skip_ws(m, from + 1);
        there = !there;
    }
    let look = looks(file, m, (from, to)).into_iter().find(|look| look.span.0 == from)?;
    match norm(&m[look.span.1..to]).as_str() {
        "" | ".is_some()" => Some((look.tag, there)),
        ".is_none()" => Some((look.tag, !there)),
        _ => None,
    }
}

/// The tags that the code in `m[from..to]` finds in a text, or fails: through an assertion of a search,
/// or `svg.find("<mask").unwrap()`.
fn looked_for(file: &File, counted: &[Counted], m: &[u8], (from, to): Span) -> Tags {
    let unwrapped = looks(file, m, (from, to)).into_iter().filter(|look| {
        let after = norm(&m[look.span.1..statement_end(m, look.span.1)]);
        after.starts_with(".unwrap()") || after.starts_with(".expect(")
    });
    let mut found: Tags = unwrapped.map(|look| look.tag).collect();
    for a in macro_calls(m, from, to).into_iter().filter(|a| a.name.ends_with("assert")) {
        for span in conditions(m, &a) {
            if let Some((tag, there)) = look(file, m, span) {
                found.extend(there.then_some(tag));
            } else if contains(&m[span.0..span.1], b".any(") && !m[span.0..span.1].trim_ascii_start().starts_with(b"!") {
                // `lines.any(|line| line.contains("<path"))`
                let all = looks(file, m, span).into_iter().filter(|look| !m[..look.span.0].trim_ascii_end().ends_with(b"!"));
                found.extend(all.filter(|_| !contains(&m[span.0..span.1], b"||")).map(|look| look.tag));
            }
        }
    }
    for &Counted { compared: (op, left, right), .. } in counted {
        let (tag, there, other) = match (look(file, &file.m, left), look(file, &file.m, right)) {
            (Some((tag, there)), None) => (tag, there, right),
            (None, Some((tag, there))) => (tag, there, left),
            _ => continue,
        };
        let shows = match (op, norm(&file.m[other.0..other.1]).as_str()) {
            ("==", "false" | "None") | ("!=", "true") => !there,
            ("==", _) | ("!=", "false" | "None") => there,
            _ => false,
        };
        found.extend(shows.then_some(tag));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "tag-count").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    /// Counts the square of a drawing by the two tags it can have.
    const DRAWN: &str = "let drawn = |svg: &str| svg.matches(\"<rect\").count() + svg.matches(\"<path\").count();\n";
    const FOUR: &str = "assert_eq!(drawn(&whole), 4 * drawn(&one));";

    #[test]
    fn counts_compared_only_with_each_other_are_found() {
        for body in [
            format!("{DRAWN}assert!(drawn(&one) > 0, \"{{one}}\");\n{FOUR}"),
            format!("{DRAWN}assert!(drawn(&whole) == drawn(&one) * 4);"),
            format!("{DRAWN}let (a, n) = (1, 2);\nlet all = drawn(&whole);\nassert_eq!((all, n), (drawn(&one), 2));"),
            "assert_eq!(a.matches(\"<path \").count(), 2 * b.matches(\"<path\").count());".to_owned(),
            "let n = a.matches(\"<g\").count();\nassert_eq!(b.matches(\"<g\").count(), n);".to_owned(),
            "let n = |s: &str| -> usize { s.matches(\"<g\").count() };\nassert_eq!(n(&a), n(&b));".to_owned(),
        ] {
            assert_eq!(in_test(&body), 1, "{body}");
        }
        let function =
            "fn drawn(svg: &str) -> usize {\n    svg.matches(\"<rect\").count()\n}\n#[test]\nfn t() {\n    assert_eq!(drawn(&a), drawn(&b));\n}\n";
        assert_eq!(hits(function).len(), 1);
    }

    #[test]
    fn counts_with_a_number_or_a_tag_the_test_shows_pass() {
        for body in [
            format!("{DRAWN}assert_eq!(drawn(&one), 1);\n{FOUR}"),
            format!("{DRAWN}assert_eq!(drawn(&whole), 4 * doc.instances());"),
            format!("{DRAWN}assert_eq!((drawn(&one), warned), (1, true));\n{FOUR}"),
            format!("{DRAWN}assert_eq!((drawn(&one), warned), made());\n{FOUR}"),
            // Which of the two is drawn.
            format!("{DRAWN}assert!(one.contains(\"<rect x\") && one.contains(\"<path d\"));\n{FOUR}"),
            "assert_eq!(a.matches(\"<mask\").count(), b.matches(\"<mask\").count());\nassert_eq!(a.contains(\"<mask\"), opacity < 1.0);".to_owned(),
            // One tag, which the file holds.
            "assert!(a.matches(\"<g\").count() > 0);\nassert_eq!(a.matches(\"<g\").count(), b.matches(\"<g\").count());".to_owned(),
            "let n = |s: &str| s.matches(\"<g\").count();\nassert_eq!(n(&a), n(&b));\nassert!(n(&c) > n(&a));".to_owned(),
            // Other counts.
            "assert_eq!(a.matches(\"<g\").count(), a.matches(\"</g>\").count());".to_owned(),
            "assert_eq!(a.matches(\"<g\").count(), a.matches(\"<path\").count());".to_owned(),
            "assert_eq!(a.matches(\"id=\").count(), b.matches(\"id=\").count());".to_owned(),
            "assert_eq!(a.matches(\"<g\").count(), b.matches(\"<g\").count() + 1);".to_owned(),
            "assert!(skipped || ready && a.matches(\"<g\").count() == b.matches(\"<g\").count());".to_owned(),
        ] {
            assert_eq!(in_test(&body), 0, "{body}");
        }
    }

    #[test]
    fn a_check_that_passes_without_the_tag_does_not_show_it() {
        let same = "assert_eq!(a.matches(\"<g\").count(), b.matches(\"<g\").count());";
        for (check, hits) in [
            ("assert_eq!(empty.matches(\"<g\").count(), 0);", 1),
            ("assert!(a.matches(\"<g\").count() < 10);", 1),
            ("assert!(10 >= a.matches(\"<g\").count());", 1),
            ("assert!(a.matches(\"<g\").count() >= 0);", 1),
            ("assert_ne!(a.matches(\"<g\").count(), 5);", 1),
            ("assert!(!a.contains(\"<g\"));", 1),
            ("assert!(!a.contains(\"<g\") && !b.contains(\"<g\"));", 1),
            ("assert_eq!(a.contains(\"<g\"), false);", 1),
            ("assert!(a.find(\"<g\").is_none());", 1),
            ("assert!(empty || ready && a.matches(\"<g\").count() > 0);", 1),
            ("assert!(0 < a.matches(\"<g\").count());", 0),
            ("assert!(a.matches(\"<g\").count() != 0);", 0),
            ("assert!(!empty && a.contains(\"<g\"));", 0),
            ("assert!(a.find(\"<g\").is_some());", 0),
            ("assert_eq!(false, a.contains(\"<g\"));", 1),
            ("assert!(!(a.contains(\"<g\") || b.contains(\"<g\")));", 1),
            ("assert!(a.contains(\"<g\") || b.contains(\"<g\"));", 1),
            ("assert_eq!(a.contains(\"<g\"), b.contains(\"<g\"));", 1),
            ("assert_eq!(a.matches(\"<g\").count(), a.matches(\"</g>\").count());", 1),
            ("let ends = a.matches(\"</g>\").count();\nassert_eq!(a.matches(\"<g\").count(), ends);", 1),
            // Nothing asserts what a filter finds.
            ("let lines: Vec<_> = a.lines().filter(|l| l.contains(\"<g\")).collect();", 1),
            ("if a.contains(\"<g\") {\n    show();\n}", 1),
            ("assert!(!a.lines().any(|l| l.contains(\"<g\")));", 1),
            ("assert!(a.lines().any(|l| l.contains(\"<g\")));", 0),
            ("assert_ne!(a.find(\"<g\"), None);", 0),
            ("let at = a.find(\"<g\").unwrap();", 0),
            ("let at = a.find(\"<g \").expect(\"a group\");", 0),
        ] {
            assert_eq!(in_test(&format!("{check}\n{same}")), hits, "{check}");
        }
    }

    #[test]
    fn a_count_times_another_value_is_a_count() {
        assert_eq!(in_test(&format!("{DRAWN}assert_eq!(drawn(&whole), copies * drawn(&one));")), 1);
        assert_eq!(in_test(&format!("{DRAWN}assert_eq!(drawn(&whole), copies * drawn(&one));\nassert_eq!(drawn(&a), drawn(&b));")), 2);
        assert_eq!(in_test(&format!("{DRAWN}assert_eq!(drawn(&whole), drawn(&rows) * drawn(&columns));")), 0);
    }

    #[test]
    fn a_function_the_test_calls_can_show_the_tag() {
        for (number, count) in [("1", 0), ("0", 1)] {
            let helpers = format!(
                "fn one_path(svg: &str) {{\n    assert_eq!(svg.matches(\"<path\").count(), {number});\n}}\nfn check(svg: &str) {{\n    one_path(svg);\n}}\n"
            );
            for call in ["one_path", "check"] {
                let test = format!(
                    "#[test]\nfn t() {{\n    {call}(&one);\n    assert_eq!(whole.matches(\"<path\").count(), 4 * one.matches(\"<path\").count());\n}}\n"
                );
                assert_eq!(hits(&format!("{helpers}{test}")).len(), count, "{call}: {number}");
            }
        }
        let uncalled = "fn one_path(svg: &str) {\n    assert_eq!(svg.matches(\"<path\").count(), 1);\n}\n#[test]\nfn t() {\n    \
                        assert_eq!(whole.matches(\"<path\").count(), 4 * one.matches(\"<path\").count());\n}\n";
        assert_eq!(hits(uncalled).len(), 1);
    }

    #[test]
    fn a_bound_on_two_tags_shows_neither() {
        for (bound, hits) in [
            ("assert!(drawn(&one) > 0);", 1),
            ("assert!(drawn(&one) >= 1);", 1),
            ("assert_ne!(drawn(&one), 0);", 1),
            ("assert!(drawn(&one) > 3);", 1),
            ("assert!(drawn(&two) > drawn(&one));", 0),
            ("assert!(drawn(&two) >= drawn(&one));", 1),
            ("assert!(one.contains(\"<rect\"));", 1),
        ] {
            assert_eq!(in_test(&format!("{DRAWN}{bound}\n{FOUR}")), hits, "{bound}");
        }
    }

    #[test]
    fn the_hit_covers_both_counts_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nassert_eq!(\n    a.matches(\"<g\").count(),\n    b.matches(\"<g\").count(),\n);\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(3, "compares counts of `<g` only with each other")]);
        assert!(touches(&found[0], Some(&[5].into())), "the second count");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        // A change of what is counted.
        let through = "#[test]\nfn t() {\nlet n = |s: &str| s.matches(\"<g\").count();\nshow();\nassert_eq!(n(&a), n(&b));\n}\n";
        let through = hits(through);
        assert_eq!(through.len(), 1);
        assert!(touches(&through[0], Some(&[3].into())), "the closure that counts");
        assert!(!touches(&through[0], Some(&[4].into())), "the line after it");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("tag-count") && failed.contains("exact number"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow tag-count the two writers share the tags\nassert_eq!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
