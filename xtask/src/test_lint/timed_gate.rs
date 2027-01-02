//! The `timed-gate` rule: a fake that holds a thread for the test, and fails it when the test is slow.
//!
//! A fake can hold the thread of the code under test until the test lets it go on:
//! `gate.recv_timeout(WAIT).expect("the test goes on")`. The limit runs while the test works on its
//! own thread. On a busy runner that work can take longer than the limit, and the fake then fails for
//! no fault of the code under test. `gate.recv()` has no limit and still ends when the test fails: the
//! test drops the sender, and `recv` returns an error. It does not end when the test's own thread
//! waits for the held one. A test of code that could do that lets the fake go on instead
//! (`let _ = gate.recv_timeout(WAIT);`) and asserts what it saw.
//!
//! The rule reads the `recv_timeout` calls in the methods of an `impl Trait for Fake` in test code. It
//! reports one whose value the method throws away and whose timeout fails the method: `unwrap()`,
//! `expect(…)`, `?`, also after a `map_err`, an `unwrap_or_else` that panics, and
//! `assert!(gate.recv_timeout(WAIT).is_ok())`.
//!
//! These are not reported:
//!
//! - A wait of the test itself or of its helpers for another thread, which needs a limit.
//! - A received value that the method uses, such as a reply that it passes on, or can use, as the value
//!   of a match arm, of a closure or of the method.
//! - A fake that goes on when the time runs out (`let _ = gate.recv_timeout(WAIT);`), so that a test of
//!   what must not wait for it ends, or that can go on: an `unwrap_or_else` with a `match` or an `if`.
//! - `Drop`, which runs on the thread of the test.

use super::flow::{Span, receiver};
use super::{File, Hit, Rule, block_close, calls_at, contains, enclosing_block, in_regions, is_ident, matching, norm, skip_ws, statement_end, words};

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"recv_timeout") {
        return vec![];
    }
    let waits = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && name == "recv_timeout");
    waits
        .filter(|&(at, ..)| in_regions(&file.regions, at) && reports(m, at))
        .map(|(at, ..)| {
            let (from, _) = receiver(m, at);
            let mut hit = file.hit(from, Rule::TimedGate, file.test_at(at), "a fake holds a thread for the test with a time limit".to_owned());
            hit.last = file.lines.of(statement_end(m, at).min(block_close(m, at)).min(m.len() - 1));
            hit
        })
        .collect()
}

/// Whether the rule reports the call at `at` when it is in test code.
pub(super) fn reports(m: &[u8], at: usize) -> bool {
    m[at..].starts_with(b"recv_timeout") && in_a_fake(m, at) && fails(m, at)
}

/// Whether the code at `at` is in an `impl Trait for Type`, other than one of `Drop`.
fn in_a_fake(m: &[u8], mut at: usize) -> bool {
    while let Some((open, from)) = enclosing_block(m, at) {
        // The `for` of a bound (`F: for<'a> Fn(&'a str)`) names no type.
        let target = |&end: &usize| m[skip_ws(m, end + "for".len())] != b'<';
        if let Some(start) = words(m, b"impl", from, open).into_iter().next()
            && words(m, b"fn", from, open).is_empty()
        {
            let of = words(m, b"for", start, open).into_iter().find(target);
            return of.is_some_and(|of| !matches!(m[start..of].trim_ascii_end().rsplit(|&c| !is_ident(c)).next(), Some(b"Drop")));
        }
        at = open;
    }
    false
}

