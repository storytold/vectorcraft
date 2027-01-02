//! The `idle-frame` rule: a test that expects the app to ask for no more frames while the scan of the
//! system's fonts can still run.
//!
//! The first scan of the installed fonts runs on another thread and asks for a frame when it ends. A
//! test that draws a frame of the app and compares its `repaint_delay` with `Duration::MAX` fails when
//! the scan ends during that frame.
//!
//! The rule reports a comparison of a repaint delay with `Duration::MAX` (`==`, or an operand of
//! `assert_eq!`) in a test that draws the app with `tick` or `app_frame`, itself or through functions of
//! its file. The delay is an expression that reads `repaint_delay` or calls a function of the file that
//! does, or a local that holds one. These are not reported:
//!
//! - A comparison after a wait for the fonts. The wait is a call of `wait_for_installed`, a read of the
//!   list of families, a function of the file that does one of these, or a function of another file with
//!   `settle` or `steady` in its name. It has to come before the frame that gives the delay, also where
//!   a function draws more frames after that one, or waits after it has called its closure.
//!   A wait inside an `if` still counts.
//! - A comparison that only ends a loop or picks a branch: in the condition of an `if` or a `while`, or
//!   in a closure of `any`, `all`, `find` or `position`.

use std::collections::{HashMap, HashSet};

use super::document_date::{Code, Source, Span};
use super::flow::{arguments, receiver};
use super::reach::param_spans;
use super::shared_process::declares_in;
use super::thread_spawn::ends_with_word;
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, is_assignment, is_ident, let_binding, macro_calls, matching, norm, norm_words, skip_ws,
    statement_end, statement_start, words,
};

/// The calls that return when the fonts are listed.
const WAITS: [&str; 4] = ["wait_for_installed", "family_list", "families", "listed_families"];

/// The calls whose closure asks about each of several frames.
const SEARCHES: [&str; 4] = ["any", "all", "find", "position"];

/// How many locals a delay is followed through, and how many functions.
const STEPS: usize = 4;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !contains(&file.m, b"Duration::MAX") || !contains(&file.m, b"repaint_delay") {
        return vec![];
    }
    let Some(source) = Source::new(file) else { return vec![] };
    let mut hits = vec![];
    for t in &file.tests {
        let test = Code { params: (t.open, t.open), body: (t.open + 1, t.close) };
        let mut reached = source.reached(test);
        reached.push(test);
        let Some(draws) = reached.iter().find_map(|code| draws_in(source.m, code.body)) else { continue };
        for code in &reached {
            for (at, delay) in comparisons(source.m, code.body) {
                let Some(frame) = frame_of(&source, code.body, delay).filter(|frame| frame.delay) else { continue };
                if waited(&source, test, *code, frame.span) {
                    continue;
                }
                let place = if code.body == test.body { at } else { t.fn_at };
                let note = "expects no more frames while the fonts can still load".to_owned();
                let mut hit = file.hit(place, Rule::IdleFrame, &t.name, note);
                hit.gates = source.gates(file, t, [at, draws].iter());
                hits.push(hit);
            }
        }
    }
    hits.sort();
    hits.dedup_by(|a, b| (a.line, &a.test) == (b.line, &b.test));
    hits
}

/// Where the code calls what draws the app.
fn draws_in(m: &[u8], (from, to): Span) -> Option<usize> {
    calls_at(m, from, to).into_iter().find(|(_, name, method)| draws(name, *method)).map(|(at, ..)| at)
}

/// Whether `is` holds for the code or for a function of the file that it calls, itself or through others.
fn anywhere(source: &Source, code: Span, is: impl Fn(Span) -> bool) -> bool {
    is(code) || source.reached(Code { params: (code.0, code.0), body: code }).iter().any(|called| is(called.body))
}

/// The frame that a value comes from.
struct Frame {
    /// The expression that the value leads to: itself, or the value of the local it comes from.
    span: Span,
    /// Whether the value is a repaint delay.
    delay: bool,
    /// Whether the expression draws the app.
    drawn: bool,
}

