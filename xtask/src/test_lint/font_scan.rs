//! The `font-scan` rule: a test that counts how often the app builds its menus or runs its docked
//! panels, or that asks for the object under the pointer after a move, while the scan of the
//! installed fonts can still end.
//!
//! The app starts that scan in the background. When it ends, the fonts' generation changes, and the
//! menus and the docked panels, whose keys hold that generation, are built once more. A test that
//! counts builds gets one too many when the scan ends between its two readings, and a test that
//! asks for a build passes without the change it is about. A process of its own does not help: the
//! scan runs there too.
//!
//! The rule reads the tests that read `menus.rebuilds`, `menus.tree_builds` or `dock_runs()`,
//! themselves or through the functions of the test code of their file that they call. It reports one
//! when, up to the first count, neither the test nor any function or method of the file with a name
//! that it calls, itself or through another one, waits for the scan:
//! `FontDb::global().family_list()`, `wait_for_installed()` or another call that lists the installed
//! families. `wait_for_installed_or_cancel()` counts when its result is unwrapped with
//! `.unwrap()`, `.expect(…)` or `?`.
//!
//! In the crates of the interface, the rule also reads the counters of the runs of a memoized view
//! ([`runs`]), such as `BAR_RUNS.with(Cell::get)`, `runs_in(…)` of another file or
//! `last_pass_memo_runs(…)`, in a test that makes the app, itself or through the functions of its file:
//! the keys of those views can hold the fonts' generation too. `Panel::steady` and `steady_inputs()`
//! wait for the scan and keep the other tests from changing the fonts. A wait alone is enough for
//! such a count only in a test that runs in a process of its own (`in_own_process`). A counter that
//! the test declares for a view of its own is not read.
//!
//! A tool that snaps answers a question about the object under the pointer from its last snap, which
//! counts only while the fonts stay the same. In the crates of the interface, the rule also reports a
//! test that sends the event of a pointer move ([`MOVES`]) and then asks a tool for that object
//! ([`ASKS`]), itself or through functions of its file, when nothing waits for the scan before the
//! first move. A move that the test compares with something, as in `matches!(kind, PointerKind::Move)`, is none that it
//! sends.
//!
//! A test that calls a function of another file with `settle` or `steady` in its name
//! (`settled_app()`) is not reported.
//!
//! The rule takes a wait in a closure for one that runs where the closure is written, and a closure that a function gets
//! for one that it calls. A guard of `steady_inputs()` counts until the end of the test, also when its block ends earlier,
//! but not when a `let _ = …` drops it at once.

use std::collections::HashSet;

use super::document_date::{Code, Source, Span};
use super::double_borrow::last_word;
use super::flow::{Callable, bare, callables, is_declared, path_start, whole_call};
use super::name_scopes::binders;
use super::shared_process::runs_alone;
use super::{
    File, Hit, Rule, TestFn, calls_at, contains, enclosing_open, find_all, in_regions, in_stringify, is_ident, let_pattern_end, matching, norm,
    skip_ws, split_args, statement_end, statement_start, words,
};

/// Calls that wait until the installed fonts are read on every return.
const WAITS: &[&str] = &["family_list", "families", "listed_families", "wait_for_installed"];
const CANCELLABLE_WAIT: &str = "wait_for_installed_or_cancel";

/// The functions that keep the other tests from changing the fonts, and from changing the plug-ins.
const HOLDS_ONE: &[&str] = &["steady_fonts", "steady_plugins"];

/// How the paths of the crates start whose tests run the app, which scans the fonts in the background.
const INTERFACE: &str = "crates/ui-egui";

/// The calls that ask a tool for the object under the pointer.
const ASKS: &[&str] = &["hover_target", "hover_object"];

/// The events of a pointer move, each with the end of the path in front of its name.
const MOVES: &[(&str, &str)] = &[("Move", "PointerKind::"), ("PointerMoved", "Event::")];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let holds = |name: &str| contains(&file.m, name.as_bytes());
    let counted = COUNTS.iter().any(|(name, _)| holds(name));
    let in_interface = file.path.starts_with(INTERFACE);
    let asked = in_interface && ASKS.iter().any(|name| holds(name));
    let views = in_interface && (holds(RUNS) || holds("counts::runs") || RUN_COUNTS.iter().any(|name| holds(name)));
    if !counted && !asked && !views {
        return vec![];
    }
    let Some(source) = Source::new(file) else { return vec![] };
    let mut hits = vec![];
    let all = if asked { callables(source.m) } else { vec![] };
    for t in &file.tests {
        let views = views && makes_app(&source, t);
        let none = |_| Some(vec![]);
        let build = || {
            let note = "counts builds or runs of a view that the end of the installed-font scan adds to";
            unwaited(file, &source, t, counts, |_, run| waits(&source, run), none, note)
        };
        let run = || {
            // In a process of the test's own, no other test changes the fonts after the scan.
            let held = |at: usize, run: &[Code]| if runs_alone(file, t, t, at) { waits(&source, run) } else { holds_inputs(&source, run) };
            let note = "counts runs of a view that the end of the installed-font scan, or a font or plug-in of another test, adds to";
            unwaited(file, &source, t, runs, held, none, note)
        };
        hits.extend(counted.then(build).flatten().or_else(|| views.then(run).flatten()));
        if asked {
            let note = "asks for the object under the pointer after a move, which the end of the installed-font scan makes the tool forget";
            hits.extend(unwaited(file, &source, t, moves, |_, run| waits(&source, run), |after| asks(&source, &all, after), note));
        }
    }
    hits
}

/// The way from `code` to the first place that `find` gives in it or in the functions of the test code that it calls:
/// `code` and each function on the way, with the place in it where the way goes on or ends. The functions in `seen`
/// are not read again.
fn way(
    file: &File,
    source: &Source,
    code: Code,
    find: &impl Fn(&Source, Code) -> Option<usize>,
    seen: &mut HashSet<usize>,
) -> Option<Vec<(Code, usize)>> {
    let own = find(source, code).map(|at| vec![(code, at)]);
    let mut calls = calls_at(source.m, code.body.0, code.body.1).into_iter().filter(|&(at, _, method)| !method && !is_declared(source.m, at));
    let called = calls.find_map(|(at, name, _)| {
        let [(helper, _)] = source.functions.get(&name)?[..] else { return None };
        if !in_regions(&file.regions, helper.body.0) || !seen.insert(helper.body.0) {
            return None;
        }
        let rest = way(file, source, helper, find, seen)?;
        Some([(code, at)].into_iter().chain(rest).collect::<Vec<_>>())
    });
    own.into_iter().chain(called).min_by_key(|way| way.first().map(|&(_, at)| at))
}

