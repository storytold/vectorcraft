//! The `unheld-answer` rule: a test turns `hold_answers` off and then asserts that the comparison of a
//! save is still pending.
//!
//! A save in place compares the document's file on a thread. `app.saves.hold_answers = true` keeps
//! an answer that comes while the next save or pick starts, until the next frame of the app or
//! `wait_for_checks` takes it. With `app.saves.hold_answers = false`, the thread can answer before
//! `io::save::checking(&app, uid)` is read, so `assert!(io::save::checking(&app, uid))` passes on some
//! runs and fails on others. The test has to hold the answer before the save or the pick that starts
//! the comparison, and read it before the next frame.
//!
//! The rule reads the block of the assignment from there to the next code that can set
//! `hold_answers`, or to the next `wait_for_checks` or `wait_for_answers`. It reports a `checking(…)` or a
//! `checks_pending(…)` after another call there, which can start the comparison, when an `assert!` or an
//! `assert_eq!` expects it to be true, itself or through a local.
//!
//! These are not reported:
//!
//! - A second save after one that was held, although the first save takes the hold.
//! - A read after a hold earlier in the block, whose save can still be pending.
//! - A read that has to be false (`assert!(!pending)`, `assert_eq!(pending, false)`), or that is compared
//!   with another read: no answer that comes early changes it.
//! - A read that the test only passes on, or compares in a way that the rule does not follow.
//! - A test that never sets `hold_answers`: the helper that made the app can have set it.

use super::command_params::after;
use super::flow::{Callable, Source, Span, binding, callables, path_start, receiver, source, unborrowed};
use super::{
    File, Hit, Rule, block_close, calls_at, contains, enclosing_open, in_regions, is_assignment, is_ident, let_pattern_end, matching, norm, skip_ws,
    split_args, statement_end, statement_start, words,
};

const HOLD: &[u8] = b"hold_answers";

/// The functions that tell whether a comparison is pending.
const READS: &[&str] = &["checking", "checks_pending"];

/// The functions that take the answers.
const WAITS: &[&[u8]] = &[b"wait_for_checks", b"wait_for_answers"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, HOLD) {
        return vec![];
    }
    let all = callables(m);
    // What `hold_answers` at `at` gets. `None` when the test only reads the field.
    let set = |at: usize| {
        let equals = skip_ws(m, at + HOLD.len());
        if is_assignment(m, equals) {
            return Some(norm(&m[equals + 1..statement_end(m, at).max(equals + 1)]));
        }
        // `hold_answers |= …`, `&mut app.saves.hold_answers`, or a `Saves { hold_answers: … }`.
        let other = [&b"|="[..], b"&=", b"^="].iter().any(|op| m[equals..].starts_with(op))
            || m[..receiver(m, at).0].trim_ascii_end().ends_with(b"&mut")
            || !m[..at].trim_ascii_end().ends_with(b".");
        other.then(|| "another value".to_owned())
    };
    let mut hits = vec![];
    for off in words(m, HOLD, 0, m.len()) {
        if !in_regions(&file.regions, off) || set(off).is_none_or(|value| value != "false") {
            continue;
        }
        // A save before can have taken a hold, and its comparison is still pending.
        let block = enclosing_open(m, off).unwrap_or(0);
        if words(m, HOLD, block, off).into_iter().filter_map(set).any(|value| value != "false") {
            continue;
        }
        let from = statement_end(m, off);
        let close = block_close(m, off);
        let next = words(m, HOLD, from, close).into_iter().find(|&at| set(at).is_some());
        let end = WAITS.iter().filter_map(|word| words(m, word, from, close).first().copied()).chain(next).min().unwrap_or(close);
        // Whether a call came before that can start a comparison.
        let mut started = false;
        for (at, name, method) in calls_at(m, from, end) {
            if method || !READS.contains(&name.as_str()) {
                started |= !name.ends_with('!');
                continue;
            }
            if !started {
                continue;
            }
            let Some(asserted) = has_to_be_pending(m, &all, at, name.len(), close) else { continue };
            let mut hit = file.hit(at, Rule::UnheldAnswer, file.test_at(at), format!("`{name}` is asserted with `hold_answers` off"));
            // A change that turns `hold_answers` off, moves the save or turns the assertion around does not
            // change the read.
            hit.gates.extend(file.lines.of(off)..=file.lines.of(asserted - 1));
            hits.push(hit);
        }
    }
    hits
}

