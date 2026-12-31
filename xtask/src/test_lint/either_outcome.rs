//! The `either-outcome` rule: an assertion that passes when the call succeeds and when it fails.
//!
//! `assert!(matches!(r, Ok(_) | Err(Error::TooLarge)))` holds for a file that opens and for one that is
//! refused, so a change from one to the other passes. For one input the code does one of the two, and the
//! test says which.
//!
//! The rule reads each part of the condition of an `assert!`, a `debug_assert!` and a `prop_assert!` that
//! has to hold. It reports a `matches!` whose pattern takes an `Ok` and an `Err`, when one of the two takes
//! any value (`_`, `..`, and `()` of an `Ok`), and an `||` of `is_ok()` and `is_err()`, or of `is_some()`
//! and `is_none()`, of the same expression: a call that is written twice runs again, but no answer of the
//! first one fails the test on its own. It does not report a pattern with an `if`, or one that names both
//! values (`Ok(3) | Err(3)`, the place that a binary search gives).

use super::asserted::{asserted, bare, operands};
use super::flow::{Span, path_start};
use super::{File, Hit, Rule, contains, macro_calls, norm, words};

/// The two answers of which every value gives one.
const OPPOSITE: [(&str, &str); 2] = [(".is_ok()", ".is_err()"), (".is_some()", ".is_none()")];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if ![&b"matches!"[..], b"is_err", b"is_none"].iter().any(|word| contains(m, word)) {
        return vec![];
    }
    let mut hits = vec![];
    for assertion in asserted(file) {
        let note = assertion.parts.iter().find_map(|&part| {
            if takes_both(m, part) {
                return Some("passes with a success and with an error".to_owned());
            }
            let expression = always(file, part)?;
            Some(format!("takes either answer of `{expression}`"))
        });
        if let Some(note) = note {
            let mut hit = file.hit(assertion.at, Rule::EitherOutcome, file.test_at(assertion.at), note);
            hit.last = file.lines.of(assertion.end);
            hits.push(hit);
        }
    }
    hits
}

/// Whether `part` is a `matches!` whose pattern takes both outcomes, one of them with any value.
fn takes_both(m: &[u8], (from, to): Span) -> bool {
    let call = macro_calls(m, from, to).into_iter().find(|call| call.name == "matches" && path_start(m, call.at) == from);
    let Some(&pattern) = call.as_ref().and_then(|call| call.args.get(1)) else { return false };
    // The macro is the whole part, not one side of a comparison.
    let ends = |last: &Span| matches!(norm(&m[last.1..to]).trim_start_matches(','), ")" | "]" | "}");
    let whole = call.is_some_and(|call| call.args.last().is_some_and(ends));
    if !whole || !words(m, b"if", pattern.0, pattern.1).is_empty() {
        return false;
    }
    let taken = |outcome: &str| -> Vec<String> {
        let ways = operands(m, bare(m, pattern), "|").into_iter();
        ways.filter_map(|(from, to)| Some(norm(&m[from..to]).strip_prefix(outcome)?.strip_suffix(')')?.to_owned())).collect()
    };
    let (ok, err) = (taken("Ok("), taken("Err("));
    let any = |values: &[String], any: &[&str]| values.iter().any(|value| any.contains(&value.as_str()));
    !ok.is_empty() && !err.is_empty() && (any(&ok, &["_", "..", "()"]) || any(&err, &["_", ".."]))
}

/// The expression that `part` asks for one answer or the opposite one.
fn always(file: &File, part: Span) -> Option<String> {
    // The text of a literal tells two calls apart.
    let sides: Vec<String> = sides(&file.m, part).into_iter().map(|side| file.src_norm(side)).collect();
    OPPOSITE.iter().find_map(|&(one, other)| {
        let asked = |answer: &str| sides.iter().filter_map(|side| side.strip_suffix(answer)).collect::<Vec<_>>();
        let others = asked(other);
        asked(one).into_iter().find(|expression| others.contains(expression)).map(str::to_owned)
    })
}

/// The operands of the `||`s of an expression, also of the ones in parentheses inside another `||`.
fn sides(m: &[u8], part: Span) -> Vec<Span> {
    let sides = operands(m, part, "||");
    if sides.is_empty() { vec![part] } else { sides.into_iter().flat_map(|side| self::sides(m, side)).collect() }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "either-outcome").collect()
    }

    fn in_test(body: &str) -> Vec<String> {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn an_assertion_that_takes_both_outcomes_is_reported() {
        for body in [
            "assert!(matches!(r, Ok(_) | Err(TOO_LARGE)), \"{r:?}\");",
            "assert!(matches!(r.as_ref().map_err(String::as_str), Ok(_) | Err(_)));",
            "assert!(matches!(open(\"a|b\"), Err(Error::Limit(..)) | Ok(..),));",
            "assert!(matches!(r, Ok(()) | Err(Error::Busy)) && n == 1);",
            "assert!(matches!(r, (Ok(3) | Err(_))));",
            "assert!(std::matches!(r, Ok(_) | Err(_)));",
            "assert!(matches! { r, Ok(_) | Err(_) });",
            "prop_assert!(matches!(\n    r,\n    Ok(_)\n        | Err(Error::A)\n        | Err(Error::B)\n));",
        ] {
            assert_eq!(in_test(body), ["passes with a success and with an error"], "{body}");
        }
        for (body, expression) in [
            ("assert!(r.is_ok() || r.is_err());", "r"),
            ("assert!(n == 1 && (run(\"a\").is_err() || flag || run( \"a\" ).is_ok()));", "run(\"a\")"),
            ("assert!(found.is_none() || found.is_some());", "found"),
            ("assert!(flag || (r.is_ok() || r.is_err()));", "r"),
        ] {
            assert_eq!(in_test(body), [format!("takes either answer of `{expression}`")], "{body}");
        }
    }

    #[test]
    fn an_assertion_of_one_outcome_is_not_reported() {
        for body in [
            "assert!(matches!(r, Ok(_)));",
            "assert!(matches!(r, Err(Error::A) | Err(Error::B)));",
            "assert!(matches!(r, Ok(1 | 2)));",
            "assert!(matches!(at, Ok(3) | Err(3)));",
            "assert!(matches!(at, Ok(n) | Err(n) if n == 3));",
            "assert!(matches!(r, Ok(_) | Err(Error::A)) == expected);",
            "assert!(!matches!(r, Ok(_) | Err(Error::A)), \"{r:?}\");",
            "assert!(matches!(r, Ok(_) | Err(Error::A)) || flag);",
            "assert!(r.is_ok() || other.is_err());",
            "assert!(run(\"a\").is_ok() || run(\"b\").is_err());",
            "assert!(r.is_ok() || r.is_none());",
            "let known = matches!(r, Ok(_) | Err(Error::A));",
        ] {
            assert_eq!(in_test(body), [""; 0], "{body}");
        }
    }

    #[test]
    fn the_hit_is_the_assertion_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\n    let r = open();\n    assert!(matches!(\n        r,\n        Ok(_) | Err(Error::Busy)\n    ));\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(4, "t")]);
        assert!(touches(&found[0], Some(&[6].into())), "the pattern");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("either-outcome") && failed.contains("this input"), "{failed}");
        let allowed = src.replace("    assert!(", "    // test-lint: allow either-outcome another program can hold the file\n    assert!(");
        assert_ne!(src, allowed);
        assert_eq!(hits(&allowed).len(), 0);
    }
}