/// The hit for the first place that `find` gives in the test or in the functions of the test code that it calls.
/// `None` when `waits`, which gets that place in the test and the code that runs before it, says that the code waits
/// for the scan, or when `matters` gives `None` for the code that runs after it. Otherwise `matters` gives the places there for which the scan counts.
fn unwaited(
    file: &File,
    source: &Source,
    t: &TestFn,
    find: impl Fn(&Source, Code) -> Option<usize>,
    waits: impl Fn(usize, &[Code]) -> bool,
    matters: impl Fn(Vec<Code>) -> Option<Vec<usize>>,
    note: &str,
) -> Option<Hit> {
    let test = Code { params: (t.open, t.open), body: (t.open + 1, t.close) };
    let way = way(file, source, test, &find, &mut HashSet::new())?;
    let (at, inner) = (way.first()?.1, way.last()?.1);
    let mut first = vec![];
    for (step, &(code, at)) in way.iter().enumerate() {
        first.extend(before(source, code, at));
        let Some(&(helper, inner)) = way.get(step + 1) else { break };
        let run = before(source, helper, inner);
        first.extend(arguments(source, code, at, |index| {
            // The helper can call this argument before that place, itself or through another function.
            let params = split_args(source.m, helper.params.0, helper.params.1);
            let Some(&(from, to)) = params.get(index) else { return false };
            let param = source.m[from..to].trim_ascii_start();
            let param = param.strip_prefix(b"mut ").unwrap_or(param).trim_ascii_start();
            let name = &param[..param.iter().take_while(|&&c| is_ident(c)).count()];
            !name.is_empty() && run.iter().any(|code| !words(source.m, name, code.body.0, code.body.1).is_empty())
        }));
    }
    let run = reached(source, first, inner);
    if waits(at, &run) {
        return None;
    }
    let after = way.iter().enumerate().flat_map(|(step, &(code, at))| {
        // The values of the arguments are made before the function on the way runs.
        let made = if step + 1 < way.len() { arguments(source, code, at, |_| false) } else { vec![] };
        let mut from = at + source.m[at..].iter().take_while(|&&c| is_ident(c)).count();
        let mut parts = vec![];
        for argument in made {
            parts.push(Code { body: (from, argument.body.0), ..code });
            from = argument.body.1;
        }
        parts.push(Code { body: (from, code.body.1), ..code });
        parts
    });
    let later = matters(after.collect())?;
    let mut hit = file.hit(at, Rule::FontScan, &t.name, note.to_owned());
    // A change to any function that runs up to that place can take the wait out, and one to a later function can make it
    // matter.
    let places: Vec<usize> = run.iter().map(|code| code.body.0).chain([inner]).chain(later).collect();
    hit.gates = source.gates(file, t, places.iter());
    Some(hit)
}

/// Where the code in `after` asks a tool for the object under the pointer: itself, through functions of the
/// file, or through a closure of `all` that the test made earlier. The places are in each function that leads to the
/// question. `None` when nothing asks.
fn asks(source: &Source, all: &[Callable], mut after: Vec<Code>) -> Option<Vec<usize>> {
    let m = source.m;
    let called = |c: &&Callable| {
        let Some((from, to)) = c.scope else { return false };
        after.iter().any(|code| !words(m, c.name.as_bytes(), from.max(code.body.0), to.min(code.body.1)).is_empty())
    };
    let closures: Vec<Code> = all.iter().filter(called).map(|c| Code { params: (c.body.0, c.body.0), body: c.body }).collect();
    after.extend(closures);
    let is_question = |code: &Code| calls_at(m, code.body.0, code.body.1).iter().any(|(_, name, _)| ASKS.contains(&name.as_str()));
    let run = reached(source, after, usize::MAX);
    if !run.iter().any(is_question) {
        return None;
    }
    let leads = run.into_iter().filter(|&code| reached(source, vec![code], usize::MAX).iter().any(is_question));
    Some(leads.map(|code| code.body.0).collect())
}

/// Whether the code from `from` on compares something with the event at `at`, and does not send it: the event is in the
/// pattern of a `let`, of a `match` arm or of a `matches!`, beside a `==` or a `!=`, or a value of an `assert_eq!`.
fn is_compared(m: &[u8], from: usize, at: usize) -> bool {
    let is_operator = |code: &[u8]| code.starts_with(b"==") || code.starts_with(b"!=");
    let head = m[..path_start(m, at)].trim_ascii_end();
    let name = at + m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let end = matching(m, name).filter(|_| m[name] == b'(').map_or(name, |close| close + 1);
    if is_operator(&m[head.len().saturating_sub(2)..head.len()]) || is_operator(&m[skip_ws(m, end)..]) {
        return true;
    }
    let in_let = words(m, b"let", from, at).into_iter().any(|own| at < let_pattern_end(m, own + "let".len()));
    if in_let || binders(m).arms().iter().any(|arm| arm.start <= at && at < arm.arrow) {
        return true;
    }
    let mut is_sent = false;
    for open in std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from) {
        let head = m[..open].trim_ascii_end();
        let is_macro = head.ends_with(b"!");
        let name = last_word(head.strip_suffix(b"!").unwrap_or(head));
        let in_first = || split_args(m, open + 1, matching(m, open).unwrap_or(m.len())).first().is_some_and(|&(_, to)| at < to);
        if is_macro && (name == b"matches" && !in_first() || !is_sent && (name.ends_with(b"assert_eq") || name.ends_with(b"assert_ne"))) {
            return true;
        }
        // `Some(…)` holds the event, and a function gets it.
        is_sent |= !is_macro && name.first().is_some_and(u8::is_ascii_lowercase);
    }
    false
}

/// The first place where `code` names the event of a pointer move to send it, by its path or after a `use`.
fn moves(source: &Source, code: Code) -> Option<usize> {
    let m = source.m;
    let (from, to) = code.body;
    let imports: Vec<Span> = words(m, b"use", from, to).into_iter().map(|at| (at, statement_end(m, at))).collect();
    let named = MOVES.iter().flat_map(|(name, of)| {
        let paths = words(m, name.as_bytes(), from, to).into_iter().map(|at| (at, &m[path_start(m, at)..at]));
        paths.filter(|(_, path)| path.is_empty() || path.ends_with(of.as_bytes())).map(|(at, _)| at)
    });
    named.filter(|&at| !in_regions(&imports, at) && !in_stringify(m, from, to, at) && !is_compared(m, from, at)).min()
}

