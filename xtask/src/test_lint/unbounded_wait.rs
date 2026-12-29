//! The `unbounded-wait` rule: a loop in test code that waits for another thread and never gives up.
//!
//! `while written(&file).len() < 2 { std::thread::yield_now(); }` ends when the other thread has
//! written. When it never does, the test hangs until nextest ends it after 30 minutes
//! (`.config/nextest.toml`), and the log does not say what it waited for. `cargo test` does not end it.
//! `vectorcraft_testkit::wait_until` makes the same wait, and fails with the text it is given when the
//! wait takes too long.
//!
//! The rule reports a `while` or `loop` that calls `yield_now`, `sleep` or `spin_loop` when nothing in
//! it bounds the wait. These bound it:
//!
//! - a reading of a clock (`Instant::now()`, `elapsed()`) that is compared, in the loop or in a
//!   function of the file that the loop calls;
//! - a wait that fails when its time runs out (`recv_timeout(LIMIT).unwrap()`). A loop that starts it
//!   again has no limit;
//! - a count of the passes (`tries += 1` in each pass) that the loop compares with something. A count
//!   of what has arrived is no limit.
//!
//! Two loops are left out. One runs on a thread that the test starts (`spawn(|| …)`): the test
//! itself decides how long it waits for that thread. The other is a gate, a helper or a fake that
//! holds a thread until the test sets a flag (`while !go.load(…)`). A loop that waits for a flag in
//! the test's own body, or in a function that the test calls as a statement, is reported.

use std::cell::LazyCell;

use super::flow::{Callable, Span, callables, called};
use super::{
    File, Hit, Rule, calls_at, closure_spawn, contains, enclosing_block, in_regions, is_ident, matching, norm, skip_ws, statement_end, strip_label,
    words,
};

/// The calls that let another thread run for a moment.
const PAUSES: &[&str] = &["yield_now", "sleep", "spin_loop"];

/// A `while` or `loop` around a pause.
struct WaitLoop {
    /// The loop's first token, and the brace that opens its body.
    start: usize,
    open: usize,
    /// It is in a closure.
    in_closure: bool,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if file.regions.is_empty() || !PAUSES.iter().any(|pause| contains(m, pause.as_bytes())) {
        return vec![];
    }
    let all = LazyCell::new(|| callables(m));
    let mut seen = vec![];
    let mut hits = vec![];
    for (at, name, _) in calls_at(m, 0, m.len()) {
        if !PAUSES.contains(&name.as_str()) || !in_regions(&file.regions, at) {
            continue;
        }
        let Some(WaitLoop { start, open, in_closure }) = wait_loop(m, at) else { continue };
        if seen.contains(&start) {
            continue;
        }
        seen.push(start);
        let test = file.test_at(at);
        let close = matching(m, open).unwrap_or(m.len());
        let flag = is_flag(&m[start..open]);
        let waits = if flag && test.is_empty() { tests_wait(file, &all, at) } else { vec![] };
        let gate = flag && (in_closure || test.is_empty() && waits.is_empty());
        let span = (start, close);
        let callees = callees(file, &all, span);
        let limited = |span| reads_clock(m, span);
        if gate || limited(span) || callees.iter().any(|&body| limited(body)) || fails_in_time(m, span) || counts_passes(m, span, open) {
            continue;
        }
        let mut hit = file.hit(start, Rule::UnboundedWait, test, format!("waits with `{name}` and no time limit"));
        hit.last = file.lines.of(close);
        hit.gates.extend(waits.iter().map(|&call| file.lines.of(call)));
        hit.gates.extend(callees.iter().flat_map(|&(from, to)| file.lines.of(from)..=file.lines.of(to)));
        hits.push(hit);
    }
    hits
}

/// The innermost `while` or `loop` around the pause at `at`, in the function or the closure that
/// pauses. A `for` loop ends by itself. `None` for a loop on a thread that the test starts.
fn wait_loop(m: &[u8], at: usize) -> Option<WaitLoop> {
    let mut found: Option<WaitLoop> = None;
    let mut at = at;
    while let Some((open, from)) = enclosing_block(m, at) {
        at = open;
        let head = m[from..open].trim_ascii();
        if !words(head, b"fn", 0, head.len()).is_empty() {
            break;
        }
        if closure_spawn(m, from, open).is_some() {
            return None;
        }
        let closure = is_closure(m, from, open);
        if let Some(found) = &mut found {
            // `spawn({ let go = go.clone(); move || … })`.
            if found.in_closure && norm(head).ends_with("spawn(") {
                return None;
            }
            found.in_closure |= closure;
            continue;
        }
        let labeled = strip_label(head);
        let starts = |word: &[u8]| labeled.starts_with(word) && !labeled.get(word.len()).copied().is_some_and(is_ident);
        // A `loop` can be the value of a `let` or of a closure, so it ends the head.
        let ends_loop = words(head, b"loop", 0, head.len()).last().is_some_and(|at| at + "loop".len() == head.len());
        if closure {
            return None;
        }
        if starts(b"while") || ends_loop {
            found = Some(WaitLoop { start: skip_ws(m, from), open, in_closure: false });
        }
    }
    found
}

