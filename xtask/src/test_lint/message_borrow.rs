//! The `message-borrow` rule: a failure message that borrows what the compared values still hold.
//!
//! `assert_eq!` keeps the temporary values of its operands until its message is written. In
//! `assert_eq!(lefts(&panel.app()), [10.0], "{}", panel.app().ui.status)` the first `app()` still holds
//! the `RefMut` when the second one asks for it, so a failing test panics with `RefCell already mutably
//! borrowed` and shows neither the values nor the message. With a `Mutex` the test hangs. `assert!`
//! drops the temporary values of its condition first.
//!
//! In test code, the rule reports `borrow_mut()`, `borrow()`, `write()`, `read()`, `lock()` and the
//! `app()` of a panel fixture in an operand of `assert_eq!` or `assert_ne!`, when the message has one on
//! the same value and at least one of the two is exclusive. It does not report a guard inside a closure
//! or a block of the operand, in an operand of `&&` or `||` or in the condition of an `if`, or one that a
//! function gets by value: those are gone by then. A guard that a helper takes for itself is not followed.

use super::flow::{Span, receiver};
use super::{File, Hit, MacroCall, Rule, calls_at, contains, enclosing_open, in_regions, is_ident, macro_calls, matching, norm, skip_ws, split_args};

/// The macros that match on their operands.
pub(super) const COMPARING: &[&str] = &["assert_eq", "assert_ne", "debug_assert_eq", "debug_assert_ne"];

/// The methods that take a guard, with whether it is exclusive.
pub(super) const GUARDS: &[(&str, bool)] =
    &[("app", true), ("borrow_mut", true), ("lock", true), ("write", true), ("borrow", false), ("read", false), ("app_mut", true)];

/// The fixture whose `app()` gives a shared borrow, which the message can take again.
const SHARED_APP: &[u8] = b"tests_color_wheel";

/// A guard that an expression takes.
pub(super) struct Guard {
    pub(super) at: usize,
    /// What it is taken from.
    pub(super) of: String,
    pub(super) exclusive: bool,
    pub(super) name: String,
    pub(super) span: Span,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !GUARDS.iter().any(|(name, _)| contains(m, format!(".{name}()").as_bytes())) {
        return vec![];
    }
    let shared_app = shared_app(file);
    let mut hits = vec![];
    let asserted = |a: &MacroCall| COMPARING.contains(&a.name.as_str()) && a.args.len() > 2 && in_regions(&file.regions, a.at);
    for a in macro_calls(m, 0, m.len()).into_iter().filter(asserted) {
        let taken: Vec<Guard> = a.args[2..].iter().flat_map(|&message| guards(m, message, shared_app)).collect();
        if taken.is_empty() {
            continue;
        }
        let held: Vec<Guard> =
            a.args[..2].iter().flat_map(|&operand| guards(m, operand, shared_app).into_iter().filter(move |g| lives_on(m, operand, g))).collect();
        let clash = |held: &Guard| taken.iter().find(|again| again.of == held.of && (again.exclusive || held.exclusive));
        let Some((held, again)) = held.into_iter().find_map(|held| clash(&held).map(|again| (held, again))) else { continue };
        let note = format!("the message takes `{}.{}()` while the compared `{}.{}()` is held", again.of, again.name, held.of, held.name);
        let mut hit = file.hit(a.at, Rule::MessageBorrow, file.test_at(a.at), note);
        hit.last = file.lines.of(again.at.max(held.at));
        hits.push(hit);
    }
    hits
}

/// Whether the `app()` of the file's fixture gives a shared borrow.
pub(super) fn shared_app(file: &File) -> bool {
    let m = &file.m;
    contains(file.path.as_bytes(), SHARED_APP) || contains(m, SHARED_APP) || contains(norm(m).as_bytes(), b"fnapp(&self)->Ref<")
}

/// The guards that the expression takes.
pub(super) fn guards(m: &[u8], (from, to): Span, shared_app: bool) -> Vec<Guard> {
    let calls = calls_at(m, from, to).into_iter().filter(|(_, _, method)| *method);
    calls
        .filter_map(|(at, name, _)| {
            let exclusive = GUARDS.iter().find(|(guard, _)| *guard == name)?.1 && !(shared_app && name == "app");
            let open = skip_ws(m, at + name.len());
            let close = matching(m, open).filter(|&close| skip_ws(m, open + 1) == close)?;
            let (start, end) = receiver(m, at);
            let of = norm(&m[start..end]);
            (!of.is_empty()).then_some(Guard { at, of, exclusive, name, span: (start, close + 1) })
        })
        .collect()
}

/// Where the expression that gives the guard ends: `lock().unwrap()` and `lock()?` are the guard too.
pub(super) fn guard_end(m: &[u8], guard: &Guard) -> usize {
    let mut end = guard.span.1;
    loop {
        let dot = skip_ws(m, end);
        if m.get(dot) == Some(&b'?') {
            end = dot + 1;
            continue;
        }
        if m.get(dot) != Some(&b'.') {
            return end;
        }
        let at = skip_ws(m, dot + 1);
        let after = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
        if !matches!(&m[at..after], b"unwrap" | b"expect" | b"unwrap_or_else") {
            return end;
        }
        let Some(close) = matching(m, skip_ws(m, after)) else { return end };
        end = close + 1;
    }
}