/// The counters: a field of the menus, or a function without arguments.
const COUNTS: &[(&str, &str)] = &[("rebuilds", "menus.rebuilds"), ("tree_builds", "menus.tree_builds"), ("dock_runs", "dock_runs()")];

/// The first place where `code` reads a counter.
fn counts(source: &Source, code: Code) -> Option<usize> {
    let m = source.m;
    COUNTS
        .iter()
        .flat_map(|(name, read)| {
            words(m, name.as_bytes(), code.body.0, code.body.1).into_iter().filter(move |&at| {
                let (from, to) = (statement_start(m, code.body.0, at), statement_end(m, at).min(code.body.1));
                let (before, after) = read.split_at(read.find(name).unwrap_or(0));
                norm(&m[from..at]).ends_with(before) && norm(&m[at..to]).starts_with(after) && !in_stringify(m, code.body.0, code.body.1, at)
            })
        })
        .min()
}

/// How the name of a counter of the runs of a view ends.
const RUNS: &str = "RUNS";

/// The functions of other files that count the runs of a view.
const RUN_COUNTS: &[&str] = &["runs_in", "runs_during", "last_pass_memo_runs"];

/// The first place where `code` reads how often a view ran: a counter with a name that ends with [`RUNS`]
/// ([`read_counter`]), one of [`RUN_COUNTS`] that the file does not declare, or `counts::runs()`.
fn runs(source: &Source, code: Code) -> Option<usize> {
    let m = source.m;
    let (from, to) = code.body;
    let counters = find_all(&m[from..to], RUNS.as_bytes()).filter_map(|at| read_counter(m, code.body, from + at));
    let calls = calls_at(m, from, to).into_iter().filter(|(at, name, method)| {
        let imported = RUN_COUNTS.contains(&name.as_str()) && !source.functions.contains_key(name);
        let panels = name == "runs" && m[path_start(m, *at)..*at].ends_with(b"counts::");
        !method && (imported || panels) && !is_declared(m, *at)
    });
    counters.chain(calls.map(|(at, ..)| at)).filter(|&at| !in_stringify(m, from, to, at)).min()
}

/// Where the name starts that holds [`RUNS`] at `at`, when it is a counter that the code in `span` reads: with `.get()`,
/// `.with(Cell::get)` or a closure that gets its value and does not set it. `None` for a counter that the same code
/// declares, which counts the runs of a view of the test's own.
fn read_counter(m: &[u8], span: Span, at: usize) -> Option<usize> {
    let ident = |from: usize| m[from..].iter().take_while(|&&c| is_ident(c)).count();
    let end = at + RUNS.len();
    if ident(end) > 0 {
        return None;
    }
    let start = end - m[span.0..end].iter().rev().take_while(|&&c| is_ident(c)).count();
    let declares = |keyword: usize| {
        let declared = m[skip_ws(m, keyword + "static".len())..].strip_prefix(&m[start..end]);
        declared.is_some_and(|rest| rest.trim_ascii_start().starts_with(b":"))
    };
    if words(m, b"static", span.0, span.1).into_iter().any(declares) {
        return None;
    }
    let dot = skip_ws(m, end);
    if m.get(dot) != Some(&b'.') {
        return None;
    }
    let method = skip_ws(m, dot + 1);
    let name = &m[method..method + ident(method)];
    let open = skip_ws(m, method + name.len());
    let close = matching(m, open).filter(|_| m[open] == b'(')?;
    let given = norm(&m[open + 1..close]);
    let reads = name == b"get" || name == b"with" && (given.ends_with("::get") || given.contains(".get()") && !given.contains(".set("));
    reads.then_some(start)
}

/// Whether the test makes the app, itself or through functions of its file.
fn makes_app(source: &Source, t: &TestFn) -> bool {
    let m = source.m;
    let test = Code { params: (t.open, t.open), body: (t.open + 1, t.close) };
    reached(source, vec![test], usize::MAX).iter().any(|code| {
        let calls = calls_at(m, code.body.0, code.body.1);
        calls.iter().any(|(at, name, _)| name == "new" && m[path_start(m, *at)..*at].ends_with(b"VectorcraftApp::"))
    })
}

/// The parts of `code` that run before what is at `at`: the code in front of it and, when it is in
/// a closure that a local holds, the code between that closure and its first call. When it is in a
/// function that `code` declares, they are the code in front of the first call of that function and
/// the parts of the function.
fn before(source: &Source, code: Code, at: usize) -> Vec<Code> {
    let m = source.m;
    let within = |inner: &Code| code.body.0 <= inner.params.0 && (inner.body.0..inner.body.1).contains(&at) && inner.body.1 < code.body.1;
    let functions = source.functions.iter().flat_map(|(name, codes)| codes.iter().map(move |&(inner, _)| (name, inner)));
    if let Some((name, inner)) = functions.filter(|(_, inner)| within(inner)).min_by_key(|(_, inner)| inner.body.0) {
        let calls = words(m, name.as_bytes(), code.body.0, code.body.1).into_iter();
        let mut calls = calls.filter(|at| !(inner.params.0..inner.body.1).contains(at) && !m[..*at].trim_ascii_end().ends_with(b"fn"));
        let Some(call) = calls.next() else { return vec![] };
        // The body of the declaration does not run where it is written.
        let around = before(source, code, call).into_iter().flat_map(|part| {
            let (from, to) = part.body;
            [(from, to.min(inner.params.0)), (from.max(inner.body.1), to)].map(|body| Code { body, ..part })
        });
        let mut parts: Vec<Code> = around.filter(|part| part.body.0 < part.body.1).collect();
        parts.extend(arguments(source, code, call, |_| false));
        parts.extend(before(source, inner, at));
        return parts;
    }
    let mut parts = vec![Code { body: (code.body.0, at), ..code }];
    if source.in_closure(code, at)
        && let Some((end, call)) = first_call(m, code, at)
    {
        parts.push(Code { body: (end, call), ..code });
        parts.extend(arguments(source, code, call, |_| false));
    }
    parts
}

/// The arguments of the call at `at` in `code`, which run before the function that is called. A
/// closure among them runs later, unless the function calls it `early`.
fn arguments(source: &Source, code: Code, at: usize, early: impl Fn(usize) -> bool) -> Vec<Code> {
    let m = source.m;
    let open = skip_ws(m, at + m[at..].iter().take_while(|&&c| is_ident(c)).count());
    let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return vec![] };
    let closure = |span: Span| is_closure(&m[source.bare(span).0..span.1]);
    let arguments = split_args(m, open + 1, close).into_iter().enumerate();
    arguments.filter(|&(index, argument)| !closure(argument) || early(index)).map(|(_, body)| Code { body, ..code }).collect()
}