/// Whether the statement of the `recv_timeout` at `at` throws the value away and fails when the time
/// runs out.
fn fails(m: &[u8], at: usize) -> bool {
    let (from, _) = receiver(m, at);
    let head = m[..from].trim_ascii_end();
    let Some((_, mut end)) = call(m, at) else { return false };
    let asserted = head.strip_suffix(b"(").is_some_and(|head| head.trim_ascii_end().ends_with(b"assert!"));
    if asserted {
        let checked = chained(m, end).filter(|(_, name)| name == b"is_ok").and_then(|(at, _)| call(m, at));
        return checked.is_some_and(|(_, end)| matches!(m.get(skip_ws(m, end)), Some(b')' | b',')));
    }
    // `let _ = gate.recv_timeout(WAIT).unwrap();`
    let thrown = norm(&head[head.iter().rposition(|c| b";{}".contains(c)).map_or(0, |j| j + 1)..]);
    if !["", "let_=", "let()="].contains(&thrown.as_str()) {
        return false;
    }
    loop {
        let next = skip_ws(m, end);
        if m.get(next) == Some(&b'?') {
            return is_thrown_away(m, at, next + 1);
        }
        let Some((method, name)) = chained(m, end) else { return false };
        let Some((arguments, after)) = call(m, method) else { return false };
        end = after;
        match name {
            b"map_err" => {}
            b"unwrap" | b"expect" => return is_thrown_away(m, at, end),
            b"unwrap_or_else" => {
                // `|e| match e { Timeout => (), Disconnected => panic!("…") }` can go on.
                let branches = [&b"match"[..], b"if"].iter().any(|word| !words(m, word, arguments.0, arguments.1).is_empty());
                return !branches && norm(&m[arguments.0..arguments.1]).contains("panic!(") && is_thrown_away(m, at, end);
            }
            _ => return false,
        }
    }
}

/// Whether nothing uses the value of the expression that has `at` in it and ends at `end`: a `;` comes
/// next, or it is the last expression of an `if` without an `else`, whose value is `()`.
fn is_thrown_away(m: &[u8], at: usize, end: usize) -> bool {
    let next = skip_ws(m, end);
    match m.get(next) {
        Some(b';') => true,
        Some(b'}') => {
            let conditional = |(open, from): (usize, usize)| {
                m[from..open].trim_ascii_start().strip_prefix(b"if").is_some_and(|rest| !rest.first().copied().is_some_and(is_ident))
            };
            enclosing_block(m, at).is_some_and(conditional) && !m[skip_ws(m, next + 1)..].starts_with(b"else")
        }
        _ => false,
    }
}

/// The method called on the value that ends at `end`, and where its name starts.
fn chained(m: &[u8], end: usize) -> Option<(usize, &[u8])> {
    let dot = skip_ws(m, end);
    let at = skip_ws(m, dot + 1);
    let len = m.get(at..).filter(|_| m[dot] == b'.')?.iter().take_while(|&&c| is_ident(c)).count();
    Some((at, &m[at..at + len]))
}