/// The frame that `value` comes from, in the function with `body`. `None` for a value without one.
fn frame_of(source: &Source, body: Span, value: Span) -> Option<Frame> {
    let m = source.m;
    let mut frame = Frame { span: value, delay: false, drawn: false };
    for _ in 0..STEPS {
        frame.delay |= anywhere(source, frame.span, |(from, to)| !words(m, b"repaint_delay", from, to).is_empty());
        frame.drawn = anywhere(source, frame.span, |code| draws_in(m, code).is_some());
        if frame.drawn {
            break;
        }
        let Some(value) = assigned(m, body, frame.span) else { break };
        frame.span = value;
    }
    (frame.delay || frame.drawn).then_some(frame)
}

/// The last value given to the local that the expression starts with, in the function with `body`.
fn assigned(m: &[u8], body: Span, (from, to): Span) -> Option<Span> {
    let from = from + m[from..to].iter().take_while(|c| c.is_ascii_whitespace() || matches!(c, b'&' | b'*' | b'(')).count();
    let name = &m[from..from + m[from..to].iter().take_while(|&&c| is_ident(c)).count()];
    if name.is_empty() {
        return None;
    }
    // The `let` of the name that the code at a place sees.
    let bound = |at: usize| let_binding(&m[body.0..body.1], name, at - body.0).map(|at| body.0 + at);
    let own = bound(from);
    let value = |at: usize| {
        let after = skip_ws(m, at + name.len());
        // `let delay: Duration = …`.
        let eq = if m.get(after) == Some(&b':') { after + m[after..].iter().position(|c| matches!(c, b'=' | b';' | b'{'))? } else { after };
        let head = m[..at].trim_ascii_end();
        if head.ends_with(b".") || !is_assignment(m, eq) {
            return None;
        }
        // Another local of the name, in a block that has ended or around this one, has other values.
        let head = if ends_with_word(head, "mut") { head[..head.len() - "mut".len()].trim_ascii_end() } else { head };
        let is_own = if ends_with_word(head, "let") { own == Some(head.len() - "let".len()) } else { bound(at) == own };
        is_own.then(|| (eq + 1, statement_end(m, eq + 1)))
    };
    words(m, name, body.0, from).into_iter().rev().find_map(value).filter(|&(_, end)| end <= from)
}

/// Whether the fonts are listed when the frame that the value at `span` in `code`, which `test` runs, comes from is
/// drawn.
fn waited(source: &Source, test: Code, code: Code, span: Span) -> bool {
    let mut runs = Runs { source, known: HashMap::new(), left: HashSet::new() };
    runs.until(test.body, code.body, span).is_some_and(|run| run.frame.unwrap_or(run.waits))
}

/// What a run of some code does.
#[derive(Clone, Copy, Default)]
struct Run {
    /// Whether it waits for the fonts.
    waits: bool,
    /// Whether it waited before the last frame it draws. `None` when it draws none.
    frame: Option<bool>,
}

impl Run {
    /// This run and `next` after it.
    fn then(self, next: Run) -> Run {
        let frame = next.frame.map(|waited| waited || self.waits).or(self.frame);
        Run { waits: self.waits || next.waits, frame }
    }
}

/// The part of a call that runs at one place. A call with a closure runs in two parts, around what the closure does.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Part {
    Whole,
    /// Up to where the function calls its argument with this index, a closure.
    Before(usize),
    /// From there on.
    After(usize),
}

struct Runs<'s, 'm> {
    source: &'s Source<'m>,
    /// The runs of the functions of the file, by their bodies. A function that calls itself has an empty one inside it.
    known: HashMap<(Span, Part), Run>,
    /// The functions that [`Runs::until`] went through.
    left: HashSet<Span>,
}

impl Runs<'_, '_> {
    /// The run of `body` up to the frame of the value at `span` in the function with the body `target`. `None` when it
    /// does not get there.
    fn until(&mut self, body: Span, target: Span, span: Span) -> Option<Run> {
        if body == target {
            return Some(self.run_to_frame(body, span, STEPS));
        }
        if !self.left.insert(body) {
            return None;
        }
        let mut run = Run::default();
        for (call, part) in calls_in_order(self.source.m, body) {
            for called in self.bodies(&call) {
                if let Some(last) = self.until(called.body, target, span) {
                    return Some(run.then(last));
                }
            }
            run = run.then(self.call(&call, part));
        }
        None
    }

