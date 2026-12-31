//! The `hidden-error` rule: an assertion that a result is `Ok`, which fails without its error.
//!
//! `assert!(s.execute(id, &params).is_ok())` fails with `assertion failed: s.execute(id, &params).is_ok()`.
//! The error says which check refused the call, and nothing shows it. On a system or a runner that the
//! author does not have, the log is all there is. `assert!(r.is_ok(), "{:?}", r.err())` shows the error, and
//! so does `unwrap`.
//!
//! The rule reads each part of the condition of an `assert!`, a `debug_assert!` and a `prop_assert!` that
//! has to hold. It reports `….is_ok()` unless the message shows the result by its name (`"{r:?}"`,
//! `"{:?}", r.err()`). The same call in the message runs again and can give another result, so a call needs a
//! local for its result. It does not report what
//! `catch_unwind` or the `join()` of a thread gives, also through a local: the error is the value of a
//! panic, whose message is in the log already. A `!r.is_ok()` and a condition with an outer `||` do not
//! need the result to be `Ok`, so neither is reported. A test with `#[should_panic]` can want the assertion
//! to fail. A test that only makes such checks has an `only-weak` hit, whose fix reads the value, so it
//! gets no second one.

use std::cell::OnceCell;

use super::asserted::asserted;
use super::dropped_frame::is_member;
use super::flow::{Callable, Source, Span, callables, source};
use super::random_source::{captured, captures};
use super::{File, Hit, Rule, TestFn, contains, is_assignment, is_ident, norm, should_panic_attr, top_level_at};

/// The methods that give the same result by reference.
const SAME: [&str; 4] = [".as_ref()", ".as_mut()", ".as_deref()", ".clone()"];

/// `others` are the hits of the rules that read a whole test.
pub(super) fn hits(file: &File, others: &[Hit]) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"is_ok") {
        return vec![];
    }
    let left_out = |t: &TestFn| {
        let weak = |hit: &Hit| matches!(hit.rule, Rule::OnlyWeak) && hit.test == t.name && hit.last == file.lines.of(t.close);
        should_panic_attr(m, t.attr, t.fn_at) || others.iter().any(weak)
    };
    let left_out: Vec<&TestFn> = file.tests.iter().filter(|t| left_out(t)).collect();
    let functions = OnceCell::new();
    let mut hits = vec![];
    for assertion in asserted(file) {
        if left_out.iter().any(|t| t.open <= assertion.at && assertion.at <= t.close) {
            continue;
        }
        let hidden = assertion.parts.iter().find_map(|&part| {
            let result = result(file, part)?;
            let panic = || caught_panic(m, functions.get_or_init(|| callables(m)), &result, assertion.at);
            (!shown(file, &assertion.message, &result) && !panic()).then_some(result)
        });
        if let Some(result) = hidden {
            let what = if is_place(&result) { format!("`{result}`") } else { "a call".to_owned() };
            let note = format!("does not show the error of {what} when it fails");
            let mut hit = file.hit(assertion.at, Rule::HiddenError, file.test_at(assertion.at), note);
            hit.last = file.lines.of(assertion.end);
            hits.push(hit);
        }
    }
    hits
}

/// The result that `part` needs to be `Ok`, without the whitespace between its tokens.
fn result(file: &File, part: Span) -> Option<String> {
    // The text of a literal can hold an operator, and it tells two calls apart.
    let masked = norm(&file.m[part.0..part.1]);
    if ["==", "!=", "|", "^"].iter().any(|op| !top_level_at(&masked, op).is_empty()) {
        return None;
    }
    let text = file.src_norm(part);
    let mut result = text.strip_suffix(".is_ok()").filter(|result| !result.starts_with('!'))?;
    while let Some(same) = SAME.iter().find_map(|method| result.strip_suffix(method)) {
        result = same;
    }
    Some(result.trim_start_matches(['&', '*']).to_owned())
}

/// Whether `result` is a name, a field or an entry (`done.results[0]`, `results[&id]`), not what a call gives.
fn is_place(result: &str) -> bool {
    // A map takes its key borrowed.
    result.replace("[&", "[").bytes().all(|c| is_ident(c) || matches!(c, b'.' | b'[' | b']'))
}