/// The arguments of the call whose name starts at `at`, and the end of the call.
fn call(m: &[u8], at: usize) -> Option<(Span, usize)> {
    let open = skip_ws(m, at + m[at..].iter().take_while(|&&c| is_ident(c)).count());
    let close = matching(m, open).filter(|_| m[open] == b'(')?;
    Some(((open + 1, close), close + 1))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits_in(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "timed-gate").collect()
    }

    fn hits(src: &str) -> Vec<super::Hit> {
        hits_in("crates/x/src/tests.rs", src)
    }

    /// The hits in a method with the body `body`, in the block that `head` opens.
    fn in_method(head: &str, body: &str) -> usize {
        hits(&format!("{head} {{\n    fn install(&self) -> Result<(), String> {{\n{body}\n        Ok(())\n    }}\n}}\n")).len()
    }

    #[test]
    fn a_fake_that_fails_when_the_test_is_slow_is_reported() {
        for body in [
            "self.gate.recv_timeout(WAIT).unwrap();",
            "self.gate.lock().unwrap().recv_timeout(Duration::from_secs(30)).expect(\"the test goes on\");",
            "if let Some((tell, wait)) = gate {\n    tell.send(()).unwrap();\n    wait.recv_timeout(WAIT).expect(\"the test goes on\");\n}",
            "if let Some(gate) = gate {\n    gate.recv_timeout(WAIT).unwrap()\n}",
            "if held {\n    self.gate.recv_timeout(WAIT)?\n}",
            "gate.recv_timeout(WAIT)?;",
            "gate.recv_timeout(WAIT).map_err(|e| e.to_string())?;",
            "gate.recv_timeout(WAIT).unwrap_or_else(|e| panic!(\"{e}\"));",
            "let _ = gate.recv_timeout(WAIT).unwrap();",
            "let () = gate.recv_timeout(WAIT).unwrap();",
            "assert!(gate.recv_timeout(WAIT).is_ok());",
            "assert!(gate.recv_timeout(WAIT).is_ok(), \"the test goes on\");",
            "gate\n    .recv_timeout(WAIT)\n    .unwrap();",
            "std::thread::spawn(move || {\n    gate.recv_timeout(WAIT).unwrap();\n});",
        ] {
            assert_eq!(in_method("impl Store for Fake", body), 1, "{body}");
        }
        let body = "gate.recv_timeout(WAIT).unwrap();";
        for head in ["impl<T: Send> a::Store<T> for Fake<T>", "#[cfg(unix)]\nimpl<F> Store for Fake<F>\nwhere\n    F: for<'a> Fn(&'a str),"] {
            assert_eq!(in_method(head, body), 1, "{head}");
        }
    }

    #[test]
    fn a_wait_of_the_test_and_a_fake_that_goes_on_are_not_reported() {
        for body in [
            "gate.recv().expect(\"the test goes on\");",
            "let _ = gate.recv_timeout(WAIT);",
            "gate.recv_timeout(WAIT).ok();",
            "gate.recv_timeout(WAIT).unwrap_or_else(|_| self.gave_up());",
            "gate.recv_timeout(WAIT).unwrap_or_else(|e| match e {\n    RecvTimeoutError::Timeout => (),\n    RecvTimeoutError::Disconnected => panic!(\"the test dropped the gate\"),\n});",
            "gate.recv_timeout(WAIT).unwrap_or_else(|e| if e != RecvTimeoutError::Timeout { panic!(\"{e}\") });",
            "assert!(gate.recv_timeout(WAIT).is_ok() || self.stopped());",
            // The value is used.
            "let reply = self.replies.recv_timeout(WAIT).unwrap();",
            "self.log(self.replies.recv_timeout(WAIT).unwrap());",
            "return self.replies.recv_timeout(WAIT).unwrap();",
            "let reply = if asked { self.replies.recv_timeout(WAIT).unwrap() } else { String::new() };",
            "if asked {\n    self.replies.recv_timeout(WAIT).unwrap()\n} else {\n    String::new()\n}",
            "let reply = {\n    self.replies.recv_timeout(WAIT).unwrap()\n};",
            "self.replies.recv_timeout(WAIT).unwrap().run();",
            "match self.go.recv_timeout(STEP) {\n    Ok(()) => return Ok(()),\n    Err(_) => {}\n}",
        ] {
            assert_eq!(in_method("impl Store for Fake", body), 0, "{body}");
        }
        let body = "self.started.recv_timeout(WAIT).expect(\"an install starts\");";
        for head in ["impl Gate", "impl<F> Gate<F>\nwhere\n    F: for<'a> Fn(&'a str),", "impl Drop for Gate", "mod waits"] {
            assert_eq!(in_method(head, body), 0, "{head}");
        }
        assert!(hits(&format!("#[test]\nfn t() {{\n    {body}\n}}\n")).is_empty(), "the test");
        let shipped = "impl Store for Disk {\n    fn install(&self) {\n        self.done.recv_timeout(WAIT).unwrap();\n    }\n}\n";
        assert!(hits_in("crates/x/src/disk.rs", shipped).is_empty(), "code that ships");
        assert_eq!(hits(shipped).len(), 1);
    }

    #[test]
    fn the_hit_covers_the_statement_and_takes_a_reason() {
        let src = "impl Store for Fake {\n    fn install(&self) {\n        self.start();\n        self.gate\n            .recv_timeout(WAIT)\n            .unwrap();\n    }\n}\n";
        let found = hits(src);
        let notes = found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>();
        assert_eq!(notes, [(4, "a fake holds a thread for the test with a time limit")]);
        for (line, touched) in [(3, false), (4, true), (6, true), (7, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let last = "impl Store for Fake {\n    fn install(&self) {\n        if held {\n            gate.recv_timeout(WAIT).unwrap()\n        }\n    }\n}\nfn other() {}\nconst N: u8 = 1;\n";
        assert_eq!(hits(last).iter().map(|h| (h.first, h.last)).collect::<Vec<_>>(), [(4, 5)], "no `;` ends the statement");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("timed-gate") && failed.contains("recv()"), "{failed}");
        let allowed = src.replace("        self.gate", "        // test-lint: allow timed-gate the test never waits\n        self.gate");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