    /// The run of `body` up to the frame that the value at `span` comes from. A function that gives the value is
    /// followed through at most `steps` others to its frame, which need not be the last one that it draws.
    fn run_to_frame(&mut self, body: Span, span: Span, steps: usize) -> Run {
        let calls = calls_in_order(self.source.m, (body.0, span.1));
        // The last call that gives a frame. One that draws it itself needs no function.
        let gives = |(_, (call, part)): &(usize, &(Call, Part))| {
            span.0 <= call.0 && (draws(&call.1, call.2) || *part == Part::Whole && self.given(call).is_some())
        };
        let last = calls.iter().enumerate().rev().find(gives).filter(|_| steps > 0);
        match last.and_then(|(at, (call, _))| Some((at, self.given(call)?))) {
            Some((at, (called, value))) => self.of(&calls[..at]).then(self.run_to_frame(called, value, steps - 1)),
            None => self.of(&calls),
        }
    }

    /// The body of the function of the file that the call runs, and the expression in it that draws the frame of the value
    /// that it gives. `None` when this is no single function or its value leads to no frame.
    fn given(&self, call: &Call) -> Option<(Span, Span)> {
        if waits(self.source, &call.1) || draws(&call.1, call.2) {
            return None;
        }
        let [code] = self.bodies(call)[..] else { return None };
        let frame = frame_of(self.source, code.body, self.source.tail(code)?).filter(|frame| frame.drawn)?;
        Some((code.body, frame.span))
    }

    fn of(&mut self, calls: &[(Call, Part)]) -> Run {
        calls.iter().fold(Run::default(), |run, (call, part)| run.then(self.call(call, *part)))
    }

    /// The run of a part of a call.
    fn call(&mut self, call: &Call, part: Part) -> Run {
        let (_, ref name, method) = *call;
        let ends = matches!(part, Part::After(_));
        if waits(self.source, name) {
            return Run { waits: !ends, frame: None };
        }
        if draws(name, method) {
            return Run { waits: false, frame: (!ends).then_some(false) };
        }
        let mut run = Run::default();
        for code in self.bodies(call) {
            let called = if let Some(&known) = self.known.get(&(code.body, part)) {
                known
            } else {
                self.known.insert((code.body, part), Run::default());
                let called = self.part(code, method, part);
                self.known.insert((code.body, part), called);
                called
            };
            run = run.then(called);
        }
        run
    }

    /// The run of a part of the function `code`, called as a `method` or by its name. All of it comes before a closure
    /// that it does not call by the name of its parameter.
    fn part(&mut self, code: Code, method: bool, part: Part) -> Run {
        let m = self.source.m;
        let calls = calls_in_order(m, code.body);
        let calls_back = |index: usize| {
            let name = parameter(m, code, method, index)?;
            // `setup::run()` is another function than the parameter `run`.
            let is_bare = |at: usize| !m[..at].trim_ascii_end().ends_with(b"::");
            // A local or a function of a block can have the name too.
            let is_parameter = |at: usize| is_bare(at) && !declares_in(m, code.body, &name, at);
            calls.iter().position(|((at, called, method), _)| !method && *called == name && is_parameter(*at))
        };
        match part {
            Part::Before(index) => self.of(&calls[..calls_back(index).unwrap_or(calls.len())]),
            Part::After(index) => calls_back(index).map_or_else(Run::default, |at| self.of(&calls[at + 1..])),
            Part::Whole => self.of(&calls),
        }
    }

    /// The functions of the file that the call can run. A name alone runs the function of
    /// the innermost block around the call that has one. A method, a call through a path and a name
    /// that no block around the call has can run each function with the name.
    fn bodies(&self, (at, name, method): &Call) -> Vec<Code> {
        let named = self.source.functions.get(name).map_or(&[][..], Vec::as_slice);
        let bare = !method && !self.source.m[..*at].trim_ascii_end().ends_with(b"::");
        let around = |scope: Span| bare && scope.0 <= *at && *at < scope.1;
        let innermost = named.iter().filter(|(_, scope)| around(*scope)).map(|(_, scope)| scope.0).max();
        let called = named.iter().filter(|(_, scope)| innermost.is_none_or(|start| around(*scope) && scope.0 == start));
        called.map(|&(code, _)| code).collect()
    }
}