/// Whether `value` starts with the parameters of a closure, also of one that is borrowed, in
/// brackets or in a new box (`&mut |app| …`, `Box::new(|| …)`).
fn is_closure(value: &[u8]) -> bool {
    let mut value = value.trim_ascii_start();
    loop {
        let len = value.iter().take_while(|&&c| is_ident(c) || c == b':').count();
        value = match (&value[..len], value.get(len)) {
            (b"" | b"move", Some(b'|')) => return true,
            (b"", Some(b'&' | b'(')) => value[1..].trim_ascii_start(),
            (b"mut" | b"move", Some(_)) => value[len..].trim_ascii_start(),
            (path, Some(b'(')) if path.ends_with(b"::new") => value[len + 1..].trim_ascii_start(),
            _ => return false,
        };
    }
}

/// Whether the value that starts at `value` keeps the closure that `at` is in: the closure itself,
/// or a struct, a tuple, an array, a box or an iterator with it, and not what another function that
/// takes it gives.
fn keeps(m: &[u8], value: usize, at: usize) -> bool {
    let starts = |&p: &usize| {
        let before = m[value..p].trim_ascii_end();
        m[p] == b'|' && (before.last().is_none_or(|c| b"(,:{[&".contains(c)) || before.ends_with(b"move") || before.ends_with(b"mut"))
    };
    let Some(closure) = (value..at).find(starts) else { return false };
    let mut outer = enclosing_open(m, closure);
    while let Some(open) = outer.filter(|&open| open >= value) {
        let head = m[value..open].trim_ascii_end();
        let name = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
        if ![&b"new"[..], b"map", b"filter_map", b"from_fn", b"repeat_with"].contains(&name) && !name.first().is_none_or(u8::is_ascii_uppercase) {
            return false;
        }
        outer = enclosing_open(m, open);
    }
    true
}

/// The end of the `let` of the closure that `at` is in, and where `test` first uses its local.
fn first_call(m: &[u8], test: Code, at: usize) -> Option<(usize, usize)> {
    let holds = |start: usize| keeps(m, (let_pattern_end(m, skip_ws(m, start + "let".len())) + 1).min(at), at);
    let (start, end) =
        words(m, b"let", test.body.0, at).into_iter().map(|start| (start, statement_end(m, start))).find(|&(start, end)| at < end && holds(start))?;
    let name = m[start + "let".len()..].trim_ascii_start();
    let name = name.strip_prefix(b"mut ").unwrap_or(name);
    let name = &name[..name.iter().take_while(|&&c| is_ident(c)).count()];
    words(m, name, end, test.body.1).first().map(|&call| (end, call))
}

/// The code in `first` and the functions and methods of the file that can run in it: those with a
/// name that it calls, itself or through another one, up to the `count`. `App::new()` runs no `new`
/// of another type.
fn reached(source: &Source, first: Vec<Code>, count: usize) -> Vec<Code> {
    let m = source.m;
    let mut found = first;
    let mut next = 0;
    while let Some(&code) = found.get(next) {
        next += 1;
        for (at, name, _) in calls_at(m, code.body.0, code.body.1) {
            let head = m[..at].trim_ascii_end().strip_suffix(b"::").unwrap_or_default();
            let owner = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
            let of_type = owner.first().is_some_and(u8::is_ascii_uppercase) && owner != b"Self";
            for &(called, _) in source.functions.get(&name).into_iter().flatten() {
                let block = enclosing_open(m, called.params.0 - 1);
                let other = of_type && block.is_none_or(|open| words(m, owner, statement_start(m, 0, open), open).is_empty());
                if !other && found.iter().all(|seen| seen.body.0 != called.body.0) {
                    let (from, to) = called.body;
                    let to = if (from..to).contains(&count) { count } else { to };
                    found.push(Code { body: (from, to), ..called });
                }
            }
        }
    }
    found
}

/// Whether the code in `run` waits for the scan of the installed fonts, or calls something that can.
fn waits(source: &Source, run: &[Code]) -> bool {
    calls_one(source, run, |name, at, to| {
        WAITS.contains(&name) || is_steady(source, name) || name == CANCELLABLE_WAIT && wait_must_succeed(&source.m[..to], at)
    })
}

/// Whether the code uses the wait's result in a way that requires it to succeed.
fn wait_must_succeed(m: &[u8], at: usize) -> bool {
    let open = skip_ws(m, at + CANCELLABLE_WAIT.len());
    let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return false };
    let after = skip_ws(m, close + 1);
    match m.get(after) {
        Some(b'?') => true,
        Some(b'.') => {
            let method = skip_ws(m, after + 1);
            let end = method + m[method..].iter().take_while(|&&c| is_ident(c)).count();
            let open = skip_ws(m, end);
            matches!(&m[method..end], b"unwrap" | b"expect") && m.get(open) == Some(&b'(') && matching(m, open).is_some()
        }
        _ => false,
    }
}

/// Whether the code in `run` calls a function of another file that waits for the scan and can keep the other tests from
/// changing the fonts and the plug-ins. [`HOLDS_ONE`] are functions that hold one of the two each, so it calls both.
fn holds_inputs(source: &Source, run: &[Code]) -> bool {
    let is_kept = |at: usize| !is_dropped(source.m, at);
    calls_one(source, run, |name, at, _| is_steady(source, name) && !HOLDS_ONE.contains(&name) && is_kept(at))
        || HOLDS_ONE.iter().all(|one| calls_one(source, run, |name, at, _| name == *one && is_kept(at)))
}

/// Whether the statement drops what the call at `at` gives: `let _ = steady_inputs();`.
fn is_dropped(m: &[u8], at: usize) -> bool {
    let start = statement_start(m, 0, at);
    let head = norm(&m[start..at]);
    if !head.starts_with("let_=") && !head.starts_with("let_:") {
        return false;
    }
    let let_at = skip_ws(m, start);
    let value = let_pattern_end(m, let_at + "let".len()) + 1;
    if value > at {
        return true;
    }
    let call = bare(m, (value, statement_end(m, value)));
    // A borrow in the initializer extends the guard's lifetime to the end of the block.
    !m[value..call.0].contains(&b'&') || whole_call(m, call).is_none_or(|(name_at, _)| name_at != at)
}