/// Whether the head of a `while` asks for a flag and nothing else: `while !self.go.load(SeqCst)`.
fn is_flag(head: &[u8]) -> bool {
    let head = norm(strip_label(head.trim_ascii()));
    let Some(condition) = head.strip_prefix("while") else { return false };
    let Some((flag, ordering)) = condition.trim_start_matches('!').split_once(".load(") else { return false };
    flag.bytes().all(|c| is_ident(c) || matches!(c, b'.' | b':')) && ordering.strip_suffix(')').is_some_and(|o| !o.contains(')'))
}

/// Whether the block at `open`, whose statement starts at `from`, is the body of a closure that
/// another thread may run. The body of `thread::scope(|scope| { … })` runs on the test's thread, and
/// so does a closure that the test calls by its name as a statement.
fn is_closure(m: &[u8], from: usize, open: usize) -> bool {
    let head = norm(&m[from..open]);
    let params = head.rsplit_once("|->").map_or(head.as_str(), |(params, result)| if result.contains('|') { head.as_str() } else { params });
    if !params.ends_with('|') && params.len() == head.len() || head.contains("::scope(|") {
        return false;
    }
    let bound = m[from..open].trim_ascii_start().strip_prefix(b"let ").map(|rest| &rest[..rest.iter().take_while(|&&c| is_ident(c)).count()]);
    let end = enclosing_block(m, from).and_then(|(block, _)| matching(m, block)).unwrap_or(m.len());
    !bound.is_some_and(|name| {
        !name.is_empty() && calls_at(m, open, end).into_iter().any(|(at, call, method)| !method && call.as_bytes() == name && is_statement(m, at))
    })
}

/// Whether a statement starts at `at`.
fn is_statement(m: &[u8], at: usize) -> bool {
    matches!(m[..at].trim_ascii_end().last(), Some(b';' | b'{' | b'}'))
}

/// Each place where a test calls the function that holds `at` as a statement of its own, on its own
/// thread.
fn tests_wait(file: &File, all: &[Callable], at: usize) -> Vec<usize> {
    let m = &file.m;
    let around = (0..all.len()).filter(|&i| all[i].scope.is_none() && (all[i].body.0..all[i].body.1).contains(&at));
    let Some(helper) = around.max_by_key(|&i| all[i].body.0) else { return vec![] };
    let runs_it = |name: &str, call: usize| name == all[helper].name && called(file, all, name, call).contains(&helper);
    let calls = calls_at(m, 0, m.len()).into_iter().filter(|(call, name, method)| {
        !method && is_statement(m, *call) && !file.test_at(*call).is_empty() && !in_a_closure(m, *call) && runs_it(name, *call)
    });
    calls.map(|(call, ..)| call).collect()
}

/// Whether a closure that another thread may run holds `at`.
fn in_a_closure(m: &[u8], mut at: usize) -> bool {
    while let Some((open, from)) = enclosing_block(m, at) {
        let head = m[from..open].trim_ascii();
        if is_closure(m, from, open) {
            return true;
        }
        if !words(head, b"fn", 0, head.len()).is_empty() {
            return false;
        }
        at = open;
    }
    false
}

/// Whether the code in `span` reads a clock and compares the reading.
fn reads_clock(m: &[u8], (from, to): Span) -> bool {
    let readings = calls_at(m, from, to).into_iter().filter(|(_, name, _)| matches!(name.as_str(), "now" | "elapsed"));
    readings.map(|(at, ..)| at).any(|at| {
        let ends = |c: &u8| matches!(c, b';' | b'{' | b'}');
        let start = m[from..at].iter().rposition(ends).map_or(from, |j| from + j + 1);
        let end = m[at..to].iter().position(ends).map_or(to, |j| at + j);
        let limit = is_compared(m, at, (start, end));
        let bound = m[start..end].trim_ascii_start().strip_prefix(b"let ").map(|rest| {
            let len = rest.iter().take_while(|&&c| is_ident(c)).count();
            &rest[..len]
        });
        limit || bound.is_some_and(|name| !name.is_empty() && compared(m, name, (end, to)))
    })
}