/// Whether the message shows `result`: as an argument, or by its name in the format string. A call in the message runs
/// again and can give another result, so only one with a name can be shown.
fn shown(file: &File, message: &[Span], result: &str) -> bool {
    let Some((_, arguments)) = message.split_first().filter(|_| is_place(result)) else { return false };
    let passed = arguments.iter().any(|&(from, to)| {
        // Without the text of a literal, which can hold the name.
        let text = norm(&file.m[from..to]);
        text.match_indices(result).any(|(at, _)| {
            let (before, after) = (&text.as_bytes()[..at], &text[at + result.len()..]);
            // `other.r` is another value, and `r = other` only names one.
            let starts = !before.last().is_some_and(|&c| is_ident(c)) && !is_member(text.as_bytes(), at);
            let ends = !after.bytes().next().is_some_and(is_ident) && !is_assignment(after.as_bytes(), 0);
            // Whether it is `Ok` is known when the assertion fails.
            let answer = [".is_ok()", ".is_err()"].iter().any(|answer| after.starts_with(answer));
            starts && ends && !answer
        })
    });
    let is_result = |(_, name): &(usize, &[u8])| *name == result.as_bytes();
    let nested = || arguments.iter().any(|&argument| captures(file.src, &file.m, argument).iter().any(is_result));
    passed || captured(file.src, &file.m, message).iter().any(is_result) || nested()
}