/// Where the condition or the operands of an assertion end that expects the read whose name starts at `at`
/// to be true, itself or through its local, in the block that ends at `close`. The name has the length
/// `name`.
fn has_to_be_pending(m: &[u8], all: &[Callable], at: usize, name: usize, close: usize) -> Option<usize> {
    let expected = |value: Span| {
        let equal = || compared(m, value).filter(|&(other, _)| can_hold(m, all, other)).map(|(_, end)| end);
        asserted(m, value).map(|(_, end)| end).or_else(equal)
    };
    let read = (path_start(m, at), matching(m, skip_ws(m, at + name))? + 1);
    if let Some(end) = expected(read) {
        return Some(end);
    }
    let (local, start, end) = local(m, read)?;
    // Another `let` of the name can come between.
    let same = |own: usize| binding(m, all, &local, own).is_some_and(|(from, _)| from == start);
    let mut uses = words(m, local.as_bytes(), end, close).into_iter().filter(|&own| same(own));
    uses.find_map(|own| expected((own, own + local.len())))
}

/// The local that holds the value `read`, alone or as a part of a tuple, and where its `let` starts and
/// ends.
fn local(m: &[u8], read: Span) -> Option<(String, usize, usize)> {
    let start = skip_ws(m, statement_start(m, 0, read.0));
    if !m[start..].starts_with(b"let ") {
        return None;
    }
    let equals = let_pattern_end(m, start + "let".len());
    let end = statement_end(m, equals);
    let parts = |(from, to): Span| {
        let open = skip_ws(m, from);
        let whole = matching(m, open).filter(|&close| m[open] == b'(' && skip_ws(m, close + 1) >= to);
        whole.map_or(vec![(from, to)], |close| split_args(m, open + 1, close))
    };
    let (names, values) = (parts((start + "let".len(), equals)), parts((equals + 1, end)));
    let index = values.iter().position(|&value| is_whole(m, value, read)).filter(|_| names.len() == values.len())?;
    let pattern = norm(&m[names[index].0..names[index].1]);
    // `let pending: bool = …`
    let name = pattern.split(':').next()?.to_owned();
    (!name.is_empty() && name.bytes().all(is_ident)).then_some((name, start, end))
}

/// Whether `span` holds nothing but `inner`.
fn is_whole(m: &[u8], (from, to): Span, inner: Span) -> bool {
    skip_ws(m, from) == inner.0 && inner.1 <= to && m[inner.1..to].iter().all(u8::is_ascii_whitespace)
}

/// The `assert!` that fails when `value` is false, `assert!(value)` or `assert!(value && other)`, to the
/// end of its condition.
pub(super) fn asserted(m: &[u8], value: Span) -> Option<Span> {
    let open = enclosing_open(m, value.0)?;
    let start = m[..open].trim_ascii_end().strip_suffix(b"assert!")?.len();
    let args = split_args(m, open + 1, matching(m, open)?);
    let &(from, to) = args.first().filter(|arg| arg.0 <= value.0 && value.1 <= arg.1)?;
    // The parts of a condition that all have to be true.
    let before = m[from..value.0].trim_ascii_end();
    let after = m[value.1..to].trim_ascii_start();
    let all = !contains(&m[from..to], b"||") && (before.is_empty() || before.ends_with(b"&&")) && (after.is_empty() || after.starts_with(b"&&"));
    all.then(|| (start, unborrowed(m, (from, to)).1))
}

