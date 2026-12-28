//! The `held-wait` rule: a test waits for all of the background work while its own gate holds a part of it.
//!
//! `let gate = store.gated();` makes the next font download wait for `gate.go_on()`.
//! `app.font_downloads.join()` waits for the font list and for the download. Between the two, the
//! test's thread waits for a thread that waits for the test. The test hangs, or it goes on when a time
//! limit in the gate runs out, and then checks a state in which nothing was held. When the download
//! starts in one of the frames before the wait, that happens only on some runs. The test has to wait for
//! the part that is not held (`join_list()`), or let the held part go first.
//!
//! [`GATES`] lists the gates of the tests, with what waits for the work that each one holds. The rule
//! reports such a wait after the `let` that takes the gate and before anything lets the work go on. It
//! reads the test from top to bottom: a call that opens the gate ends the hold in whichever branch it is,
//! and so does any use of the gate that is not a method call, such as `drop(gate)`,
//! `open_later(&gate)` or a `move` into another local, and its `clone()` or `take()`.
//!
//! These are not reported:
//!
//! - A wait in a function that the test calls. It can come before the held work starts, as in a helper
//!   that opens the dialog and waits for its font list.
//! - A wait in a closure, which can run on another thread or after the gate opens.
//! - `worker.join().unwrap()`, which waits for one thread, and a `join()` that is the value of a block or
//!   a `match` arm, which can do so.
//! - A wait after the block of the gate or its `drop`. The gate of a link stays shut then, and only
//!   `open()` ends that hold.
//!
//! The rule does not know when the held work starts, or which session or app does it. A wait before the
//! work starts returns at once, and it can come before the `let` instead. A wait of another session, which
//! has nothing held, takes an allow comment with that reason.

use super::flow::{Span, callables, holder, plain_let, receiver, unnamed};
use super::{File, Hit, Rule, block_close, calls_at, contains, in_regions, is_ident, matching, norm, skip_ws, words};

/// A gate that holds background work for a test.
struct Gate {
    /// What takes the gate, without spaces.
    taken: &'static str,
    /// The method that lets the work go on.
    opened: &'static str,
    /// The method or the function that waits for all of the work.
    wait: &'static str,
}

/// The gates of the tests. Each `wait` also waits for the work that the gate holds.
const GATES: &[Gate] = &[
    // `font_downloads::Runtime`: `join_list` waits for the font list only.
    Gate { taken: ".gated()", opened: "go_on", wait: "join" },
    // The loads of the plug-ins in a store.
    Gate { taken: "HeldLoad::new(", opened: "release", wait: "finish_plugin_loads" },
    // The look at the files of the links.
    Gate { taken: "Gate::close(", opened: "open", wait: "wait_link_scan" },
    // The bitmaps of placed documents. Dropping the gate opens it.
    Gate { taken: "shut_gate(", opened: "drop", wait: "settle" },
];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !GATES.iter().any(|gate| contains(m, gate.taken.as_bytes()) && contains(m, gate.wait.as_bytes())) {
        return vec![];
    }
    let mut hits = vec![];
    for at in words(m, b"let", 0, m.len()) {
        if !in_regions(&file.regions, at) {
            continue;
        }
        let Some((name, value)) = plain_let(m, at).filter(|(name, _)| name != "_") else { continue };
        let Some(gate) = GATES.iter().find(|gate| takes(m, value, gate)) else { continue };
        let held = (value.1, held_until(m, &name, (value.1, block_close(m, at)), gate));
        let waits = calls_at(m, held.0, held.1).into_iter().filter(|(call, called, _)| called == gate.wait && is_whole_wait(m, *call, gate));
        for (call, ..) in waits.filter(|&(call, ..)| runs_beside(m, at, call)) {
            let note = format!("`{}()` waits for the work that `{name}` still holds", gate.wait);
            let mut hit = file.hit(call, Rule::HeldWait, file.test_at(call), note);
            // An allow comment goes above the whole chain.
            hit.first = file.lines.of(receiver(m, call).0);
            // A change that moves `gate.go_on()` below the wait changes neither the wait nor the `let`.
            hit.gates.extend(file.lines.of(at)..=file.lines.of(held.1.min(m.len() - 1)));
            hits.push(hit);
        }
    }
    hits
}