/// Whether the reading of a clock at `at`, in the statement `span`, is an operand of a comparison or
/// the argument of `checked_duration_since`. In `ready < 2 && !poll(Instant::now())` it is neither.
fn is_compared(m: &[u8], at: usize, (from, to): Span) -> bool {
    // The brackets that hold the reading, and the operand of `&&` or `||` in them.
    let mut depth = 0usize;
    let start = (from..at).rev().find(|&j| match m[j] {
        b')' | b']' => {
            depth += 1;
            false
        }
        b'(' | b'[' if depth > 0 => {
            depth -= 1;
            false
        }
        b'(' | b'[' => true,
        _ => depth == 0 && matches!(m[j], b'&' | b'|' | b','),
    });
    let mut end = at;
    while end < to && !matches!(m[end], b')' | b']' | b'&' | b'|' | b',') {
        end = if matches!(m[end], b'(' | b'[') { matching(m, end).map_or(to, |close| close + 1) } else { end + 1 };
    }
    let operand = &m[start.map_or(from, |j| j + 1)..end.min(to)];
    if [&b" < "[..], b" > ", b" <= ", b" >= "].iter().any(|op| contains(operand, op)) {
        return true;
    }
    let Some(open) = start.filter(|&j| m[j] == b'(') else { return false };
    let callee = m[from..open].trim_ascii_end();
    // `(Instant::now() - start) > LIMIT` compares the value of the brackets.
    callee.ends_with(b"checked_duration_since") || !callee.last().is_some_and(|&c| is_ident(c) || c == b'!') && is_compared(m, open, (from, to))
}

/// Whether the code in `span` compares the variable `name`.
fn compared(m: &[u8], name: &[u8], (from, to): Span) -> bool {
    words(m, name, from, to).into_iter().any(|at| {
        let (before, after) = (m[from..at].trim_ascii_end(), m[at + name.len()..to].trim_ascii_start());
        let arrow = before.ends_with(b"=>") || before.ends_with(b"->");
        let left = !arrow && [&b"<"[..], b">", b"<=", b">=", b"==", b"!="].iter().any(|op| before.ends_with(op));
        left || [&b"<"[..], b">", b"==", b"!="].iter().any(|op| after.starts_with(op))
    })
}

/// The bodies of the functions of the file that the code in `span` calls.
fn callees(file: &File, all: &[Callable], (from, to): Span) -> Vec<Span> {
    let calls = calls_at(&file.m, from, to).into_iter().filter(|(_, _, method)| !method);
    calls.flat_map(|(at, name, _)| called(file, all, &name, at)).map(|callee| all[callee].body).collect()
}

/// Whether the code in `span` waits with a time limit and panics when the time runs out.
/// `Condvar::wait_timeout` returns no error then.
fn fails_in_time(m: &[u8], (from, to): Span) -> bool {
    let timed = calls_at(m, from, to).into_iter().filter(|(_, name, _)| name == "recv_timeout");
    timed.filter_map(|(at, name, _)| matching(m, skip_ws(m, at + name.len()))).any(|close| {
        let after = norm(&m[close + 1..statement_end(m, close + 1).min(to)]);
        after.starts_with(".unwrap()") || after.starts_with(".expect(")
    })
}