/// What an `assert_eq!` compares `value` with, and where its two operands end: `true` in
/// `assert_eq!(value, true)`, `saved` in `assert_eq!((asked, value), (1, saved))`.
fn compared(m: &[u8], value: Span) -> Option<(Span, usize)> {
    let open = enclosing_open(m, value.0).filter(|&open| m[open] == b'(')?;
    let close = matching(m, open)?;
    let args = split_args(m, open + 1, close);
    let index = args.iter().position(|&arg| is_whole(m, arg, value))?;
    if m[..open].trim_ascii_end().ends_with(b"assert_eq!") {
        let other = args.get(1usize.checked_sub(index)?)?;
        return Some((*other, unborrowed(m, args[1]).1));
    }
    // A part of one of the two tuples.
    let around = enclosing_open(m, open).filter(|&around| m[..around].trim_ascii_end().ends_with(b"assert_eq!"))?;
    let sides = split_args(m, around + 1, matching(m, around)?);
    let side = sides.iter().position(|&side| is_whole(m, side, (open, close + 1)))?;
    let other = skip_ws(m, sides.get(1usize.checked_sub(side)?)?.0);
    let parts = matching(m, other).filter(|_| m[other] == b'(').map(|end| split_args(m, other + 1, end))?;
    let other = parts.get(index).filter(|_| parts.len() == args.len())?;
    Some((*other, unborrowed(m, sides[1]).1))
}

/// Whether an assertion fails unless `value` is `None`: `assert!(value.is_none())`, `assert_eq!(value, None)` or
/// `assert!(matches!(value, None))`.
pub(super) fn needs_none(m: &[u8], value: Span) -> bool {
    let is = |(from, to): Span, text: &[u8]| m[from..to].trim_ascii() == text;
    let next = skip_ws(m, value.1);
    if m.get(next) == Some(&b'.') {
        let name = skip_ws(m, next + 1);
        return after(m, name).is_some_and(|end| is((name, end), b"is_none()") && asserted(m, (value.0, end)).is_some());
    }
    if compared(m, value).is_some_and(|(other, _)| is(other, b"None")) {
        return true;
    }
    let Some(open) = enclosing_open(m, value.0) else { return false };
    let (Some(head), Some(close)) = (m[..open].strip_suffix(b"matches!"), matching(m, open)) else { return false };
    matches!(split_args(m, open + 1, close)[..], [tested, pattern] if is_whole(m, tested, value) && is(pattern, b"None"))
        && asserted(m, (head.len(), close + 1)).is_some()
}