/// The name of the parameter of the function `code` that takes the argument `index`. A `method` takes its `self` without
/// an argument.
fn parameter(m: &[u8], code: Code, method: bool, index: usize) -> Option<String> {
    let names: Vec<String> = param_spans(m, code.params).into_iter().map(|(from, to)| norm_words(&m[from..to])).collect();
    let is_self = |name: &String| name.split(':').next().is_some_and(|name| ends_with_word(name.trim_end().as_bytes(), "self"));
    let skipped = usize::from(method && names.first().is_some_and(is_self));
    let name = names.get(index + skipped)?.split(':').next()?.trim();
    Some(name.strip_prefix("mut ").unwrap_or(name).to_owned())
}

/// A call: where its name starts, the name, and whether it is a method.
type Call = (usize, String, bool);

/// The calls of the code in the order they run: the arguments of a call run before it. A closure among
/// them runs inside the call, so such a call has a part before its first closure and one after it. What ends after the
/// code is left out.
fn calls_in_order(m: &[u8], (from, to): Span) -> Vec<(Call, Part)> {
    let is_closure = |start: usize, end: usize| {
        let argument = m[start..end].trim_ascii_start();
        argument.starts_with(b"|") || argument.strip_prefix(b"move").is_some_and(|rest| rest.trim_ascii_start().starts_with(b"|"))
    };
    let mut calls: Vec<(usize, Call, Part)> = vec![];
    for call in calls_at(m, from, to) {
        let args = arguments(m, call.0);
        if let Some(index) = args.iter().position(|(start, end)| is_closure(*start, *end)) {
            calls.push((args[index].0, call.clone(), Part::Before(index)));
            calls.push((args[index].1, call, Part::After(index)));
        } else {
            calls.push((args.last().map_or(call.0, |(_, end)| *end), call, Part::Whole));
        }
    }
    calls.retain(|&(runs, ..)| runs < to);
    calls.sort_by_key(|&(runs, ..)| runs);
    calls.into_iter().map(|(_, call, part)| (call, part)).collect()
}

/// Whether a call of `name` draws the app.
fn draws(name: &str, method: bool) -> bool {
    if method { name == "tick" } else { name == "app_frame" }
}

/// Whether a call of `name` waits for the fonts, or can: a function of another file that settles the app.
fn waits(source: &Source, name: &str) -> bool {
    WAITS.contains(&name) || (["settle", "steady"].iter().any(|word| name.contains(word)) && !source.functions.contains_key(name))
}

/// Where the code compares a value with `Duration::MAX`, and that value. A comparison that only ends a
/// loop or picks a branch is left out.
fn comparisons(m: &[u8], (from, to): Span) -> Vec<(usize, Span)> {
    let is_max = |(from, to): Span| matches!(norm(&m[from..to]).as_str(), "Duration::MAX" | "std::time::Duration::MAX");
    let calls = macro_calls(m, from, to).into_iter().filter(|call| call.name == "assert_eq");
    let mut found: Vec<(usize, Span)> = calls
        .filter_map(|call| match call.args[..] {
            [a, b, ..] if is_max(b) => Some((skip_ws(m, b.0), a)),
            [a, b, ..] if is_max(a) => Some((skip_ws(m, a.0), b)),
            _ => None,
        })
        .collect();
    for at in words(m, b"Duration", from, to) {
        let end = at + "Duration::MAX".len();
        if !m[at..].starts_with(b"Duration::MAX") || m.get(end).is_some_and(|&c| is_ident(c)) {
            continue;
        }
        let path = at - m[..at].iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
        if let Some(before) = m[..path].trim_ascii_end().strip_suffix(b"==") {
            found.push((at, receiver(m, before.trim_ascii_end().len())));
        } else if m[skip_ws(m, end)..to].starts_with(b"==") {
            let value = skip_ws(m, end) + "==".len();
            found.push((at, (value, operand_end(m, value, to))));
        }
    }
    found.retain(|&(at, _)| !steers(m, from, at));
    found
}

/// Where the right side of a comparison that starts at `from` ends.
fn operand_end(m: &[u8], from: usize, to: usize) -> usize {
    let mut at = from;
    while at < to {
        match m[at] {
            b',' | b';' | b')' | b']' | b'}' => return at,
            b'&' | b'|' if m.get(at + 1) == Some(&m[at]) => return at,
            b'(' | b'[' | b'{' => at = matching(m, at).map_or(to, |close| close + 1),
            _ => at += 1,
        }
    }
    to
}