/// Whether the value of a `let` is the gate itself, not something that has it, such as `Some(store.gated())`
/// or a block.
fn takes(m: &[u8], (from, to): Span, gate: &Gate) -> bool {
    let value = norm(&m[from..to]);
    let Some(at) = value.find(gate.taken) else { return false };
    let (value, path) = (value.as_bytes(), &value.as_bytes()[..at]);
    // `|| store.gated()` takes one later.
    let named = if gate.taken.starts_with('.') {
        receiver(value, at + 1).0 == 0
    } else {
        path.iter().all(|&c| is_ident(c) || c == b':') && !path.last().copied().is_some_and(is_ident)
    };
    let open = at + gate.taken.find('(').unwrap_or_default();
    named && matching(value, open) == Some(value.len() - 1)
}

/// Where the hold of the gate `name` ends in `span`: at the first use that opens it or gives it away, or
/// at the end of `span`.
fn held_until(m: &[u8], name: &str, (from, to): Span, gate: &Gate) -> usize {
    let ends = |&at: &usize| {
        let dot = skip_ws(m, at + name.len());
        let method = skip_ws(m, dot + 1);
        let len = m[method.min(to)..to].iter().take_while(|&&c| is_ident(c)).count();
        // `gate.wait_for_an_install()` keeps it shut, `gate.clone()` can open it elsewhere, and `app.gate`
        // is another value.
        let ending = [gate.opened.as_bytes(), b"clone", b"take"];
        let kept = m.get(dot) == Some(&b'.') && !ending.contains(&&m[method..method + len]);
        !kept && !m[..at].trim_ascii_end().ends_with(b".")
    };
    words(m, name.as_bytes(), from, to).into_iter().find(ends).unwrap_or(to)
}

/// Whether the call at `at` waits for all of the work. `join` is also the method of a thread's handle and
/// of a path: the one that waits for all of the threads returns nothing, so it is a statement, without
/// arguments. As the value of a block or a `match` arm, it can be the handle's.
fn is_whole_wait(m: &[u8], at: usize, gate: &Gate) -> bool {
    if gate.wait != "join" {
        return true;
    }
    let open = skip_ws(m, at + gate.wait.len());
    let Some(close) = matching(m, open) else { return false };
    let before = m[..receiver(m, at).0].trim_ascii_end();
    skip_ws(m, open + 1) == close && m.get(skip_ws(m, close + 1)) == Some(&b';') && matches!(before.last(), Some(b';' | b'{' | b'}' | b']'))
}