/// Whether the expression can be true: not `false`, not another read of the comparison, which is false
/// too when none runs, and not a local with one of these.
fn can_hold(m: &[u8], all: &[Callable], span: Span) -> bool {
    let holds = |(from, to): Span| norm(&m[from..to]) != "false" && READS.iter().all(|read| words(m, read.as_bytes(), from, to).is_empty());
    let (from, to) = unborrowed(m, span);
    let own = std::str::from_utf8(&m[from..to]).ok().filter(|own| !own.is_empty() && own.bytes().all(is_ident));
    let value = own.and_then(|own| source(m, all, own, from)).and_then(|source| if let Source::Let(value) = source { Some(value) } else { None });
    holds((from, to)) && value.is_none_or(holds)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unheld-answer").collect()
    }

    /// The hits in a test with the body `body`.
    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_comparison_that_has_to_be_pending_without_a_hold_is_reported() {
        for body in [
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(checks_pending(&app), \"it compares\");",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(asked && io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert_eq!(io::save::checking(&app, uid), true);",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending = io::save::checking(&app, uid);\nio::save::wait_for_checks(&mut app);\nassert!(pending, \"it compares\");",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending: bool = io::save::checking(&app, uid);\nassert_eq!(copies, pending);",
            "for copies in [false, true] {\napp.saves.hold_answers = false;\napp.run(\"file.saveCopy\", json!({})).unwrap();\nlet compares = io::save::checking(&app, uid);\nassert_eq!((asked, compares), (1, copies), \"{copies}\");\n}",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet (pending, early) = (io::save::checking(&app, uid), picker.written());\nassert!(pending && early.is_empty());",
            // A read of `hold_answers` changes nothing.
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(!app.saves.hold_answers);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert_eq!(app.saves.hold_answers, false);\nassert!(io::save::checking(&app, uid));",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_held_answer_and_a_read_that_has_to_be_false_are_not_reported() {
        for body in [
            // The test holds the answer.
            "app.saves.hold_answers = true;\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = copies;\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\napp.saves.hold_answers = true;\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(!app.saves.hold_answers);\napp.saves.hold_answers = true;\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nhold(&mut app.saves.hold_answers);\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\napp.saves.hold_answers |= true;\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\napp.saves = Saves { hold_answers: true, ..Saves::default() };\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "save(&mut app);\nassert!(io::save::checking(&app, uid));\napp.saves.hold_answers = false;",
            "if quick {\napp.saves.hold_answers = false;\n}\nassert!(io::save::checking(&app, uid));",
            // Nothing may be pending.
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(!io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending = io::save::checks_pending(&app);\nassert!(!pending, \"no comparison runs\");",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending = io::save::checking(&app, uid);\nassert_eq!((asked, pending), (1, false));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert_eq!(io::save::checking(&app, uid), false);",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending = io::save::checking(&app, uid);\nassert!(asked || pending);",
            "app.saves.hold_answers = false;\nsave(&mut app);\nio::save::wait_for_checks(&mut app);\nassert_eq!(io::save::checking(&app, uid), again);",
            // Another value, and another method of the name.
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending = io::save::checking(&app, uid);\nlog(pending);\nlet pending = asked(&app);\nassert!(pending);",
            "app.saves.hold_answers = false;\nsave(&mut app);\nassert!(asking.checking(app, uid));",
            "assert!(app.saves.hold_answers == false);\nsave(&mut app);\nassert!(io::save::checking(&app, uid));",
            "app.saves.hold_answers = false;\nsave(&mut app);\nlet pending = io::save::checking(&app, uid);\nlog(pending);\nlet (pending, n) = asked(&app);\nassert!(pending);",
            // The save took the hold.
            "app.saves.hold_answers = true;\nsave(&mut app);\napp.saves.hold_answers = false;\nlet uid = app.session.active().unwrap().uid;\nassert!(io::save::checking(&app, uid));",
            // A comparison with another read.
            "app.saves.hold_answers = false;\napp.run(\"file.new\", json!({})).unwrap();\nlet before = io::save::checking(&app, uid);\nzoom(&mut app);\nassert_eq!(io::save::checking(&app, uid), before);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_change_of_the_expected_value_counts() {
        let start = "#[test]\nfn t() {\napp.saves.hold_answers = false;\nsave(&mut app);\n";
        for (body, last) in [
            ("assert_eq!(\nio::save::checking(&app, uid),\ntrue,\n\"it compares\"\n);\n}\n", 7),
            ("let pending = io::save::checking(&app, uid);\nassert_eq!(\npending,\ntrue,\n\"it compares\"\n);\n}\n", 8),
            ("let pending = io::save::checking(&app, uid);\nassert_eq!(\n(asked, pending),\n(\n1,\ntrue\n),\n\"it compares\"\n);\n}\n", 11),
            ("assert!(\nio::save::checking(&app, uid)\n&& asked,\n\"it compares\"\n);\n}\n", 7),
        ] {
            let found = hits(&format!("{start}{body}"));
            assert_eq!(found.len(), 1, "{body}");
            for (line, touched) in [(2, false), (3, true), (last, true), (last + 1, false)] {
                assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line} of {body}");
            }
            let expects_none = body.replace("true", "false").replace("assert!(\n", "assert!(\n!");
            assert!(hits(&format!("{start}{expects_none}")).is_empty(), "{expects_none}");
        }
    }

    #[test]
    fn a_change_of_the_hold_counts_and_a_reason_exempts_the_read() {
        let src = "#[test]\nfn t() {\n    let mut app = app();\n    app.saves.hold_answers = false;\n    save(&mut app);\n    let pending = io::save::checking(&app, uid);\n    assert!(pending);\n}\n";
        let found = hits(src);
        let notes: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(notes, [(6, "t", "`checking` is asserted with `hold_answers` off")]);
        for (line, touched) in [(3, false), (4, true), (5, true), (6, true), (7, true), (8, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[unheld-answer]") && failed.contains("unheld-answer: set `hold_answers = true`"), "{failed}");
        let allowed = src.replace("    let pending", "    // test-lint: allow unheld-answer the watcher compares without a thread\n    let pending");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
        let shipped = src.replace("#[test]\n", "");
        assert!(lint_file("crates/x/src/run.rs", &shipped, &Ctx::default()).iter().all(|h| h.rule.id() != "unheld-answer"), "code that ships");
    }
}