/// Whether the comparison at `at` is in the condition of an `if` or a `while`, or in a closure that a
/// search calls.
fn steers(m: &[u8], from: usize, at: usize) -> bool {
    let head = &m[statement_start(m, from, at)..at];
    if [&b"if"[..], b"while"].iter().any(|word| !words(head, word, 0, head.len()).is_empty()) {
        return true;
    }
    let mut searches = calls_at(m, from, at);
    searches.retain(|(_, name, method)| *method && SEARCHES.contains(&name.as_str()));
    let mut inside = at;
    while let Some(open) = enclosing_open(m, inside).filter(|&open| open >= from) {
        if searches.iter().any(|&(call, ..)| arguments(m, call).first().is_some_and(|&(start, _)| start == open + 1)) {
            return true;
        }
        inside = open;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "idle-frame").collect()
    }

    /// A helper that draws a frame and gives its delay, and a test with `body`.
    fn with_tick(body: &str) -> String {
        format!(
            "fn tick(app: &mut App) -> Duration {{\n    let out = ctx.run_ui(raw(), |ui| app.tick(ui));\n    out.viewport_output.get(&ROOT).map_or(Duration::MAX, |v| v.repaint_delay)\n}}\n\n#[test]\nfn t() {{\n{body}\n}}\n"
        )
    }

    #[test]
    fn a_test_that_expects_no_frame_while_the_fonts_load_is_reported() {
        for body in [
            "    assert_eq!(tick(&mut app), Duration::MAX);",
            "    assert_eq!(std::time::Duration::MAX, tick(&mut app), \"idle\");",
            "    for _ in 0..3 {\n        tick(&mut app);\n    }\n    assert!(tick(&mut app) == Duration::MAX, \"idle\");",
            "    let idle = Duration::MAX == tick(&mut app);\n    assert!(idle);",
            "    let mut delay = Duration::ZERO;\n    for _ in 0..5 {\n        delay = tick(&mut app);\n    }\n    assert_eq!(delay, Duration::MAX);",
            // A wait after the frame does not change its delay.
            "    let delay: Duration = tick(&mut app);\n    FontDb::global().wait_for_installed();\n    assert_eq!(delay, Duration::MAX);",
            "    assert_eq!(tick(&mut app), Duration::MAX);\n    FontDb::global().wait_for_installed();",
        ] {
            assert_eq!(hits(&with_tick(body)).len(), 1, "{body}");
        }
        let alone = "#[test]\nfn t() {\n    let out = ctx.run_ui(raw(), |ui| app_frame(&mut app, ui));\n    assert_eq!(out.viewport_output[&ROOT].repaint_delay, Duration::MAX);\n}\n";
        assert_eq!(hits(alone).len(), 1);
        let late = alone.replace("    assert_eq!", "    FontDb::global().wait_for_installed();\n    assert_eq!");
        assert_ne!(alone, late);
        assert_eq!(hits(&late).len(), 1, "a wait between the frame and its comparison");
        // A local of a block that has ended is another one.
        for inner in ["let delay = Duration::ZERO;", "let mut delay = tick(&mut app); delay = Duration::ZERO;"] {
            let body = format!("    let delay = tick(&mut app);\n    {{\n        {inner}\n    }}\n    assert_eq!(delay, Duration::MAX);");
            assert_eq!(hits(&with_tick(&body)).len(), 1, "{inner}");
        }
        let src = with_tick("    assert_eq!(tick(&mut app), Duration::MAX);");
        let late = src.replace("    out.viewport", "    FontDb::global().wait_for_installed();\n    out.viewport");
        assert_ne!(src, late);
        assert_eq!(hits(&late).len(), 1, "a wait after the frame in the function that draws it");
    }

    #[test]
    fn a_test_that_waits_or_compares_something_else_is_not_reported() {
        for body in [
            "    FontDb::global().wait_for_installed();\n    assert_eq!(tick(&mut app), Duration::MAX);",
            "    tick(&mut app);\n    FontDb::global().wait_for_installed();\n    let delay = tick(&mut app);\n    assert_eq!(delay, Duration::MAX);",
            "    support::settle(&mut app);\n    assert_eq!(tick(&mut app), Duration::MAX);",
            "    assert!(tick(&mut app) < Duration::MAX);",
            "    assert_eq!(tick(&mut app), Duration::ZERO);",
            "    assert_eq!(tick(&mut app), longest(Duration::MAX));",
            "    while tick(&mut app) == Duration::MAX {\n        send(&mut app);\n    }",
            "    if tick(&mut app) == Duration::MAX {\n        send(&mut app);\n    }",
            "    assert!((0..10).any(|_| tick(&mut app) == Duration::MAX));",
            // Another value than the delay.
            "    assert!(tick(&mut app) < LONG);\n    assert_eq!(worker.timeout, Duration::MAX);",
            "    assert!(tick(&mut app) < LONG);\n    let limit = worker.limit();\n    assert!(limit == Duration::MAX);",
        ] {
            assert_eq!(hits(&with_tick(body)), [], "{body}");
        }
        // A wait in the helper, a frame without the app, and a delay of something else.
        let body = "    assert_eq!(tick(&mut app), Duration::MAX);";
        let waits = with_tick(body).replace("    let out", "    FontDb::global().wait_for_installed();\n    let out");
        let bare = with_tick(body).replace("app.tick(ui)", "ui.label(\"a\")");
        let other = with_tick(body).replace("v.repaint_delay", "v.timeout");
        for src in [waits, bare, other] {
            assert_ne!(src, with_tick(body));
            assert_eq!(hits(&src), [], "{src}");
        }
    }

    /// A `settle` of the file is read like any other function of it.
    #[test]
    fn a_comparison_in_a_function_of_the_file_is_reported_on_the_test() {
        let settle = "\nfn settle(app: &mut App) {\n    assert_eq!(tick(app), Duration::MAX);\n}\n";
        let found = hits(&(with_tick("    settle(&mut app);") + settle));
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(7, "t")]);
        assert!(touches(&found[0], Some(&[12].into())), "the comparison");
        let wait = "    FontDb::global().wait_for_installed();\n";
        assert_eq!(hits(&(with_tick(&format!("{wait}    settle(&mut app);")) + settle)), []);
        assert_eq!(hits(&(with_tick(&format!("    settle(&mut app);\n{wait}")) + settle)).len(), 1, "a wait after the comparison");
    }

    /// A function that waits does so after its arguments are worked out, and before it runs a closure.
    #[test]
    fn a_wait_inside_a_call_comes_after_its_arguments() {
        let wait = "    FontDb::global().wait_for_installed();\n";
        let finish = format!("\nfn finish<T>(value: T) -> T {{\n{wait}    value\n}}\n");
        for body in [
            "    assert_eq!(finish(tick(&mut app)), Duration::MAX);",
            "    assert_eq!(finish(tick(&mut app), || {}), Duration::MAX);",
            "    assert!(finish(tick(&mut app) == Duration::MAX));",
        ] {
            assert_eq!(hits(&(with_tick(body) + &finish)).len(), 1, "{body}");
        }
        let with_app = format!("\nfn with_app(run: impl Fn(&mut App)) {{\n{wait}    run(&mut app());\n}}\n");
        for body in ["    with_app(|app| assert_eq!(tick(app), Duration::MAX));", "    with_app(move |app| assert_eq!(tick(app), Duration::MAX));"] {
            assert_eq!(hits(&(with_tick(body) + &with_app)), [], "{body}");
        }
        let body = "    with_app(|app| assert_eq!(tick(app), Duration::MAX));";
        let other = format!("\nfn with_app(run: impl Fn(&mut App)) {{\n    setup::run();\n{wait}    run(&mut app());\n}}\n");
        assert_eq!(hits(&(with_tick(body) + &other)), [], "a function of the same name in a module");
        for shadow in ["let run = || {};", "fn run() {}"] {
            let shadowed = format!(
                "\nfn with_app(run: impl Fn(&mut App)) {{\n    {{\n        {shadow}\n        run();\n    }}\n{wait}    run(&mut app());\n}}\n"
            );
            assert_eq!(hits(&(with_tick(body) + &shadowed)), [], "{shadow}");
        }
        // A wait after the closure, in a function or a method, comes too late for the frame in it.
        let late = format!("\nfn with_app(mut run: impl FnMut(&mut App)) {{\n    run(&mut app());\n{wait}}}\n");
        assert_eq!(hits(&(with_tick(body) + &late)).len(), 1);
        let method = format!("\nimpl Kit {{\n    fn with_app(&self, run: impl Fn(&mut App)) {{\n        run(&mut app());\n    {wait}    }}\n}}\n");
        assert_eq!(hits(&(with_tick("    kit.with_app(|app| assert_eq!(tick(app), Duration::MAX));") + &method)).len(), 1);
        let inner = format!(
            "\nfn with_app(run: impl Fn(&mut App)) {{\n    inner(|app| run(app));\n}}\nfn inner(go: impl Fn(&mut App)) {{\n    go(&mut app());\n{wait}}}\n"
        );
        assert_eq!(hits(&(with_tick(body) + &inner)).len(), 1, "through a second function");
        // The wait after the closure counts for what comes after the call.
        let next = "    with_app(|app| app.clear());\n    assert_eq!(tick(&mut app), Duration::MAX);";
        assert_eq!(hits(&(with_tick(next) + &late)), []);
    }

    /// A function can draw more frames after the one whose delay it gives.
    #[test]
    fn a_wait_counts_for_the_frame_that_gives_the_delay() {
        let wait = "FontDb::global().wait_for_installed();";
        let body = "    assert_eq!(saved_delay(&mut app), Duration::MAX);";
        let saved = |lines: &str| format!("\nfn saved_delay(app: &mut App) -> Duration {{\n{lines}\n}}\n");
        for (lines, count) in [
            (format!("let saved = tick(app);\n{wait}\ntick(app);\nsaved"), 1),
            (format!("{wait}\nlet saved = tick(app);\ntick(app);\nsaved"), 0),
            (format!("tick(app);\n{wait}\nlet saved = tick(app);\nsaved"), 0),
            (format!("let first = tick(app);\n{wait}\ntick(app)"), 0),
        ] {
            assert_eq!(hits(&(with_tick(body) + &saved(&lines))).len(), count, "{lines}");
        }
        // A frame that the compared block draws itself comes after the one of a function in it.
        let drawn = "app_frame(&mut app, &ctx).viewport_output[&id].repaint_delay";
        for (lines, count) in [(format!("tick(&mut app); {wait} {drawn}"), 0), (format!("tick(&mut app); {drawn}"), 1)] {
            assert_eq!(hits(&with_tick(&format!("    assert_eq!({{ {lines} }}, Duration::MAX);"))).len(), count, "{lines}");
        }
        let through = saved(&format!("let saved = earlier(app);\n{wait}\ntick(app);\nsaved"));
        let earlier = format!("\nfn earlier(app: &mut App) -> Duration {{\nlet saved = tick(app);\n{wait}\ntick(app);\nsaved\n}}\n");
        assert_eq!(hits(&(with_tick(body) + &through + &earlier)).len(), 1, "through a second function");
    }

    /// A function of another module with the same name does not wait for the test.
    #[test]
    fn a_wait_in_an_unrelated_function_with_the_same_name_does_not_count() {
        let wait = "FontDb::global().wait_for_installed();";
        let test = with_tick("    setup();\n    assert_eq!(tick(&mut app), Duration::MAX);");
        let empty = format!("\nfn setup() {{}}\n\nmod other {{\n    fn setup() {{\n        {wait}\n    }}\n}}\n");
        assert_eq!(hits(&(test.clone() + &empty)).len(), 1);
        let waits = format!("\nfn setup() {{\n    {wait}\n}}\n\nmod other {{\n    fn setup() {{}}\n}}\n");
        assert_eq!(hits(&(test + &waits)), []);
    }

    #[test]
    fn the_hit_is_the_comparison_and_takes_a_reason() {
        let src = with_tick("    let mut app = app();\n    assert_eq!(tick(&mut app), Duration::MAX);");
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(9, "t")]);
        assert!(touches(&found[0], Some(&[2].into())), "the frame");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("idle-frame") && failed.contains("wait_for_installed"), "{failed}");
        let allowed = src.replace("    assert_eq!", "    // test-lint: allow idle-frame the app has no fonts\n    assert_eq!");
        assert_ne!(src, allowed);
        assert_eq!(hits(&allowed), []);
    }
}