/// Whether every pass of the loop in `span`, whose body opens at `open`, adds a number to a count or
/// takes one from it, and the loop compares the count. `got += drain()`, and `got += 1` in an inner
/// block, count what has arrived.
fn counts_passes(m: &[u8], (from, to): Span, open: usize) -> bool {
    (open..to.saturating_sub(1)).filter(|&at| matches!(&m[at..at + 2], b"+=" | b"-=")).any(|at| {
        let head = m[open..at].trim_ascii_end();
        let name = head.iter().rev().take_while(|&&c| is_ident(c)).count();
        let step = m[at + 2..to].trim_ascii_start();
        let digits = step.iter().take_while(|&&c| is_ident(c)).count();
        let number = step.first().is_some_and(u8::is_ascii_digit) && step[digits..].trim_ascii_start().starts_with(b";");
        let each_pass = enclosing_block(m, at).is_some_and(|(block, _)| block == open);
        number && each_pass && name > 0 && compared(m, &head[head.len() - name..], (from, to))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unbounded-wait").collect()
    }

    /// The hits in a test with the body `body`, beside the functions `helpers`.
    fn in_test(helpers: &str, body: &str) -> usize {
        hits(&format!("{helpers}\n#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_wait_without_a_limit_is_reported() {
        for body in [
            "while written(&file).len() < 2 {\n    std::thread::yield_now();\n}",
            "while queued(&app) {\n    poll(&mut app);\n    thread::sleep(STEP);\n}",
            "'wait: while job.busy() {\n    std::hint::spin_loop();\n}",
            "while let Err(TryRecvError::Empty) = reply.try_recv() {\n    std::thread::yield_now();\n}",
            "loop {\n    match reply.try_recv() {\n        Ok(r) => break r,\n        Err(_) => std::thread::yield_now(),\n    }\n}",
            "let r = loop {\n    if let Ok(r) = reply.try_recv() {\n        break r;\n    }\n    std::thread::yield_now();\n};",
            // The other thread gives this one up, which is no limit of time.
            "while !held.entered() && !held.gave_up() {\n    std::thread::yield_now();\n}",
            // The outer loop ends by itself, the inner one does not.
            "for _ in 0..20 {\n    while busy() {\n        std::thread::yield_now();\n    }\n}",
            "let settle = |app: &mut App| {\n    while busy() {\n        std::thread::yield_now();\n    }\n};\nsettle(&mut app);",
            // Flags that the test itself waits for.
            "while !started.load(SeqCst) {\n    std::thread::yield_now();\n}",
            "while workers.load(SeqCst) > 1 {\n    std::thread::yield_now();\n}",
            // Each pass has a limit, and the loop starts another.
            "loop {\n    if done.recv_timeout(LIMIT).is_ok() {\n        break;\n    }\n    std::thread::yield_now();\n}",
            // Nothing compares the count.
            "while busy() {\n    polled += poll(&mut app);\n    std::thread::yield_now();\n}",
            // Counts of what has arrived.
            "while got < 2 {\n    got += rx.try_iter().count();\n    std::thread::yield_now();\n}",
            "while got < 2 {\n    if rx.try_recv().is_ok() {\n        got += 1;\n    }\n    std::thread::yield_now();\n}",
            // Nothing compares the time.
            "while queued(&app) {\n    poll(&mut app, Instant::now());\n    std::thread::yield_now();\n}",
            "while got.len() < 2 && !poll(&mut app, Instant::now()) {\n    std::thread::yield_now();\n}",
            "while busy() {\n    for _ in 0..10 {\n        std::thread::yield_now();\n    }\n}",
            // `wait_timeout` returns no error when the time runs out.
            "while !*ready {\n    ready = cv.wait_timeout(ready, STEP).unwrap().0;\n    std::thread::yield_now();\n}",
            // The test's own thread runs these.
            "std::thread::scope(|scope| {\n    scope.spawn(|| work(&started));\n    while !started.load(SeqCst) {\n        std::thread::yield_now();\n    }\n});",
            "let wait = || {\n    while !go.load(SeqCst) {\n        std::thread::yield_now();\n    }\n};\nwait();",
        ] {
            assert_eq!(in_test("", body), 1, "{body}");
        }
        let helper = "fn finish_runs(app: &mut App) {\n    while !app.runs.is_empty() {\n        poll(app);\n        yield_now();\n    }\n}";
        assert_eq!(in_test(helper, "finish_runs(&mut app);"), 1);
    }

    #[test]
    fn a_wait_with_a_limit_is_not_reported() {
        for body in [
            "while busy() {\n    if Instant::now() > until {\n        panic!(\"still busy\");\n    }\n    std::thread::yield_now();\n}",
            "while busy() && start.elapsed() < LIMIT {\n    std::thread::yield_now();\n}",
            "while busy() {\n    assert!((Instant::now() - start) < LIMIT, \"still busy\");\n    std::thread::yield_now();\n}",
            "while busy() {\n    let now = Instant::now();\n    assert!(now < until);\n    std::thread::yield_now();\n}",
            "while busy() {\n    let left = until.checked_duration_since(Instant::now()).unwrap();\n    show(left);\n    std::thread::yield_now();\n}",
            "let mut tries = 0;\nwhile busy() {\n    tries += 1;\n    assert!(tries < 1000);\n    std::thread::yield_now();\n}",
            "let mut left = 1000;\nwhile busy() {\n    left -= 1;\n    if 0 == left {\n        panic!();\n    }\n    std::thread::yield_now();\n}",
            "while !ended() {\n    show(steps.recv_timeout(LIMIT).unwrap());\n    std::thread::yield_now();\n}",
            "for _ in 0..100 {\n    if !busy() {\n        break;\n    }\n    std::thread::yield_now();\n}",
            // Progress on this thread.
            "while s.tool_waiting() {\n    s.tool_poll();\n}",
            "std::thread::yield_now();",
        ] {
            assert_eq!(in_test("", body), 0, "{body}");
        }
        let body = "while busy() {\n    check(until);\n    std::thread::yield_now();\n}";
        assert_eq!(in_test("fn check(until: Instant) {\n    if Instant::now() > until {\n        panic!();\n    }\n}", body), 0);
        assert_eq!(in_test("fn check(until: Instant) {\n    show(until);\n}", body), 1, "the function that the loop calls has no limit");
    }

    #[test]
    fn a_held_thread_is_not_a_wait_of_the_test() {
        for body in [
            "let t = std::thread::spawn(move || {\n    while !gone() {\n        std::thread::yield_now();\n    }\n});",
            "let t = scope.spawn(|| loop {\n    if gone() {\n        break;\n    }\n    std::thread::yield_now();\n});",
            "let t = thread::spawn({\n    let stop = stop.clone();\n    move || {\n        while !stop.is_cancelled() {\n            thread::yield_now();\n        }\n    }\n});",
            // A fake that the test holds.
            "let write = move |_: &str| {\n    while !go.load(SeqCst) {\n        std::thread::yield_now();\n    }\n};",
            "let write = move |_: &str| -> bool {\n    while !go.load(SeqCst) {\n        std::thread::yield_now();\n    }\n    true\n};",
        ] {
            assert_eq!(in_test("", body), 0, "{body}");
        }
        let gate = "impl Gate {\n    fn wait(&self) {\n        while !self.0.load(Ordering::SeqCst) {\n            thread::sleep(STEP);\n        }\n    }\n}";
        assert_eq!(in_test(gate, "gate.wait();"), 0);
        let flag = "fn held(go: &AtomicBool) {\n    while !go.load(SeqCst) {\n        std::thread::yield_now();\n    }\n}";
        assert_eq!(in_test(flag, "run(|| held(&go));\nrun(|| {\n    held(&go);\n});"), 0);
        assert_eq!(in_test(flag, "start();\nheld(&go);"), 1, "the test itself waits");
        let count = gate.replace("!self.0.load(Ordering::SeqCst)", "self.0.load(Ordering::SeqCst) < 2");
        assert_eq!(in_test(&count, "gate.wait();"), 1, "a count of others is not a gate");
        let shipped = "fn drain() {\n    while busy() {\n        std::thread::yield_now();\n    }\n}\n";
        assert!(lint_file("crates/x/src/lib.rs", shipped, &Ctx::default()).iter().all(|h| h.rule.id() != "unbounded-wait"));
    }

    #[test]
    fn the_hit_covers_the_loop_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nstart();\nwhile busy() {\n    std::thread::yield_now();\n}\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(4, "waits with `yield_now` and no time limit")]);
        assert!(touches(&found[0], Some(&[5].into())), "the pause");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let helper = "fn held(go: &AtomicBool) {\n    while !go.load(SeqCst) {\n        std::thread::yield_now();\n    }\n}\n#[test]\nfn t() {\n    held(&go);\n}\n";
        let called = hits(helper);
        assert!(called.len() == 1 && touches(&called[0], Some(&[8].into())), "the test's call");
        let again = hits(&format!("{helper}#[test]\nfn u() {{\n    held(&go);\n}}\n"));
        assert!(again.len() == 1 && [8, 12].iter().all(|&line| touches(&again[0], Some(&[line].into()))), "each test's call");
        let other = "mod other {\n    fn held(n: usize) {\n        check(n);\n    }\n    #[test]\n    fn v() {\n        held(1);\n    }\n}\n";
        let beside = hits(&format!("{helper}{other}"));
        assert!(beside.len() == 1 && touches(&beside[0], Some(&[8].into())), "the call of the function that waits");
        assert!(!touches(&beside[0], Some(&[16].into())), "a call of another function with the name");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unbounded-wait") && failed.contains("wait_until"), "{failed}");
        let allowed = src.replace("while busy", "// test-lint: allow unbounded-wait the job ends within its budget\nwhile busy");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