/// Whether `name` is that of a function of another file with `settle` or `steady` in it.
fn is_steady(source: &Source, name: &str) -> bool {
    !source.functions.contains_key(name) && ["settle", "steady"].iter().any(|part| name.contains(part))
}

/// Whether the code in `run` has a call that `is` one of those asked for, by its name, place and the end of its code.
fn calls_one(source: &Source, run: &[Code], is: impl Fn(&str, usize, usize) -> bool) -> bool {
    run.iter().any(|code| {
        let (from, to) = code.body;
        calls_at(source.m, from, to).iter().any(|(at, name, _)| is(name, *at, to) && !in_stringify(source.m, from, to, *at))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "font-scan").map(|h| (h.line, h.test)).collect()
    }

    const COUNTED: &str = "let before = app.menus.rebuilds;\nframe(&mut app);\nassert_eq!(app.menus.rebuilds, before);";

    #[test]
    fn a_count_without_a_wait_for_the_fonts_is_found() {
        let test = |body: &str| format!("#[test]\nfn t() {{\nlet mut app = app();\n{body}\n}}\n");
        assert_eq!(found(&test(COUNTED)), [(4, "t".to_owned())]);
        for (body, line) in [
            (
                "let builds = |app: &mut App| {\nlet before = app.menus.tree_builds;\nframe(app);\napp.menus.tree_builds - before\n};\nassert_eq!(builds(&mut app), 1);",
                5,
            ),
            ("let builds = |app: &App| app.menus.rebuilds;\nlet n = builds(&app);\nFontDb::global().family_list();\nassert_eq!(builds(&app), n);", 4),
            ("FontDb::global().scan_in_background();\nassert_eq!(app.menus.rebuilds, 1);", 5),
            // A canceled wait returns while the scan runs.
            ("FontDb::global().wait_for_installed_or_cancel().unwrap_err();\nassert_eq!(app.menus.rebuilds, 1);", 5),
            ("if !in_own_process(\"t\") {\nreturn;\n}\nlet n = app\n.menus\n.rebuilds;\nassert_eq!(n, 1);", 9),
            ("let before = dock_runs();\nframe(&mut app);\nassert_eq!(dock_runs(), before);", 4),
            ("let before = dock_runs();\nFontDb::global().family_list();\nassert_eq!(dock_runs(), before);", 4),
        ] {
            assert_eq!(found(&test(body)), [(line, "t".to_owned())], "{body}");
        }
        let helper = "fn builds(app: &mut App) -> u64 {\nlet before = app.menus.rebuilds;\nframe(app);\napp.menus.rebuilds - before\n}\n";
        assert_eq!(found(&format!("{helper}{}", test("assert_eq!(builds(&mut app), 0);"))), [(9, "t".to_owned())], "a helper that counts");
        let late = helper.replace("frame(app);", "FontDb::global().family_list();");
        assert_eq!(found(&format!("{late}{}", test("assert_eq!(builds(&mut app), 0);"))), [(9, "t".to_owned())], "a helper that waits too late");
        let later = helper.replace("frame(app);", "read_fonts();") + "fn read_fonts() {\nFontDb::global().family_list();\n}\n";
        assert_eq!(found(&format!("{later}{}", test("assert_eq!(builds(&mut app), 0);"))), [(12, "t".to_owned())], "one that waits later");
        let mixed = test("let n = builds(&mut app);\nFontDb::global().family_list();\nassert_eq!(app.menus.rebuilds, n);");
        assert_eq!(found(&format!("{helper}{mixed}")), [(9, "t".to_owned())], "a helper that counts before the wait");
        // The callback runs after the helper's first count, the other arguments before it.
        let around =
            "fn runs_in(app: &mut App, change: impl Fn(&mut App)) -> u64 {\nlet before = dock_runs();\nchange(app);\ndock_runs() - before\n}\n";
        let callback = "assert_eq!(runs_in(&mut app, |app| {\nFontDb::global().family_list();\nframe(app);\n}), 0);";
        assert_eq!(found(&format!("{around}{}", test(callback))), [(9, "t".to_owned())], "a wait in the callback");
        let moved = callback.replace("|app|", "move |app|");
        assert_eq!(found(&format!("{around}{}", test(&moved))), [(9, "t".to_owned())], "a wait in a `move` callback");
        let borrowed = callback.replace("|app|", "&mut |app: &mut App|");
        assert_eq!(found(&format!("{around}{}", test(&borrowed))), [(9, "t".to_owned())], "a wait in a borrowed callback");
        let inside = "let runs = || {\nlet before = dock_runs();\nFontDb::global().family_list();\ndock_runs() - before\n};\nassert_eq!(runs(), 0);";
        assert_eq!(found(&test(inside)), [(5, "t".to_owned())], "a closure that waits after its count");
        let given = "let n = measure(|| dock_runs());\nFontDb::global().family_list();\nassert_eq!(n, 0);";
        assert_eq!(found(&test(given)), [(4, "t".to_owned())], "a closure that runs where it is given");
        let late = "fn runs() -> u64 {\nfn inner() -> u64 {\ndock_runs()\n}\nlet n = inner();\nFontDb::global().family_list();\nn\n}\n";
        assert_eq!(found(&format!("{late}{}", test("assert_eq!(runs(), 0);"))), [(12, "t".to_owned())], "a nested function that counts first");
        let same = "assert_eq!((dock_runs(), FontDb::global().family_list().len()), (0, 1));";
        assert_eq!(found(&test(same)), [(4, "t".to_owned())], "a wait after the count in one statement");
        let quoted = format!("let text = stringify!(FontDb::global().family_list());\n{COUNTED}");
        assert_eq!(found(&test(&quoted)), [(5, "t".to_owned())], "a wait that is only text");
        let other = "impl Other {\nfn new() -> Other {\nFontDb::global().family_list();\nOther\n}\n}\n";
        let src = format!("{other}#[test]\nfn t() {{\nlet mut app = App::new();\n{COUNTED}\n}}\n");
        assert_eq!(found(&src), [(10, "t".to_owned())], "another type's function waits");
        assert_eq!(found(&src.replace("App::new", "Other::new")), [], "the type that waits");
    }

    #[test]
    fn a_count_after_a_wait_and_other_counts_pass() {
        let waits = "fn settled() -> App {\nlet app = App::new();\nFontDb::global().family_list();\napp\n}\n";
        let around =
            "fn runs_in(app: &mut App, change: impl Fn(&mut App)) -> u64 {\nlet before = dock_runs();\nchange(app);\ndock_runs() - before\n}\n";
        // A helper that runs its callback before it counts.
        let early = |run: &str| {
            let test = "#[test]\nfn t() {\nassert_eq!(runs_in(&mut app(), |app| {\nFontDb::global().family_list();\n}), 0);\n}\n";
            around.replace("let before", &format!("{run}\nlet before")) + test
        };
        for src in [
            format!("#[test]\nfn t() {{\nvectorcraft_text::FontDb::global().family_list();\n{COUNTED}\n}}\n"),
            format!("#[test]\nfn t() {{\nlet mut app = app();\nFontDb::global().wait_for_installed_or_cancel().unwrap();\n{COUNTED}\n}}\n"),
            format!("#[test]\nfn t() {{\nlet mut app = app();\nFontDb::global().wait_for_installed_or_cancel()\n. /* wait */ expect(\"fonts\");\n{COUNTED}\n}}\n"),
            format!("#[test]\nfn t() -> Result<(), Cancelled> {{\nlet mut app = app();\nFontDb::global().wait_for_installed_or_cancel() /* wait */\n?;\n{COUNTED}\nOk(())\n}}\n"),
            format!("{waits}#[test]\nfn t() {{\nlet mut app = settled();\n{COUNTED}\n}}\n"),
            format!("{waits}fn open() -> App {{\nsettled()\n}}\n#[test]\nfn t() {{\nlet mut app = open();\n{COUNTED}\n}}\n"),
            format!("#[test]\nfn t() {{\nlet mut app = crate::testing::settled_app();\n{COUNTED}\n}}\n"),
            "#[test]\nfn t() {\nlet builds = |app: &App| app.menus.rebuilds;\nFontDb::global().family_list();\nassert_eq!(builds(&app), 1);\n}\n"
                .to_owned(),
            "#[test]\nfn t() {\nassert_eq!(app.previews.rebuilds, 1);\nassert_eq!(tree_builds, 1);\n}\n".to_owned(),
            format!("fn frame(app: &mut App) {{\n{COUNTED}\n}}\n"),
            format!("{around}#[test]\nfn t() {{\nFontDb::global().family_list();\nassert_eq!(runs_in(&mut app(), |app| frame(app)), 0);\n}}\n"),
            format!("{waits}{around}#[test]\nfn t() {{\nassert_eq!(runs_in(&mut settled(), |app| frame(app)), 0);\n}}\n"),
            "#[test]\nfn t() {\nassert_eq!((FontDb::global().family_list().len(), dock_runs()), (1, 0));\n}\n".to_owned(),
            "#[test]\nfn t() {\nlet runs = Box::new(|| dock_runs());\nFontDb::global().family_list();\nassert_eq!(runs(), 0);\n}\n".to_owned(),
            "fn runs() -> u64 {\nFontDb::global().family_list();\nfn inner() -> u64 {\ndock_runs()\n}\ninner()\n}\n#[test]\nfn t() {\nassert_eq!(runs(), 0);\n}\n"
                .to_owned(),
            "fn runs() -> u64 {\nfn inner() -> u64 {\ndock_runs()\n}\nFontDb::global().family_list();\ninner()\n}\n#[test]\nfn t() {\nassert_eq!(runs(), 0);\n}\n"
                .to_owned(),
            "#[test]\nfn t() {\nlet probe = Probe { read: Box::new(|| dock_runs()) };\nFontDb::global().family_list();\nassert_eq!((probe.read)(), 0);\n}\n"
                .to_owned(),
            "fn runs() -> u64 {\nfn inner() -> u64 {\ndock_runs()\n}\nlet read = || inner();\nFontDb::global().family_list();\nread()\n}\n#[test]\nfn t() {\nassert_eq!(runs(), 0);\n}\n"
                .to_owned(),
            "#[test]\nfn t() {\nlet runs = (0..2).map(|_| dock_runs());\nFontDb::global().family_list();\nassert_eq!(runs.sum::<u64>(), 0);\n}\n"
                .to_owned(),
            early("change(app);"),
            early("apply(app, &change);"),
            early("mutate(app);").replace("change", "mutate"),
            "#[test]\nfn t() {\nassert_eq!(stringify!(app.menus.rebuilds), text());\n}\n".to_owned(),
        ] {
            assert_eq!(found(&src), [], "{src}");
        }
    }

    /// Functions of a test file that count the runs of a view of the app.
    const VIEW: &str = "thread_local! {\nstatic BAR_RUNS: Cell<u64> = const { Cell::new(0) };\n}\nfn count_run() {\nBAR_RUNS.with(|n| n.set(n.get() + 1));\n}\n\
        fn bar_runs() -> u64 {\nBAR_RUNS.with(std::cell::Cell::get)\n}\n\
        fn count_in(panel: &mut Panel, frames: usize) -> u64 {\nlet before = bar_runs();\npanel.frames(frames);\nbar_runs() - before\n}\n\
        fn docked() -> Panel {\nlet mut panel = Panel::new(VectorcraftApp::new(Session::new(), Default::default()), draw);\ncount_in(&mut panel, 10);\npanel\n}\n";

    /// The lines of the hits in a test with `body` in the file at `path`, which has the functions in `view`.
    fn viewed(path: &str, body: &str, view: &str) -> Vec<usize> {
        let src = format!("#[test]\nfn t() {{\n{body}\n}}\n{view}");
        lint_file(path, &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "font-scan").map(|h| h.line).collect()
    }

    /// A panel over a new app, made in the test itself.
    const PANEL: &str = "let mut panel = Panel::new(crate::VectorcraftApp::new(Session::new(), Default::default()), draw);";

    #[test]
    fn a_count_of_a_views_runs_without_a_wait_for_the_fonts_is_found() {
        let idle = "let mut panel = docked();\nassert_eq!(count_in(&mut panel, 5), 0);";
        assert_eq!(viewed(CANVAS, idle, VIEW), [3], "the helper counts while the scan can end");
        for (count, line) in [
            ("let before = bar_runs();\npanel.frame();\nassert_eq!(bar_runs(), before);", 4),
            ("assert_eq!(runs_in(&mut panel, 5), 0);", 4),
            ("let runs = runs_during(|| panel.frame());\nassert_eq!(runs, [0; 5]);", 4),
            ("assert_eq!(last_pass_memo_runs(panel.ctx()).len(), 4);", 4),
            ("let runs = crate::dock::counts::runs();\npanel.frame();\nassert_eq!(crate::dock::counts::runs(), runs);", 4),
            ("panel.frame();\nassert_eq!(crate::panels::PROXY_RUNS\n.get(), 0);", 5),
            ("assert_eq!(RAIL_RUNS.with(|n| n.get()), 0);", 4),
            ("let runs = runs_in(&mut panel, 5);\nlet panel = panel.steady();\nassert_eq!(runs, 0);", 4),
            // The scan has ended, and another test can still change the fonts.
            ("FontDb::global().family_list();\nassert_eq!(runs_in(&mut panel, 5), 0);", 5),
            // Another test can still change the plug-ins.
            ("let _fonts = steady_fonts(FontDb::global());\nassert_eq!(runs_in(&mut panel, 5), 0);", 5),
            // The guard, or one of the two, is dropped before the count.
            ("let _ = crate::testing::steady_inputs();\nassert_eq!(runs_in(&mut panel, 5), 0);", 5),
            ("let _: SteadyInputs = steady_inputs();\nassert_eq!(runs_in(&mut panel, 5), 0);", 5),
            ("let _ = &consume(steady_inputs());\nassert_eq!(runs_in(&mut panel, 5), 0);", 5),
            ("let _fonts = steady_fonts(FontDb::global());\nlet _ = steady_plugins();\nassert_eq!(runs_in(&mut panel, 5), 0);", 6),
        ] {
            assert_eq!(viewed(CANVAS, &format!("{PANEL}\n{count}"), VIEW), [line], "{count}");
        }
    }

    #[test]
    fn a_count_of_a_views_runs_after_a_wait_and_other_names_pass() {
        let idle = "let mut panel = docked();\nassert_eq!(count_in(&mut panel, 5), 0);";
        let steady = VIEW.replace(", draw);", ", draw).steady();");
        assert_ne!(steady, VIEW, "the helper holds the fonts");
        assert!(viewed(CANVAS, idle, &steady).is_empty());
        for body in [
            format!("let _steady = crate::testing::steady_inputs();\n{PANEL}\nassert_eq!(runs_in(&mut panel, 5), 0);"),
            format!("let _ = &crate::testing::steady_inputs();\n{PANEL}\nassert_eq!(runs_in(&mut panel, 5), 0);"),
            format!("let _: &SteadyInputs = &steady_inputs();\n{PANEL}\nassert_eq!(runs_in(&mut panel, 5), 0);"),
            format!("let runs = || BAR_RUNS.with(Cell::get);\n{PANEL}\nlet panel = panel.steady();\nassert_eq!(runs(), 0);"),
            format!("if !in_own_process(\"t\") {{\nreturn;\n}}\n{PANEL}\nFontDb::global().family_list();\nassert_eq!(runs_in(&mut panel, 5), 0);"),
            format!("if in_own_process(\"t\") {{\n{PANEL}\nFontDb::global().family_list();\nassert_eq!(runs_in(&mut panel, 5), 0);\n}}"),
            format!("let _held = (steady_fonts(FontDb::global()), steady_plugins());\n{PANEL}\nassert_eq!(runs_in(&mut panel, 5), 0);"),
            format!("{PANEL}\nBAR_RUNS.with(|n| n.set(0));\ncount_run();\nassert!(list.len() < MAX_RUNS);"),
            format!("{PANEL}\nassert_eq!(BAR_RUNS_SEEN.get(), 0);\nassert_eq!(line.runs(), 2);"),
            format!("{PANEL}\nassert_eq!(stringify!(BAR_RUNS.get()), text());"),
            // The test counts the runs of a view of its own.
            format!("thread_local! {{\nstatic RUNS: Cell<u32> = const {{ Cell::new(0) }};\n}}\n{PANEL}\nassert_eq!(RUNS.get(), 0);"),
            // A function of another file makes the app, and waits or not.
            "let mut panel = panel(\"color\");\nassert_eq!(runs_in(&mut panel, 5), 0);".to_owned(),
        ] {
            assert!(viewed(CANVAS, &body, VIEW).is_empty(), "{body}");
        }
        assert!(viewed("crates/tools/src/circle/tests.rs", idle, VIEW).is_empty(), "a crate without the app");
    }

    /// Functions of a test file that send events of the pointer and ask for the box of the object under it.
    const POINTER: &str = "fn send(app: &mut App, kinds: &[PointerKind], at: Point) {\nfor kind in kinds {\ndispatch(app, *kind, at);\n}\n}\n\
        fn outline_box(app: &mut App, at: Point) -> Option<Rect> {\nhover_target(app, at).map(|h| h.bounds())\n}\n";

    /// The lines of the hits in a test with `body` in the file at `path`, which has the functions of [`POINTER`] and `more`.
    fn hovered(path: &str, body: &str, more: &str) -> Vec<usize> {
        let src = format!("#[test]\nfn t() {{\nlet mut app = blank();\n{body}\n}}\n{POINTER}{more}");
        lint_file(path, &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "font-scan").map(|h| h.line).collect()
    }

    const CANVAS: &str = "crates/ui-egui/src/canvas/selection/tests.rs";

    #[test]
    fn a_question_after_a_move_without_a_wait_for_the_fonts_is_found() {
        let sent = "send(&mut app, &[vectorcraft_tools::PointerKind::Move], at);\nassert!(outline_box(&mut app, at).is_some());";
        assert_eq!(hovered(CANVAS, sent, ""), [4]);
        for (body, line) in [
            (
                "let hover_box = |app: &mut App, at: Point| {\nsend(app, &[Move], at);\noutline_box(app, at)\n};\nassert!(hover_box(&mut app, at).is_some());",
                5,
            ),
            ("send(&mut app, &[PointerKind::Move], at);\nFontDb::global().wait_for_installed();\nassert!(outline_box(&mut app, at).is_some());", 4),
            ("canvas_frame(&mut app, vec![egui::Event::PointerMoved(at)]);\nassert!(app.session.hover_object(at, mods, view).is_some());", 4),
            (
                "let hovered = |app: &mut App| outline_box(app, at).is_some();\nsend(&mut app, &[PointerKind::Move], at);\nassert!(hovered(&mut app));",
                5,
            ),
            // A move that the test sends after it compared one, or while it compares something else.
            (
                "assert!(matches!(kind, PointerKind::Move));\nsend(&mut app, &[PointerKind::Move], at);\nassert!(outline_box(&mut app, at).is_some());",
                5,
            ),
            ("assert!(matches!(sent(&mut app, PointerKind::Move), Some(_)));\nassert!(outline_box(&mut app, at).is_some());", 4),
            ("assert_eq!(sent(&mut app, PointerKind::Move), 1);\nassert!(outline_box(&mut app, at).is_some());", 4),
            ("match kind {\nKind::Mouse => send(&mut app, &[PointerKind::Move], at),\n_ => {}\n}\nassert!(outline_box(&mut app, at).is_some());", 5),
        ] {
            assert_eq!(hovered(CANVAS, body, ""), [line], "{body}");
        }
        let helper = "fn after_move(app: &mut App, at: Point) -> Option<Rect> {\nsend(app, &[PointerKind::Move], at);\noutline_box(app, at)\n}\n";
        let asked = "app.select_tool(\"rotate\");\nassert!(after_move(&mut app, at).is_some());";
        assert_eq!(hovered(CANVAS, asked, helper), [5]);
        let again = helper.replace("send(", "if app.is_busy() {\nafter_move(app, at);\n}\nsend(");
        assert_eq!(hovered(CANVAS, asked, &again), [5], "a function that calls itself");
        let sends = "fn move_to(app: &mut App, at: Point) {\nsend(app, &[PointerKind::Move], at);\n}\n";
        let after_move = helper.replace("send(app, &[PointerKind::Move], at);", "move_to(app, at);");
        assert_eq!(hovered(CANVAS, asked, &format!("{sends}{after_move}")), [5], "a move through two functions");
        let late = after_move.replace("outline_box(", "FontDb::global().wait_for_installed();\noutline_box(");
        assert_eq!(hovered(CANVAS, asked, &format!("{sends}{late}")), [5], "a wait after the move");
        let early = after_move.replace("move_to(", "FontDb::global().wait_for_installed();\nmove_to(");
        assert!(hovered(CANVAS, asked, &format!("{sends}{early}")).is_empty(), "a wait before the move");
        let takes = format!("{sends}fn forward<T>(app: &mut App, at: Point, seen: T) -> T {{\nmove_to(app, at);\nseen\n}}\n");
        assert_eq!(
            hovered(CANVAS, "forward(&mut app, at, |app: &mut App| outline_box(app, at))(&mut app);", &takes),
            [4],
            "a closure that runs later"
        );
        assert!(hovered(CANVAS, "forward(&mut app, at, outline_box(&mut app, at));", &takes).is_empty(), "a question before the move");
    }

    #[test]
    fn a_change_to_a_function_that_leads_to_the_question_counts() {
        let body = "send(&mut app, &[PointerKind::Move], at);\nother();\nassert!(shown(&mut app, at));";
        let more = "fn shown(app: &mut App, at: Point) -> bool {\noutline_box(app, at).is_some()\n}\nfn other() {\nstep();\n}\n";
        let src = format!("#[test]\nfn t() {{\nlet mut app = blank();\n{body}\n}}\n{POINTER}{more}");
        let hits: Vec<_> = lint_file(CANVAS, &src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "font-scan").collect();
        assert_eq!(hits.iter().map(|h| h.line).collect::<Vec<_>>(), [4]);
        let counted: Vec<usize> = (13..=21).filter(|&line| touches(&hits[0], Some(&[line].into()))).collect();
        assert_eq!(counted, [13, 14, 15, 16, 17, 18], "`outline_box` and `shown`, and not `other`");
    }

    #[test]
    fn a_question_after_a_wait_or_without_a_move_passes() {
        let waits = "fn after_move(app: &mut App, at: Point) -> Option<Rect> {\nvectorcraft_text::FontDb::global().wait_for_installed();\nsend(app, &[PointerKind::Move], at);\noutline_box(app, at)\n}\n";
        assert!(hovered(CANVAS, "assert!(after_move(&mut app, at).is_some());", waits).is_empty());
        for body in [
            "FontDb::global().wait_for_installed();\nsend(&mut app, &[PointerKind::Move], at);\nassert!(outline_box(&mut app, at).is_some());",
            "use vectorcraft_tools::PointerKind::{Down, Move};\nFontDb::global().wait_for_installed();\nsend(&mut app, &[Move], at);\nassert!(outline_box(&mut app, at).is_some());",
            "assert!(outline_box(&mut app, at).is_some());",
            "send(&mut app, &[PointerKind::Move], at);\nassert!(app.session.active().is_some());",
            "assert!(outline_box(&mut app, at).is_none());\nsend(&mut app, &[PointerKind::Move], at);\nassert!(app.session.active().is_some());",
            "app.run_tool(Tool::Move);\nassert!(outline_box(&mut app, at).is_some());",
            // The test compares an event with a move, and sends none.
            "assert!(matches!(event.kind, PointerKind::Move));\nassert!(outline_box(&mut app, at).is_some());",
            "assert!(matches!(events.last(), Some(Event::PointerMoved(_))));\nassert!(outline_box(&mut app, at).is_some());",
            "assert!(event.kind == PointerKind::Move);\nassert!(outline_box(&mut app, at).is_some());",
            "assert!(PointerKind::Move != event.kind);\nassert!(outline_box(&mut app, at).is_some());",
            "assert_eq!(kinds.last(), Some(&PointerKind::Move));\nassert!(outline_box(&mut app, at).is_some());",
            "if let Some(Event::PointerMoved(to)) = events.last() {\nassert!(outline_box(&mut app, *to).is_some());\n}",
            "match event.kind {\nPointerKind::Down | PointerKind::Move => {}\n_ => panic!(),\n}\nassert!(outline_box(&mut app, at).is_some());",
        ] {
            assert!(hovered(CANVAS, body, "").is_empty(), "{body}");
        }
        let sent = "send(&mut app, &[PointerKind::Move], at);\nassert!(outline_box(&mut app, at).is_some());";
        assert!(hovered("crates/tools/src/circle/tests.rs", sent, "").is_empty(), "a tool without an app");
    }

    #[test]
    fn a_reason_allows_the_count_and_a_bare_hit_fails_the_run() {
        let src = format!("fn other() {{}}\n#[test]\nfn t() {{\nlet mut app = app();\n{COUNTED}\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "font-scan").unwrap();
        assert!(touches(hit, Some(&[4].into())), "the line that makes the app");
        assert!(!touches(hit, Some(&[1].into())), "another function");
        let made = src.replace("fn other() {}", "fn app() -> App { App::new() }");
        let hits = lint_file("crates/x/src/tests.rs", &made, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "font-scan").unwrap();
        assert!(touches(hit, Some(&[1].into())), "a function that runs before the count, where a wait can go missing");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("font-scan") && failed.contains("family_list()"), "{failed}");
        let allowed = src.replace("let before", "// test-lint: allow font-scan no fonts are read\nlet before");
        assert_eq!(found(&allowed), []);
    }
}