/// Whether the error of `result` is the value of a panic.
fn caught_panic(m: &[u8], all: &[Callable], result: &str, at: usize) -> bool {
    let caught = |value: &str| {
        let call = value.split('(').next().unwrap_or_default();
        call.rsplit("::").next() == Some("catch_unwind") || value.ends_with(".join()")
    };
    let local = || match source(m, all, result, at) {
        Some(Source::Let((from, to))) => caught(&norm(&m[from..to])),
        _ => false,
    };
    caught(result) || local()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "hidden-error").collect()
    }

    fn in_test(body: &str) -> Vec<String> {
        hits(&format!("#[test]\nfn t() {{\n{body}\nassert_eq!(count(), 1);\n}}\n")).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn an_assertion_that_loses_the_error_is_reported() {
        for body in [
            "assert!(parse(\"a\").is_ok());",
            "assert!(s.execute(\"file.new\", &json!({})).is_ok(), \"{id} {key}\");",
            "assert!((n == 1 && parse(\"a\").is_ok()));",
            "assert!(parse(\"a\").as_ref().is_ok(), \"it reads {:?}\", \"a\");",
            "prop_assert!(parse(&text).is_ok());",
            "debug_assert!(\n    parse(\"a\")\n        .is_ok()\n);",
            "assert!(s.run(a).is_ok(), \"{:?}\", s.run(b));",
            "assert!(parse(\"a|b\").is_ok(), \"{:?}\", parse(\"other\"));",
            "assert!(replies.try_recv().is_ok(), \"{:?}\", replies.try_recv());",
            "for case in CASES {\n    assert!(parse(case).is_ok(), \"{case}\");\n}",
        ] {
            assert_eq!(in_test(body), ["does not show the error of a call when it fails"], "{body}");
        }
        for body in [
            "let r = parse(\"a\");\nassert!(r.is_ok());",
            "let r = parse(\"a\");\nassert!(r.is_ok(), \"read: {}\", r.is_ok());",
            "let r = parse(\"a\");\nassert!(r.as_ref().is_ok(), \"it reads {}\", other.name);",
            // Another name that holds this one.
            "let r = parse(\"a\");\nassert!(r.is_ok(), \"{rest} {}\", other);",
            // A field of the name, a text with it and an argument with it.
            "let r = parse(\"a\");\nassert!(r.is_ok(), \"{:?}\", other.r);",
            "let r = parse(\"a\");\nassert!(r.is_ok(), \"{}\", label(\"r\"));",
            "let r = parse(\"a\");\nassert!(r.is_ok(), \"{r:?}\", r = other);",
            // Two braces are a brace of the text.
            "let r = parse(\"a\");\nassert!(r.is_ok(), \"{{r:?}}\");",
        ] {
            assert_eq!(in_test(body), ["does not show the error of `r` when it fails"], "{body}");
        }
        assert_eq!(in_test("assert!(done.results[0].is_ok());"), ["does not show the error of `done.results[0]` when it fails"]);
    }

    #[test]
    fn an_assertion_that_shows_the_error_or_needs_none_is_not_reported() {
        for body in [
            "parse(\"a\").unwrap();",
            "assert!(r.is_ok(), \"{r:?}\");",
            "assert!(r.is_ok(), \"{r}\");",
            "assert!(r.is_ok(), \"{{{r:?}}}\");",
            "assert!(r.is_ok(), \"{r:?}\", r = r.err());",
            "assert!(r.is_ok(), \"{:?}\", ..r.as_ref().err());",
            "assert!(r.is_ok(), \"{}\", format!(\"{r:?}\"));",
            "assert!(r.is_ok(), \"{name}: {:?}\", r.err());",
            "assert!(r.is_ok() && n == 1, \"{:?}\", r.as_ref().err());",
            "assert!(done.results[0].is_ok(), \"{:?}\", done.results[0]);",
            "assert!(results[&id].is_ok(), \"{:?}\", results[&id]);",
            // The result does not have to be `Ok`.
            "assert!(!parse(\"a\").is_ok());",
            "assert!(parse(\"a\").is_ok() || flag);",
            "assert!(cached | refresh().is_ok());",
            "assert!(flag == parse(\"a\").is_ok());",
            "assert_eq!(parse(\"a\").is_ok(), valid);",
            "if parse(\"a\").is_ok() {\n    check();\n}",
            "assert!(list.iter().all(|x| x.is_ok()));",
            // The panic printed its message.
            "assert!(std::panic::catch_unwind(|| draw(\"a\")).is_ok());",
            "assert!(catch_unwind(AssertUnwindSafe(|| draw())).is_ok(), \"{name}\");",
            "assert!(worker.join().is_ok());",
            "let drawn = catch_unwind(|| draw());\nassert!(drawn.is_ok());",
        ] {
            assert_eq!(in_test(body), [""; 0], "{body}");
        }
        let ships = lint_file("crates/x/src/lib.rs", "fn ships() {\n    debug_assert!(parse(1).is_ok());\n}\n", &Ctx::default());
        assert_eq!(ships.iter().filter(|h| h.rule.id() == "hidden-error").count(), 0, "code that ships");
    }

    #[test]
    fn a_test_with_only_weak_checks_or_an_expected_panic_gets_no_hit() {
        let weak = "#[test]\nfn weak() {\n    assert!(parse(\"a\").is_ok());\n}\n";
        let strong = "#[test]\nfn strong() {\n    assert!(parse(\"a\").is_ok());\n    assert_eq!(count(), 1);\n}\n";
        let lines = |src: &str| hits(src).into_iter().map(|h| (h.line, h.test)).collect::<Vec<_>>();
        assert_eq!(lines(&format!("{weak}{strong}")), [(7, "strong".to_owned())]);
        assert_eq!(lines(&format!("#[should_panic]\n{strong}{strong}")), [(9, "strong".to_owned())]);
        assert_eq!(lines("fn opens(path: &str) {\n    assert!(open(path).is_ok());\n}\n"), [(2, String::new())], "a helper of the tests");
    }

    #[test]
    fn the_hit_is_the_assertion_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\n    let n = 1;\n    assert!(\n        parse(n)\n            .is_ok()\n    );\n    assert_eq!(n, 1);\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(4, "t")]);
        assert!(touches(&found[0], Some(&[6].into())), "a line of its condition");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("hidden-error") && failed.contains("r.err()"), "{failed}");
        let allowed = src.replace("    assert!(", "    // test-lint: allow hidden-error the error is `()`\n    assert!(");
        assert_ne!(src, allowed);
        assert_eq!(hits(&allowed).len(), 0);
    }
}