/// Whether the guard in the operand is still held when the assertion writes its message.
fn lives_on(m: &[u8], operand: Span, guard: &Guard) -> bool {
    let mut at = guard.span.0;
    let mut whole = matches!(m.get(skip_ws(m, guard_end(m, guard))), Some(b')' | b','));
    while let Some(open) = enclosing_open(m, at).filter(|&open| open >= operand.0) {
        let head = m[..open].trim_ascii_end();
        let call = m[open] == b'(' && head.last().is_some_and(|&c| is_ident(c) || c == b'>');
        // A function that gets the guard itself drops it.
        if whole && call && matches!(m[..at].trim_ascii_end().last(), Some(b'(' | b',')) {
            return false;
        }
        let Some(close) = matching(m, open) else { return false };
        let Some(&(from, to)) = split_args(m, open + 1, close).iter().find(|&&(from, to)| from <= at && at < to) else { return false };
        let part = m[from..at].trim_ascii_start();
        let part = part.strip_prefix(b"move").unwrap_or(part).trim_ascii_start();
        if m[open] == b'{' || head.ends_with(b"format!") || part.starts_with(b"|") || ends_early(m, (from, to), at) {
            return false;
        }
        (at, whole) = (open, false);
    }
    !ends_early(m, operand, at)
}

/// Whether the code at `at` is an operand of `&&` or `||` or in the condition of an `if`, which drop
/// their temporary values at once. Brackets inside the expression `span` are not searched.
fn ends_early(m: &[u8], (from, to): Span, at: usize) -> bool {
    let mut next = from;
    while next < to {
        let word = next == from || !is_ident(m[next - 1]);
        if word && next < at && m[next..].starts_with(b"if") && !m.get(next + 2).is_some_and(|&c| is_ident(c)) {
            return true;
        }
        let operator = m[next..to].starts_with(b"&&") || m[next..to].starts_with(b"||");
        if operator && m[from..next].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']' | b'}' | b'"' | b'\'')) {
            return true;
        }
        next = matching(m, next).filter(|&close| matches!(m[next], b'(' | b'[' | b'{') && close < to).unwrap_or(next) + 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "message-borrow").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_message_that_takes_a_guard_the_operands_hold_is_reported() {
        for body in [
            "assert_eq!(lefts(&panel.app()), [10.0], \"{}\", panel.app().ui.status);",
            "assert_eq!(panel.app().ui.status.contains(\"a\"), wanted, \"{}\", panel.app().ui.status);",
            "assert_eq!(\n    3,\n    log.lock().unwrap().len(),\n    \"{:?}\",\n    log.lock().unwrap()\n);",
            "assert_ne!(cell.borrow_mut().take(), None, \"{:?}\", cell.borrow());",
            "assert_eq!(cell.borrow().len(), 2, \"{:?}\", cell.borrow_mut().pop());",
            "assert_eq!(*state.write().unwrap(), 2, \"{}\", state.read().unwrap());",
            "assert_eq!((count(&p.app()), 1), (2, 1), \"{}\", status(&p.app()));",
            "assert_eq!(names(&panel.app(), a && b), wanted, \"{}\", panel.app().ui.status);",
            "assert_eq!(&&panel.app().ui.name, &&wanted, \"{}\", panel.app().ui.status);",
            "debug_assert_eq!(app.panels[0].app().len(), 2, \"{}\", app.panels[0].app().len());",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_guard_that_is_gone_or_shared_is_not_reported() {
        for body in [
            // `assert!` drops its condition's temporary values first.
            "assert!(panel.app().ui.status.contains(\"a\"), \"{}\", panel.app().ui.status);",
            "let left = lefts(&panel.app());\nassert_eq!(left, [10.0], \"{}\", panel.app().ui.status);",
            "assert_eq!(lefts(&panel), [10.0], \"{}\", panel.app().ui.status);",
            "assert_eq!(lefts(&panel.app()), [10.0], \"after a click\");",
            "assert_eq!(lefts(&one.app()), [10.0], \"{}\", two.app().ui.status);",
            "assert_eq!(cell.borrow().len(), 2, \"{:?}\", cell.borrow());",
            "assert_eq!(ids.iter().map(|id| left(&panel.app(), id)).sum::<f64>(), 1.0, \"{}\", panel.app().ui.status);",
            "assert_eq!({ log.lock().unwrap().len() }, 2, \"{:?}\", log.lock().unwrap());",
            "assert_eq!(count(log.lock().unwrap()), 2, \"{:?}\", log.lock().unwrap());",
            "assert_eq!(panel.app().ui.a && panel.app().ui.b, wanted, \"{}\", panel.app().ui.status);",
            "assert_eq!((has_key(&panel.app()) || other, 1), (true, 1), \"{}\", panel.app().ui.status);",
            "assert_eq!(if panel.app().ui.a { 1 } else { 2 }, 1, \"{}\", panel.app().ui.status);",
            "assert_eq!(format!(\"{}\", panel.app().name), \"a\", \"{}\", panel.app().ui.status);",
            "assert_eq!(file.read(&mut buf), 2, \"{}\", file.read(&mut buf));",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let same = "assert_eq!(hex(&p.app()), \"a\", \"{}\", p.app().ui.status);";
        let shared =
            format!("impl Kit {{\n    fn app(&self) -> Ref<'_, App> {{\n        self.app.borrow()\n    }}\n}}\n#[test]\nfn t() {{\n{same}\n}}\n");
        assert!(hits(&shared).is_empty(), "a fixture that lends its app");
        assert_eq!(hits(&shared.replace("Ref<", "RefMut<")).len(), 1);
    }

    #[test]
    fn the_hit_covers_the_message_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet p = panel();\nassert_eq!(\n    lefts(&p.app()),\n    [10.0],\n    \"{}\",\n    p.app().status\n);\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "the message takes `p.app()` while the compared `p.app()` is held")]);
        assert!(touches(&found[0], Some(&[8].into())), "the message");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("message-borrow") && failed.contains("local"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow message-borrow this `app` returns a copy\nassert_eq!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