/// Whether the code at `call` runs in the function or the closure that has the `let` at `at`.
fn runs_beside(m: &[u8], at: usize, call: usize) -> bool {
    let all = callables(m);
    holder(&all, at) == holder(&all, call) && unnamed(m, &all, call).is_none_or(|(from, _)| from < at)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "held-wait").collect()
    }

    /// The hits in a test with the body `body`.
    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n    assert_eq!(done(), 1);\n}}\n")).len()
    }

    #[test]
    fn a_wait_for_the_work_that_a_gate_holds_is_reported() {
        for body in [
            "let gate = store.gated();\nask(&mut app);\nframe(&mut app);\napp.font_downloads.join();\nframe(&mut app);\ngate.wait_for_an_install();\ngate.go_on();",
            "let gate = store.gated();\nruntime.join();\ngate.go_on();",
            "let gate = store.gated();\npanel.app().font_downloads.join();\ngate.go_on();",
            "let gate = store.gated();\napps[0].font_downloads.join();\ngate.go_on();",
            "let gate = store.gated();\n#[cfg(unix)]\nruntime.join();\ngate.go_on();",
            "for ready in [false, true] {\n    let gate = store.gated();\n    if ready {\n        app\n            .font_downloads\n            .join();\n    }\n    gate.go_on();\n}",
            "let mut held = HeldLoad::new(path);\nwait_until(\"the load\", || held.entered());\ns.finish_plugin_loads();\nheld.release();",
            "let held = HeldLoad::new(path);\ns.finish_plugin_loads();",
            "let gate: Arc<Gate> = probe_gate::Gate::close(&stored);\ns.start_link_scan();\ns.wait_link_scan();\ngate.open();",
            "let gate = shut_gate();\nrender(&d, true);\nsettle();\ndrop(gate);",
            "let _gate = shut_gate();\nsettle();",
            "let gate = Gate::close(&stored);\nassert!(!gate.opened());\ns.wait_link_scan();\ngate.open();",
            "let run = || {\n    let gate = store.gated();\n    app.font_downloads.join();\n    gate.go_on();\n};\nrun();",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_wait_once_the_work_goes_on_is_not_reported() {
        for body in [
            "let gate = store.gated();\napp.font_downloads.join_list();\ngate.go_on();\napp.font_downloads.join();",
            "app.font_downloads.join();\nlet gate = store.gated();\ngate.go_on();",
            "{\n    let gate = store.gated();\n    ask(&mut app);\n}\napp.font_downloads.join();",
            "let held = HeldLoad::new(path);\nheld.release();\ns.finish_plugin_loads();",
            "let gate = Gate::close(&stored);\nassert_eq!(gate.entered(LIMIT), None);\ngate.open();\ns.wait_link_scan();",
            "let gate = shut_gate();\ndrop(gate);\nsettle();",
            // Something else opens it.
            "let gate = store.gated();\nopen_later(&gate);\napp.font_downloads.join();",
            "let gate = store.gated();\nstd::thread::spawn(move || gate.go_on());\napp.font_downloads.join();",
            "let gate = Gate::close(&stored);\nlet other = gate.clone();\nstd::thread::spawn(move || other.open());\ns.wait_link_scan();",
            "let _ = shut_gate();\nsettle();",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn other_waits_and_other_gates_are_not_reported() {
        for body in [
            // One thread, and a path.
            "let gate = store.gated();\nother.join().unwrap();\ngate.go_on();",
            "let gate = store.gated();\nassert!(other.join().is_ok());\ngate.go_on();",
            "let gate = store.gated();\nlet path = dir.join(\"a\");\ngate.go_on();",
            // Another thread waits.
            "let gate = store.gated();\nlet t = std::thread::spawn(move || {\n    runtime.join();\n});\ngate.go_on();\nt.join().unwrap();",
            "let gate = store.gated();\nlet wait = || {\n    runtime.join();\n};\ngate.go_on();\nwait();",
            // The wait for other work.
            "let gate = store.gated();\ns.finish_plugin_loads();\ngate.go_on();",
            "let gate = FloodGate::close(&stored);\ns.wait_link_scan();\ngate.open();",
            // The local is not the gate.
            "let gate = Some(store.gated());\ngate.as_ref().unwrap().go_on();\napp.font_downloads.join();",
            "let hold = || store.gated();\nruntime.join();\nhold().go_on();",
            "let rig = Rig::new(shut_gate());\nrig.open();\nsettle();",
            // The block opened its gate before it ended.
            "let shown = {\n    let gate = shut_gate();\n    render(&d)\n};\nsettle();",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        // A helper can wait before the held work starts.
        let helper = "fn listed(app: &mut App) {\n    app.font_downloads.join();\n}\n#[test]\nfn t() {\n    let gate = store.gated();\n    listed(&mut app);\n    gate.go_on();\n    assert_eq!(done(), 1);\n}\n";
        assert!(hits(helper).is_empty());
        let shipped = "fn run() {\n    let gate = store.gated();\n    runtime.join();\n    gate.go_on();\n}\n";
        assert!(lint_file("crates/x/src/run.rs", shipped, &Ctx::default()).is_empty(), "code that ships");
        assert_eq!(hits(shipped).len(), 1);
    }

    #[test]
    fn a_change_of_the_gate_counts_and_a_reason_exempts_the_wait() {
        let src = "#[test]\nfn t() {\n    let gate = store.gated();\n    ask(&mut app);\n    app.font_downloads.join();\n    gate.go_on();\n    assert_eq!(done(), 1);\n}\n";
        let found = hits(src);
        let notes: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(notes, [(5, "t", "`join()` waits for the work that `gate` still holds")]);
        for (line, touched) in [(2, false), (3, true), (4, true), (5, true), (6, true), (7, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[held-wait]") && failed.contains("held-wait: let the held work go on"), "{failed}");
        let allowed = src.replace("    app.font", "    // test-lint: allow held-wait nothing was asked for yet\n    app.font");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
        let split = allowed.replace("app.font_downloads.join()", "app\n        .font_downloads\n        .join()");
        assert_ne!(allowed, split);
        assert!(hits(&split).is_empty(), "the comment is above the chain");
    }
}
