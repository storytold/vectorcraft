//! The `thread-limit` rule: a test sets a limit of its own thread, then calls code that does its work
//! on another thread.
//!
//! A limit such as `TEST_MAX_OBJECTS` is a `thread_local!` that tests lower. `import_with_report`
//! reads the file on a thread with a deep stack (`with_deep_stack`), where the limit still has its
//! usual value, so the test runs without the limit it is about. `crate::import::read` does the same work
//! on the thread that asks. A counter of the thread is the same: it stays 0 whatever the other thread
//! does.
//!
//! The rule reads the `static`s of each `thread_local!` that only test builds have. It follows them in
//! test code from where one is set to where it is restored, or to its last use, and from one read of a
//! counter to the next. It reports a call there that goes to another thread:
//!
//! - `with_deep_stack` and the `with_stack` of `crates/testkit`;
//! - a function of the crate that calls `with_deep_stack`, or that only gives what such a function of
//!   its file gives;
//! - a function or a closure of the test's file that calls one of these.
//!
//! A function that sets the limit and runs a closure it is given counts too, at the calls that give it
//! one of these calls in that closure. A closure or a function of the test's file comes before such a function
//! of another file with the same name. The body of a closure or a nested function counts where it runs, not
//! where it is written.
//!
//! The rule leaves out a function that is in another folder of the crate than the limit, as reading a
//! file (`src/import`) does not come to a limit of writing one (`src/export`), and one that calls
//! `with_deep_stack` in a loop, which does a part of the work on the thread that asks. It does not follow
//! the helpers of other test files, methods, a limit that a guard value sets, and threads that the code
//! under test starts in another way.

use std::cell::LazyCell;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use super::flow::{
    Callable, Source, Span, arguments, callables, called, holder, import_lines, is_method, locals, path_start, runs, source, unborrowed, unnamed,
    value_of, value_runs,
};
use super::name_scopes::binders;
use super::shared_process::Scope;
use super::{
    File, Hit, Rule, calls_at, closure_body_start, closure_param_patterns, closure_params_end, crate_of, in_regions, is_ident, is_test_file, mask,
    matching, norm, parallel, skip_ws, statement_end, test_regions, tests_in, words,
};

/// The functions that run a closure on a thread of its own.
const DEEP: &[&str] = &["with_deep_stack", "with_stack"];

/// How many functions of the test's file a call is followed through, and how many closures around it.
const STEPS: usize = 4;

/// The `thread_local!` values by name.
type Limits = BTreeMap<String, Limit>;

#[derive(Default)]
struct Limit {
    /// The folder of the crate that it is in ([`folder`]).
    folder: String,
    /// The type and the value that its declaration gives it.
    declared: String,
}

/// A function that sets a limit while it runs a closure it is given.
#[derive(Default)]
struct Scoped {
    /// The folder of the limit.
    folder: String,
    /// The indexes of the parameters it runs then.
    runs: Vec<usize>,
}

/// What the rule knows of each crate ([`crate_of`]).
pub type Threads = HashMap<String, Known>;

#[derive(Default)]
pub struct Known {
    /// The `thread_local!` values that only test builds have.
    limits: Limits,
    /// The functions that do their work on another thread, each with the folder of the crate that it is in.
    entries: BTreeMap<String, String>,
    /// The functions that set one of the limits while they run a closure they are given.
    scoped: BTreeMap<String, Scoped>,
    /// The other functions with the name of one of `entries`, each as `module::name`.
    others: HashSet<String>,
}

/// The limits and the functions of the crates that `files` belong to.
pub(super) fn threads(files: &[(String, String)]) -> Threads {
    let mut found = Threads::new();
    let read = parallel::map(files, |(path, src)| {
        let deep = !is_test_file(path) && DEEP.iter().any(|name| src.contains(name));
        if !deep && !src.contains("thread_local!") {
            return (vec![], vec![]);
        }
        let m = mask(src);
        let limits = limits(path, &m);
        (limits, if deep { entries(path, &m) } else { vec![] })
    });
    for ((path, _), (limits, entries)) in files.iter().zip(read) {
        let known = found.entry(crate_of(path)).or_default();
        for (name, declared) in limits {
            let own = known.limits.entry(name).or_default();
            own.folder = folder(path);
            // Another file can declare one of the same name.
            own.declared.push_str(&declared);
        }
        known.entries.extend(entries.into_iter().map(|name| (name, folder(path))));
    }
    // A crate without a limit has nothing to report.
    found.retain(|_, known| !known.limits.is_empty());
    let more = parallel::map(files, |(path, src)| {
        let Some(known) = found.get(&crate_of(path)) else { return (vec![], vec![]) };
        let limited = known.limits.keys().any(|name| src.contains(name.as_str()));
        let same = |name: &String| known.entries.contains_key(name);
        if !limited && (is_test_file(path) || !known.entries.keys().any(|name| src.contains(&format!("fn {name}")))) {
            return (vec![], vec![]);
        }
        let m = mask(src);
        let all = callables(&m);
        let own = entries(path, &m);
        let other = all.iter().filter(|c| c.scope.is_none() && same(&c.name) && !own.contains(&c.name) && !is_method(c));
        let others = other.map(|c| format!("{}::{}", module(path), c.name)).collect();
        (scoped(&m, &all, &known.limits).into_iter().map(|(own, scoped)| (all[own].name.clone(), scoped)).collect(), others)
    });
    for ((path, _), (scoped, others)) in files.iter().zip(more) {
        if let Some(known) = found.get_mut(&crate_of(path)) {
            for (name, Scoped { folder, runs }) in scoped {
                let own = known.scoped.entry(name).or_default();
                own.folder = folder;
                own.runs.extend(runs);
            }
            known.others.extend(others);
        }
    }
    found
}

/// The folder of the crate's source that the file `path` is in: `import` for `crates/pdf/src/import/entry.rs`.
/// Empty for a file in `src` itself.
fn folder(path: &str) -> String {
    let inside = path.split_once("/src/").and_then(|(_, inside)| inside.split_once('/'));
    inside.map_or(String::new(), |(folder, _)| folder.to_owned())
}

/// The name of the module that the file `path` holds.
fn module(path: &str) -> &str {
    let path = path.strip_suffix(".rs").unwrap_or(path);
    path.strip_suffix("/mod").unwrap_or(path).rsplit('/').next().unwrap_or_default()
}

/// The names of the `static`s in the `thread_local!` blocks of test code, each with the rest of its
/// declaration.
fn limits(path: &str, m: &[u8]) -> Vec<(String, String)> {
    let regions = test_regions(path, m, &tests_in(m));
    let mut names = vec![];
    for at in words(m, b"thread_local", 0, m.len()).into_iter().filter(|&at| in_regions(&regions, at)) {
        let bang = skip_ws(m, at + "thread_local".len());
        let Some(close) = (m.get(bang) == Some(&b'!')).then(|| matching(m, skip_ws(m, bang + 1))).flatten() else { continue };
        names.extend(words(m, b"static", bang, close).into_iter().map(|at| {
            let from = skip_ws(m, at + "static".len());
            let end = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
            let text = |from: usize, to: usize| String::from_utf8_lossy(&m[from..to]).into_owned();
            (text(from, end), text(end, statement_end(m, end).clamp(end, close)))
        }));
    }
    names
}

/// The functions of a file that hand their work to [`DEEP`], and those that only give what one of them
/// gives (`import_with_report(…).map(|r| r.document)`). A function with a loop is left out: it goes back
/// and forth between the two threads.
fn entries(path: &str, m: &[u8]) -> Vec<String> {
    let tests = test_regions(path, m, &tests_in(m));
    let all: Vec<Callable> = callables(m).into_iter().filter(|c| c.scope.is_none() && !in_regions(&tests, c.body.0) && !is_method(c)).collect();
    let direct = |c: &&Callable| goes_deep(m, c) && !loops(m, c);
    let mut found: Vec<String> = all.iter().filter(direct).map(|c| c.name.clone()).collect();
    loop {
        let gives = |c: &&Callable| {
            let Some(value) = value_of(m, c).filter(|_| !found.contains(&c.name)) else { return false };
            let (from, to) = unborrowed(m, value);
            calls_at(m, from, to).into_iter().any(|(at, name, method)| !method && path_start(m, at) == from && found.contains(&name))
        };
        let more: Vec<String> = all.iter().filter(gives).map(|c| c.name.clone()).collect();
        if more.is_empty() {
            return found;
        }
        found.extend(more);
    }
}

/// Whether the body calls one of [`DEEP`].
fn goes_deep(m: &[u8], c: &Callable) -> bool {
    calls_at(m, c.body.0, c.body.1).iter().any(|(_, name, method)| !method && DEEP.contains(&name.as_str()))
}

fn loops(m: &[u8], c: &Callable) -> bool {
    [&b"loop"[..], b"while", b"for"].iter().any(|word| !words(m, word, c.body.0, c.body.1).is_empty())
}

/// The functions and closures that run a parameter of theirs (`f()`), or give it to something that can
/// (`each(f)`), while one of `limits` is set, as indexes in `all`.
fn scoped(m: &[u8], all: &[Callable], limits: &Limits) -> Vec<(usize, Scoped)> {
    let mut found = vec![];
    for (limit, _, (from, to)) in spans(m, all, limits) {
        let Some(own) = holder(all, from) else { continue };
        let called = calls_at(m, from, to).into_iter().filter(|(_, _, method)| !method).map(|(_, name, _)| name);
        // The statement that sets the limit reads the value of it, and so does the setter that ends the code.
        let given = values(m, (statement_end(m, from).min(to), to)).into_iter().filter(|(at, name)| at + name.len() < to).map(|(_, name)| name);
        let runs: Vec<usize> = called.chain(given).filter_map(|name| all[own].params.iter().position(|param| *param == name)).collect();
        if !runs.is_empty() {
            found.push((own, Scoped { folder: limits[&limit].folder.clone(), runs }));
        }
    }
    found
}

/// What a mention of a limit does.
enum Use {
    /// It gives the limit a value of the test.
    Set,
    /// It gives the limit back the value from before.
    Restore,
    Read,
}

/// The expression, or what the block that it is ends with: the `n` of `{ let n = 1; n }`.
fn last_value(m: &[u8], value: Span) -> Span {
    let (mut from, mut to) = unborrowed(m, value);
    while m[from..to].starts_with(b"{") && matching(m, from).is_some_and(|close| close + 1 == to) {
        (from, to) = (from + 1, to - 1);
        let mut end = statement_end(&m[..to], from);
        while end < to {
            from = end + 1;
            end = statement_end(&m[..to], from);
        }
        from = skip_ws(m, from).min(to);
        // An `if` or a loop can stand before the value without a `;`.
        while let Some(next) = after_block(m, (from, to))
            && next < to
            && (is_ident(m[next]) || matches!(m[next], b'{' | b'(' | b'*' | b'&' | b'|'))
        {
            from = next;
        }
        (from, to) = unborrowed(m, (from, to));
    }
    (from, to)
}

/// Where the code after the `if`, the `match`, the loop or the block that the code starts with begins, each `else`
/// of an `if` included.
fn after_block(m: &[u8], (from, to): Span) -> Option<usize> {
    let word = &m[from..from + m[from..to].iter().take_while(|&&c| is_ident(c)).count()];
    if !matches!(word, b"if" | b"match" | b"for" | b"while" | b"loop" | b"unsafe") && !m[from..to].starts_with(b"{") {
        return None;
    }
    let mut at = from;
    loop {
        while at < to && m[at] != b'{' {
            at = if matches!(m[at], b'(' | b'[') { matching(m, at)? + 1 } else { at + 1 };
        }
        let close = matching(m, at).filter(|&close| close < to)?;
        let next = skip_ws(m, close + 1).min(to);
        // `if let Row { n } = row {` and `for Row { n } in rows {`
        let pattern = m[next..to].starts_with(b"=") || words(m, b"in", next, to).first() == Some(&next);
        if !pattern && words(m, b"else", next, to).first() != Some(&next) {
            return Some(next);
        }
        at = next;
    }
}

/// The closure that is the value of `argument`, or that a block there ends with (`{ let n = 1; || read(n) }`),
/// each also in parentheses. The code before it in the block, and any other argument, runs on the thread that
/// makes the call.
fn given_closure(m: &[u8], argument: Span) -> Option<Span> {
    let (from, to) = last_value(m, argument);
    // A loop or an `if` can stand before the closure without a `;`.
    let starts = |before: &[u8]| before.is_empty() || before.ends_with(b"}");
    let mut pipe = from;
    while pipe < to && m[pipe] != b'|' {
        if !matches!(m[pipe], b'(' | b'[' | b'{') {
            pipe += 1;
            continue;
        }
        let close = matching(m, pipe)?;
        if m[pipe] == b'(' && close + 1 == to && starts(m[from..pipe].trim_ascii_end()) {
            return given_closure(m, (pipe + 1, close));
        }
        pipe = close + 1;
    }
    let head = m[from..pipe.min(to)].trim_ascii_end();
    let before = head.strip_suffix(b"move").unwrap_or(head).trim_ascii_end();
    (pipe < to && starts(before)).then_some((from + before.len(), to))
}

/// The code that runs while a limit of the test is in effect, or between two reads of a counter, with the
/// name of the limit and the place of the mention that starts it.
fn spans(m: &[u8], all: &[Callable], limits: &Limits) -> Vec<(String, usize, Span)> {
    let mut found = vec![];
    // What runs on a thread of its own.
    let deep = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| !method && DEEP.contains(&name.as_str()));
    let deep: Vec<Span> = deep.flat_map(|(at, ..)| arguments(m, at)).filter_map(|argument| given_closure(m, argument)).collect();
    for (name, limit) in limits {
        // The uses in each body, in order, each with where the code after it starts.
        let mut uses: BTreeMap<Span, Vec<(usize, Use, usize)>> = BTreeMap::new();
        for at in words(m, name.as_bytes(), 0, m.len()) {
            if let (Some(own), Some((used, from))) = (holder(all, at), used(m, all, (name, limit), at)) {
                let own = all[own].body;
                let apart = deep.iter().copied().filter(|span| own.0 <= span.0 && span.0 <= at && at < span.1).max();
                uses.entry(apart.unwrap_or(own)).or_default().push((at, used, from));
            }
        }
        for (body, uses) in uses {
            for (i, (first, used, from)) in uses.iter().enumerate() {
                // The value that a line sets can read the one from before (`N.set(N.get() - 1)`).
                let mut later = uses[i + 1..].iter().filter(|(at, ..)| at > from).peekable();
                let end = match used {
                    Use::Restore => continue,
                    Use::Set => {
                        let next = later.clone().find(|(_, used, _)| !matches!(used, Use::Read));
                        next.or(later.last()).map_or(body.1, |&(.., from)| from)
                    }
                    Use::Read => match later.peek() {
                        Some(&&(at, Use::Read, _)) => at,
                        _ => continue,
                    },
                };
                found.push((name.clone(), *first, (*from, end)));
            }
        }
    }
    found.sort_by_key(|&(_, at, _)| at);
    found
}

/// What the mention of the limit `name` at `at` does: `N.set(1)`, `N.with(|n| n.replace(1))`, `N.get()`, and
/// where the code after it starts. The value that a setter is given is worked out before the limit changes.
/// `None` for an import, the declaration and a borrow.
fn used(m: &[u8], all: &[Callable], (name, limit): (&str, &Limit), at: usize) -> Option<(Use, usize)> {
    let dot = skip_ws(m, at + name.len());
    let method = skip_ws(m, dot + 1);
    if m.get(dot) != Some(&b'.') {
        return None;
    }
    let sets = |method: &str| matches!(method, "set" | "replace" | "replace_with" | "swap" | "take" | "update" | "borrow_mut" | "with_borrow_mut");
    let end = method + m[method..].iter().take_while(|&&c| is_ident(c)).count();
    let own = String::from_utf8_lossy(&m[method..end]).into_owned();
    let set = if sets(&own) {
        method
    } else if own == "with" {
        let (from, to) = arguments(m, method).first().copied()?;
        match calls_at(m, from, to).into_iter().find(|(_, name, method)| *method && sets(name)) {
            Some((at, ..)) => at,
            None => return Some((Use::Read, at)),
        }
    } else {
        return matches!(own.as_str(), "get" | "with_borrow").then_some((Use::Read, at));
    };
    let Some(&value) = arguments(m, set).first() else { return Some((Use::Set, at)) };
    // The closure of `with_borrow_mut` sets the limit itself.
    let after = if m[set..].starts_with(b"with_borrow_mut") { at } else { value.1 };
    let text = norm(&m[value.0..value.1]);
    let last = text.rsplit("::").next().unwrap_or_default();
    // `None`, the constant that the limit is declared with (`MAX_OBJECTS`), a field of a guard (`self.0`), or a
    // local with the value from before.
    let constant = last.bytes().any(|c| c.is_ascii_uppercase())
        && last.bytes().all(|c| is_ident(c) && !c.is_ascii_lowercase())
        && !words(limit.declared.as_bytes(), last.as_bytes(), 0, limit.declared.len()).is_empty();
    let field = text.strip_prefix("self.").map(|field| field.strip_suffix(".clone()").or(field.strip_suffix(".take()")).unwrap_or(field));
    let field = field.is_some_and(|field| field.bytes().all(|c| is_ident(c) || c == b'.'));
    let before = || words(m, name.as_bytes(), value.0, value.1).is_empty() && prior(m, all, name, value, 0);
    let restores = text == "None" || constant || field || before();
    Some((if restores { Use::Restore } else { Use::Set }, after))
}

/// Whether the expression is the value that `own` had, unchanged: `N.get()`, `N.replace(1)`, `N.with(|n| n.get())`,
/// or a local with one of these. `own` is a limit, or the parameter of the closure that reads one. A value that is
/// worked out from it (`N.get() - 1`) is a limit of the test.
fn prior(m: &[u8], all: &[Callable], own: &str, value: Span, steps: usize) -> bool {
    if steps > STEPS {
        return false;
    }
    let (mut from, to) = last_value(m, value);
    // `|n| *n.borrow()`
    while from < to && m[from] == b'*' {
        from = skip_ws(m, from + 1).min(to);
    }
    if m[from..to].starts_with(b"(") && matching(m, from).is_some_and(|close| close + 1 == to) {
        return prior(m, all, own, (from + 1, to - 1), steps + 1);
    }
    let mut at = from + m[from..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
    let path = String::from_utf8_lossy(&m[from..at]).into_owned();
    let last = path.rsplit("::").next().unwrap_or_default();
    match last {
        "" => return false,
        // The branches are not told apart.
        "if" | "match" => return !words(m, own.as_bytes(), from, to).is_empty(),
        _ => {}
    }
    // `|n| std::mem::replace(n, 1)`
    if matches!(last, "replace" | "take") && m[at..to].starts_with(b"(") {
        let whole = matching(m, at).is_some_and(|close| close + 1 == to);
        return whole && arguments(m, at - last.len()).first().is_some_and(|&first| prior(m, all, own, first, steps + 1));
    }
    let named = match source(m, all, &path, from) {
        Some(Source::Let(value)) => prior(m, all, own, value, steps + 1),
        _ => last == own,
    };
    if !named {
        return false;
    }
    // What the closure of a `with` gives, or the function there: `N.with(Cell::get)`.
    let given = |argument: Span| match given_closure(m, argument) {
        Some((open, close)) => {
            let pipe = open + m[open..close].iter().take_while(|&&c| c != b'|').count();
            let Some(end) = closure_params_end(m, pipe, close) else { return false };
            let list = String::from_utf8_lossy(&m[pipe + 1..end]);
            // `|&n| n` and `|mut n| n`
            let name = |param: &&str| param.trim().trim_start_matches('&').trim_start().trim_start_matches("mut ").trim_start().to_owned();
            let param = &closure_param_patterns(&list).first().map(name).unwrap_or_default();
            prior(m, all, param, (closure_body_start(m, end, close), close), steps + 1)
        }
        None => matches!(norm(&m[argument.0..argument.1]).rsplit("::").next(), Some("get" | "take" | "clone" | "to_owned" | "to_vec" | "to_string")),
    };
    // Each method gives the value of the one before it.
    while at < to {
        let method = skip_ws(m, skip_ws(m, at) + 1);
        let end = method + m[method..].iter().take_while(|&&c| is_ident(c)).count();
        let Some(close) = matching(m, end).filter(|&close| m[skip_ws(m, at)] == b'.' && m[end] == b'(' && close < to) else { return false };
        let copies = matches!(&m[method..end], b"clone" | b"cloned" | b"copied" | b"to_owned" | b"to_vec" | b"to_string");
        let keeps = match &m[method..end] {
            _ if copies => true,
            b"get" | b"replace" | b"replace_with" | b"take" | b"borrow" | b"borrow_mut" => true,
            b"with" | b"with_borrow" | b"with_borrow_mut" => arguments(m, method).first().copied().is_some_and(given),
            _ => false,
        };
        if !keeps {
            return false;
        }
        at = close + 1;
    }
    true
}

pub(super) fn hits(file: &File, threads: &Threads) -> Vec<Hit> {
    let m = &file.m;
    let Some(known) = threads.get(&crate_of(file.path)) else { return vec![] };
    if !known.limits.keys().chain(known.scoped.keys()).any(|name| !words(m, name.as_bytes(), 0, m.len()).is_empty()) {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    let mut report = |first: usize, span: Span, limit: &str, folder: &str| {
        let Some(Away { at, name, through, uses }) = goes_away(file, &all, known, folder, span, 0) else { return };
        let note = format!("{limit} holds on this thread, and `{name}` does its work on another one");
        let mut hit = file.hit(at, Rule::ThreadLimit, file.test_at(at), note);
        (hit.first, hit.last) = (file.lines.of(first), file.lines.of(span.1).max(hit.line));
        let leads = through.iter().map(|&own| all[own].span).chain(uses);
        hit.gates.extend(leads.flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to)));
        let code: Vec<Span> = through.iter().map(|&own| all[own].body).chain([span]).collect();
        hit.gates.extend(import_lines(file, m, &all, &code, &|at, code| happens(file, &all, at, code, 0)));
        hits.push(hit);
    };
    for (name, first, span) in spans(m, &all, &known.limits).into_iter().filter(|&(_, first, _)| in_regions(&file.regions, first)) {
        report(first, span, &format!("`{name}`"), &known.limits[&name].folder);
    }
    let here = LazyCell::new(|| scoped(m, &all, &known.limits));
    for (at, name, method) in calls_at(m, 0, m.len()) {
        let Some(scoped) = known.scoped.get(&name).filter(|_| !method && in_regions(&file.regions, at)) else { continue };
        if m[..at].trim_ascii_end().ends_with(b"fn") {
            continue;
        }
        // A closure or a function of this file with the name of a function of another file that sets the limit.
        let own = called(file, &all, &name, at);
        if !own.is_empty() && !here.iter().any(|(sets, _)| own.contains(sets)) {
            continue;
        }
        // The other arguments are read before the function sets the limit.
        for (_, span) in arguments(m, at).into_iter().enumerate().filter(|(i, _)| scoped.runs.contains(i)) {
            report(span.0, span, &format!("the limit of `{name}`"), &scoped.folder);
        }
    }
    hits.sort();
    hits.dedup_by(|a, b| a.line == b.line);
    hits
}

/// A call that goes to another thread.
struct Away {
    at: usize,
    name: String,
    /// The functions of the file that lead there, as indexes in `all`.
    through: Vec<usize>,
    /// The `use` statements that lead the last of them, or the call itself, to the function of the crate.
    uses: BTreeSet<Span>,
}

/// The first call in the code that goes to another thread. The limit is in `limit_folder`.
fn goes_away(file: &File, all: &[Callable], known: &Known, limit_folder: &str, (from, to): Span, steps: usize) -> Option<Away> {
    let m = &file.m;
    // The functions of the file that the name at `at` leads through.
    let through = |name: &str, at: usize, helpers: Vec<usize>| {
        helpers.into_iter().find_map(|own| {
            let Callable { body, span, .. } = &all[own];
            // Not the function around the code itself, nor one that goes back and forth.
            let followed = steps < STEPS && !(span.0 <= at && at <= body.1) && !(loops(m, &all[own]) && goes_deep(m, &all[own]));
            let Away { mut through, uses, .. } = followed.then(|| goes_away(file, all, known, limit_folder, *body, steps + 1)).flatten()?;
            through.push(own);
            Some(Away { at, name: name.to_owned(), through, uses })
        })
    };
    let leads = |(at, name, _): (usize, String, bool)| {
        let helpers = called(file, all, &name, at);
        if !helpers.is_empty() {
            return through(&name, at, helpers);
        }
        if DEEP.contains(&name.as_str()) {
            return Some(Away { at, name, through: vec![], uses: BTreeSet::new() });
        }
        if !known.entries.contains_key(&name) {
            return None;
        }
        // `use crate::import::inner::open;` names another function than the entry `open`.
        let path = format!("{}{name}", String::from_utf8_lossy(&m[path_start(m, at)..at]));
        let scope = Scope::of_functions(file, &name);
        let led = scope.leads_to(file, &path, at).unwrap_or_else(|| path.split("::").map(str::to_owned).collect());
        let (own, modules) = led.split_last()?;
        let module = modules.last().map_or("", String::as_str);
        // `Kit::import(…)` is a function of a type, and `import::import(…)` can be another function.
        let other = module.starts_with(|c: char| c.is_ascii_uppercase()) || known.others.contains(&format!("{module}::{own}"));
        // Reading a file (`src/import`) does not come to a limit of writing one (`src/export`).
        let reaches = |folder: &String| folder.is_empty() || limit_folder.is_empty() || folder == limit_folder;
        let away = !other && known.entries.get(own).is_some_and(reaches);
        away.then(|| Away { at, uses: scope.led_by(file, &path, at), name, through: vec![] })
    };
    let calls = calls_at(m, from, to).into_iter().filter(|(_, _, method)| !method);
    let call = calls.filter_map(leads).find(|away| happens(file, all, away.at, (from, to), 0));
    // `each(later)` gives the closure or the function to something that can run it.
    let given = |(at, name): (usize, String)| {
        let runs = || value_runs(file, all, (at, at + name.len()), 0).into_iter().any(|run| happens(file, all, run, (from, to), 0));
        through(&name, at, called(file, all, &name, at)).filter(|_| runs())
    };
    call.or_else(|| values(m, (from, to)).into_iter().find_map(given))
}

/// The [`locals`] in the code whose value it uses: without the names that the pattern of a `let` or the parameters of a
/// closure bind.
fn values(m: &[u8], span: Span) -> Vec<(usize, String)> {
    let binders = binders(m);
    let declared = |name: &str, at: usize| binders.let_declares(name.as_bytes(), at) || binders.closure_declares(name.as_bytes(), at);
    locals(m, span).into_iter().filter(|(at, name)| !declared(name, *at)).collect()
}

/// Whether the code at `at` runs in the code `span`: for a closure or a function that is written there, where
/// it is called or given to something that can run it. A method counts where it is written.
fn happens(file: &File, all: &[Callable], at: usize, span: Span, steps: usize) -> bool {
    if steps > STEPS {
        return true;
    }
    // `drop` and the methods of other traits are called without their name.
    let method = |own: usize| is_method(&all[own]).then(|| vec![all[own].span.0]);
    let from = if let Some(own) = unnamed(&file.m, all, at).filter(|own| span.0 <= own.0) {
        value_runs(file, all, own, 0)
    } else if let Some(own) = holder(all, at).filter(|&own| span.0 <= all[own].span.0) {
        method(own).unwrap_or_else(|| runs(file, all, own))
    } else {
        return span.0 <= at && at <= span.1;
    };
    from.into_iter().any(|at| happens(file, all, at, span, steps + 1))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    /// The limits and the functions of a crate that reads files on a thread of its own.
    const ENTRY: &str = "const MAX: usize = 9;\n\
        #[cfg(test)]\nthread_local! {\n    pub(crate) static TEST_MAX: Cell<usize> = const { Cell::new(MAX) };\n    \
        pub(crate) static READS: Cell<usize> = const { Cell::new(0) };\n}\n\
        thread_local! {\n    static SHIPPED: Cell<usize> = const { Cell::new(0) };\n}\n\
        fn on_deep_stack(read: impl Fn() -> R + Sync) -> R {\n    check()?;\n    with_deep_stack(|| read())\n}\n\
        pub fn open_with(b: &[u8], n: u8) -> R {\n    // The thread has room.\n    on_deep_stack(|| read(b, n))\n}\n\
        pub fn open(b: &[u8]) -> D {\n    open_with(b, 0).map(|r| r.document)\n}\n\
        pub(crate) fn read(b: &[u8], n: u8) -> R {\n    inner(b)\n}\n\
        pub fn build(b: &[u8]) -> D {\n    let d = open(b);\n    finish(d)\n}\n\
        pub fn sample(b: &[u8]) -> D {\n    loop {\n        let r = with_deep_stack(|| read(b, 0));\n        load(r);\n    }\n}\n\
        #[cfg(test)]\npub(crate) fn within<T>(n: usize, f: impl FnOnce() -> T) -> T {\n    let old = TEST_MAX.replace(n);\n    \
        let out = f();\n    TEST_MAX.set(old);\n    out\n}\n";

    fn hits(body: &str) -> Vec<super::Hit> {
        let test = format!("#[test]\nfn t() {{\n    {body}\n}}\n");
        hits_in(&test)
    }

    fn hits_in(test: &str) -> Vec<super::Hit> {
        let inner = "pub(crate) fn open(b: &[u8]) -> D {\n    parse(b)\n}\n";
        let write = "#[cfg(test)]\nthread_local! {\n    pub(crate) static WRITES: Cell<usize> = const { Cell::new(0) };\n}\n";
        let files = [("import/entry", ENTRY), ("import/inner", inner), ("export/write", write), ("tests/a", test)];
        let files = files.map(|(name, src)| (format!("crates/x/src/{name}.rs"), src.to_owned()));
        let ctx = Ctx { threads: super::threads(&files), ..Ctx::default() };
        lint_file("crates/x/src/tests/a.rs", test, &ctx).into_iter().filter(|h| h.rule.id() == "thread-limit").collect()
    }

    #[test]
    fn a_limit_of_the_thread_before_a_call_that_works_on_another_is_found() {
        let found =
            hits("let old = crate::TEST_MAX.replace(2);\n    let r = open_with(&b, 1);\n    crate::TEST_MAX.set(old);\n    assert_eq!(r.n, 2);");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].first, found[0].last), (4, 3, 5));
        assert_eq!(found[0].note, "`TEST_MAX` holds on this thread, and `open_with` does its work on another one");
        assert!(finish(&found, 0, 1, "main").is_err());
        for call in [
            "crate::entry::open(&b)",
            "json!({\"n\":open(&b)})",
            "Kit{n:open(&b)}",
            "with_deep_stack(|| read(&b, 0))",
            "vectorcraft_testkit::with_stack(9, || read(&b, 0))",
        ] {
            assert_eq!(hits(&format!("TEST_MAX.with(|m| m.set(2));\n    let r = {call};\n    TEST_MAX.with(|m| m.set(MAX));")).len(), 1, "{call}");
        }
        for pass in ["crate::entry::read(&b, 0)", "inner::open(&b)", "Kit::open(&b)", "kit.open(&b)", "sample(&b)"] {
            assert_eq!(hits(&format!("let old = TEST_MAX.replace(2);\n    let r = {pass};\n    TEST_MAX.set(old);")), [], "{pass}");
        }
    }

    #[test]
    fn a_call_outside_the_limit_passes() {
        let around =
            "let whole = open(&b);\n    let old = TEST_MAX.replace(2);\n    let r = read(&b, 0);\n    TEST_MAX.set(old);\n    let after = open(&b);";
        assert_eq!(hits(around), []);
        assert_eq!(hits("TEST_MAX.set(1);\n    let r = read(&b, 0);\n    TEST_MAX.set(crate::MAX);\n    open(&b);"), []);
        // A second limit is set before the first is taken back.
        assert_eq!(hits("TEST_MAX.set(1);\n    read(&b, 0);\n    TEST_MAX.set(2);\n    open(&b);\n    TEST_MAX.set(MAX);").len(), 1);
        assert_eq!(hits("with_deep_stack(|| {\n        TEST_MAX.set(1);\n        read(&b, 0)\n    });"), []);
        assert_eq!(hits("SHIPPED.set(1);\n    open(&b);"), [], "not a value that tests alone have");
    }

    #[test]
    fn the_value_a_limit_is_set_to_is_worked_out_before_it() {
        let value = "{ let _ = open(&b); 2 }";
        for set in ["set(V)", "replace(V)", "with(|m| m.set(V))", "update(|_| V)"] {
            let set = format!("TEST_MAX.{};", set.replace('V', value));
            assert_eq!(hits(&format!("{set}\n    read(&b, 0);\n    TEST_MAX.set(MAX);")), [], "{set}");
            assert_eq!(hits(&format!("{set}\n    open(&b);\n    TEST_MAX.set(MAX);")).len(), 1, "{set}");
            // The limit from the line before still holds.
            assert_eq!(hits(&format!("TEST_MAX.set(1);\n    {set}\n    read(&b, 0);\n    TEST_MAX.set(MAX);")).len(), 1, "{set}");
        }
        let long = hits("TEST_MAX.with(|m| {\n        m.set(2);\n    });\n    open(&b);");
        assert_eq!(long.iter().map(|h| (h.first, h.line)).collect::<Vec<_>>(), [(3, 6)], "a change of any line of the setter is a change of the hit");
        // The value reads the limit from before, and nothing restores it.
        assert_eq!(hits("TEST_MAX.set(TEST_MAX.get() - 1);\n    open(&b);").len(), 1);
        assert_eq!(hits("TEST_MAX.with(|m| {\n        m.set(2);\n        open(&b);\n    });").len(), 1);
        assert_eq!(hits("TEST_MAX.with_borrow_mut(|n| {\n        *n = 2;\n        open(&b);\n    });").len(), 1);
    }

    #[test]
    fn a_limit_set_in_an_argument_holds_after_the_call() {
        let calls = [
            "vectorcraft_testkit::with_stack({ TEST_MAX.set(2); 8 << 20 }, || read(&b, 0))",
            "with_deep_stack({ TEST_MAX.set(2); || read(&b, 0) })",
            "with_deep_stack(({ TEST_MAX.set(2); (|| read(&b, 0)) }))",
        ];
        for call in calls {
            let found = hits(&format!("{call};\n    open(&b);\n    TEST_MAX.set(MAX);"));
            assert!(found.iter().any(|h| h.line == 4), "{call}: {found:?}");
            let restored = hits(&format!("{call};\n    TEST_MAX.set(MAX);\n    open(&b);"));
            assert!(restored.iter().all(|h| h.line != 5), "{call}: {restored:?}");
        }
    }

    #[test]
    fn a_constant_that_is_not_the_usual_value_is_a_limit_of_the_test() {
        let set =
            |value: &str| hits(&format!("const LOW: usize = 2;\n    let old = TEST_MAX.replace({value});\n    open(&b);\n    TEST_MAX.set(old);"));
        assert_eq!(set("LOW").len(), 1);
        assert_eq!(set("Self::LOW").len(), 1);
        assert_eq!(set("MAX"), []);
    }

    #[test]
    fn a_value_worked_out_from_the_one_before_is_a_limit_of_the_test() {
        let set = |value: &str| hits(&format!("let n = {value};\n    TEST_MAX.set(n);\n    open(&b);"));
        for derived in [
            "TEST_MAX.get() - 1",
            "2.min(TEST_MAX.get())",
            "TEST_MAX.get().min(2)",
            "TEST_MAX.with(|m| m.get() - 1)",
            "TEST_MAX.with(|m| { let m = m.get() / 2; m })",
            "(TEST_MAX.get() - 1)",
            "{ let old = TEST_MAX.get(); old / 2 }",
            "half(TEST_MAX.get())",
            "TEST_MAX.with_borrow(|&n| n - 1)",
        ] {
            assert_eq!(set(derived).len(), 1, "{derived}");
        }
        for before in [
            "TEST_MAX.get()",
            "crate::TEST_MAX.get()",
            "(TEST_MAX.get())",
            "TEST_MAX.with(Cell::get)",
            "TEST_MAX.with(|m| m.get())",
            "TEST_MAX.with(|m| m.replace(2))",
            "TEST_MAX.with(|m| { let old = m.get(); m.set(2); old })",
            "TEST_MAX.with_borrow(|m| m.clone())",
            "TEST_MAX.with(|m| *m.borrow())",
            "TEST_MAX.with_borrow_mut(|m| std::mem::replace(m, 2))",
            "{ let old = TEST_MAX.get(); old }",
            "TEST_MAX.with(|m| { let old = m.get(); if old > 2 { m.set(2); } old })",
            "TEST_MAX.with(|m| { let old = m.get(); if let Row { n } = row { m.set(n); } old })",
            "TEST_MAX.with(|m| { let old = m.get(); for Row { n } in rows { m.set(n); } old })",
            "TEST_MAX.with_borrow(|m| m.to_vec())",
            "TEST_MAX.with_borrow(ToOwned::to_owned)",
            "if skip { return; } else { TEST_MAX.replace(2) }",
            "if low { TEST_MAX.replace(2) } else if high { TEST_MAX.replace(9) } else { TEST_MAX.get() }",
            "match low { true => TEST_MAX.replace(2), false => TEST_MAX.get() }",
            "TEST_MAX.with_borrow(|&n| n)",
            "TEST_MAX.with_borrow_mut(|&mut n| n)",
        ] {
            assert_eq!(set(before), [], "{before}");
        }
        let saved = |value: &str| {
            let set = format!("let old = TEST_MAX.replace(2);\n    read(&b, 0);\n    TEST_MAX.set({value});\n    open(&b);");
            hits(&set).len()
        };
        for (value, found) in [("old", 0), ("old.clone()", 0), ("old - 1", 1), ("old.min(1)", 1)] {
            assert_eq!(saved(value), found, "{value}");
        }
        assert_eq!(hits("let old = TEST_MAX.replace(2);\n    let again = old;\n    TEST_MAX.set(again);\n    open(&b);"), []);
    }

    #[test]
    fn a_closure_counts_where_it_runs() {
        let bad = [
            "let later = || open(&b);\n    later();\n    TEST_MAX.set(old);",
            "let later = || open(&b);\n    TEST_MAX.set(3);\n    later();\n    TEST_MAX.set(old);",
            "let later = || open(&b);\n    each(later);\n    TEST_MAX.set(old);",
            "let later = || open(&b);\n    TEST_MAX.set(3);\n    each(later);\n    TEST_MAX.set(old);",
            "struct Kit;\n    impl Drop for Kit {\n        fn drop(&mut self) {\n            open(&[]);\n        }\n    }\n    drop(Kit);\n    TEST_MAX.set(old);",
            "let inner = || open(&b);\n    let later = || inner();\n    later();\n    TEST_MAX.set(old);",
            "fn later() {\n        open(&[]);\n    }\n    later();\n    TEST_MAX.set(old);",
            "let r = list.iter().map(|b| open(b)).count();\n    TEST_MAX.set(old);",
            // A function that another one can run, also one whose name a closure has in a block.
            "fn later() {\n        open(&[]);\n    }\n    each(later);\n    TEST_MAX.set(old);",
            "fn later() {\n        open(&[]);\n    }\n    {\n        let later = || read(&b, 0);\n        each(later);\n    }\n    each(later);\n    TEST_MAX.set(old);",
        ];
        for body in bad {
            assert_eq!(hits(&format!("let old = TEST_MAX.replace(2);\n    {body}")).len(), 1, "{body}");
        }
        let good = [
            "let later = || open(&b);\n    TEST_MAX.set(old);\n    later();",
            "let later = Some(|| open(&b));\n    TEST_MAX.set(old);\n    later.unwrap()();",
            "let later = || open(&b);\n    TEST_MAX.set(old);\n    each(later);",
            "let inner = || open(&b);\n    let later = || inner();\n    TEST_MAX.set(old);\n    later();",
            "fn later() {\n        open(&[]);\n    }\n    TEST_MAX.set(old);\n    later();",
            "fn later() {\n        open(&[]);\n    }\n    TEST_MAX.set(old);\n    each(later);",
            "fn later() {\n        open(&[]);\n    }\n    {\n        let later = || read(&b, 0);\n        each(later);\n    }\n    TEST_MAX.set(old);\n    each(later);",
            // A `let` gives the name of the function to another value.
            "fn later() {\n        open(&[]);\n    }\n    let later = 42;\n    each(later);\n    TEST_MAX.set(old);",
            "fn later() {\n        open(&[]);\n    }\n    let (later, _) = pair();\n    each(later);\n    TEST_MAX.set(old);",
            "fn later() {\n        open(&[]);\n    }\n    if let Some(later) = kept() {\n        each(later);\n    }\n    TEST_MAX.set(old);",
        ];
        for body in good {
            assert_eq!(hits(&format!("let old = TEST_MAX.replace(2);\n    {body}")), [], "{body}");
        }
    }

    #[test]
    fn a_parameter_of_a_closure_is_no_use_of_the_function_with_its_name() {
        let found = |code: &str| {
            let test = format!("#[test]\nfn t() {{\n    let old = TEST_MAX.replace(2);\n    {code}\n    TEST_MAX.set(old);\n}}\n");
            hits_in(&format!("fn later() {{\n    open(&[]);\n}}\n{test}")).len()
        };
        for (code, expected) in [
            ("let near = |later| later + 1;\n    near(1);", 0),
            ("let near = |(later, n): (u8, u8)| n;\n    near((1, 2));", 0),
            ("list.iter().map(|later| later + 1).count();", 0),
            // The argument is the function.
            ("each(later);", 1),
            ("let near = |n: u8| each(later);\n    near(1);", 1),
        ] {
            assert_eq!(found(code), expected, "{code}");
        }
    }

    #[test]
    fn a_counter_that_the_other_thread_does_not_reach_is_found() {
        assert_eq!(hits("READS.set(0);\n    open(&b);\n    assert_eq!(READS.get(), 0);").len(), 1);
        assert_eq!(hits("let before = READS.with(Cell::get);\n    open(&b);\n    assert_eq!(READS.get(), before);").len(), 1);
        assert_eq!(hits("READS.set(0);\n    read(&b, 0);\n    assert_eq!(READS.get(), 1);\n    open(&b);"), []);
        // A counter that the other thread sets and reads itself.
        let own = "with_deep_stack(|| {\n        READS.set(0);\n        read(&b, 0);\n        READS.get()\n    })";
        assert_eq!(hits(&format!("let a = {own};\n    let c = {own};\n    open(&b);\n    assert_eq!(a, c);")), []);
        assert_eq!(hits(&format!("READS.set(0);\n    let a = {own};\n    assert_eq!(READS.get(), a);")).len(), 1);
        for before in ["let b = &b;", "for b in &list {\n            check(b);\n        }"] {
            let block = format!(
                "with_stack(9, {{\n        {before}\n        move || {{\n            READS.set(0);\n            READS.get()\n        }}\n    }})"
            );
            assert_eq!(hits(&format!("let a = {block};\n    let c = {block};\n    open(&b);\n    assert_eq!(a, c);")), [], "{before}");
        }
        // The closure of each call in parentheses.
        let count = "move || {\n            READS.set(0);\n            READS.get()\n        }";
        for closure in [
            format!("({count})"),
            format!("&(({count}))"),
            format!("({{\n        let b = &b;\n        ({count})\n    }})"),
            format!("{{\n        for b in &list {{\n            check(b);\n        }}\n        ({count})\n    }}"),
        ] {
            let both = format!("let a = with_stack(9, {closure});\n    let c = with_stack(9, {closure});\n    assert_eq!(a, c);");
            assert_eq!(hits(&both), [], "{closure}");
        }
        assert_eq!(hits("WRITES.set(0);\n    let d = open(&write(&d));\n    assert_eq!(WRITES.get(), 1);"), [], "a counter of writing files");
    }

    #[test]
    fn helpers_of_the_file_and_functions_that_set_the_limit_are_followed() {
        let helper = "fn opened(b: &[u8]) -> D {\n    open_with(b, 0).unwrap()\n}\n#[test]\nfn t() {\n    let old = TEST_MAX.replace(2);\n    \
                      let d = opened(&b);\n    TEST_MAX.set(old);\n}\n";
        let found = hits_in(helper);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [7]);
        assert!(touches(&found[0], Some(&BTreeSet::from([2]))), "a change of the helper is a change of the hit");
        assert_eq!(hits_in(&helper.replace("open_with(", "read(")), []);
        let closure = "let within = |n: usize| {\n        let old = TEST_MAX.replace(n);\n        let r = open(&b);\n        TEST_MAX.set(old);\n        \
                       r\n    };\n    assert_eq!(within(2).n, 2);";
        assert_eq!(hits(closure).len(), 1);
        assert_eq!(hits(&closure.replace("open(&b)", "read(&b, 0)")), []);
        assert_eq!(hits("let d = crate::entry::within(2, || open(&b));").len(), 1);
        assert_eq!(hits("let d = crate::entry::within(2, || read(&b, 0));\n    open(&b);"), []);
        // The number is read before `within` sets the limit.
        assert_eq!(hits("let d = within({ let _ = open(&b); 2 }, || read(&b, 0));"), []);
        assert_eq!(hits("let d = within({ let _ = read(&b, 0); 2 }, || open(&b));").len(), 1);
        assert_eq!(hits("let later = || open(&b);\n    let d = within(2, later);").len(), 1);
        let both = "fn both(n: usize, f: impl Fn(), g: impl Fn()) {\n    let old = TEST_MAX.replace(n);\n    f();\n    each(g);\n    \
                    TEST_MAX.set(old);\n}\n#[test]\nfn t() {\n    both(2, || read(&b, 0), || open(&b));\n}\n";
        assert_eq!(hits_in(both).len(), 1);
        assert_eq!(hits_in(&both.replace("open(", "read(")), []);
        // Both numbers are read before `usual` sets the limit.
        let usual = "fn usual(n: usize, usual: usize, f: impl Fn()) {\n    TEST_MAX.set(n);\n    f();\n    TEST_MAX.set(usual);\n}\n\
                     #[test]\nfn t() {\n    usual(2, { let _ = open(&b); 9 }, || read(&b, 0));\n}\n";
        assert_eq!(hits_in(usual), []);
        assert_eq!(hits_in(&usual.replace("|| read(&b, 0)", "|| open(&b)")).len(), 1);
    }

    #[test]
    fn a_callable_of_the_file_comes_before_one_of_another_file_with_its_name() {
        assert_eq!(hits("let within = |n: usize, d: D| d.n + n;\n    assert_eq!(within(2, open(&b)), 3);"), []);
        let own = |limit: &str| {
            format!("fn within(n: usize, f: impl Fn()) {{\n    {limit}\n    f();\n}}\n#[test]\nfn t() {{\n    within(2, || open(&b));\n}}\n")
        };
        assert_eq!(hits_in(&own("check(n);")), []);
        assert_eq!(hits_in(&own("TEST_MAX.set(n);")).len(), 1);
        // The function has run the closure before the limit is set, and a `let` uses the name of the parameter again.
        let before = "fn within(n: usize, f: impl Fn()) {\n    f();\n    let old = TEST_MAX.replace(n);\n    let f = 3;\n    \
                      TEST_MAX.set(old);\n}\n#[test]\nfn t() {\n    within(2, || open(&b));\n}\n";
        assert_eq!(hits_in(before), []);
        assert_eq!(hits_in(&before.replace("let f = 3;", "f();")).len(), 1);
    }

    #[test]
    fn a_change_of_the_import_that_leads_to_a_helper_is_a_change_of_the_hit() {
        let module = |name: &str, call: &str| format!("mod {name} {{\n    pub fn opened(b: &[u8]) -> D {{\n        {call}\n    }}\n}}\n");
        let modules = [module("deep", "open(b)"), module("near", "read(b, 0)")].concat();
        let far = "mod far {\n    use super::near::*;\n}\n";
        for (import, second, call, both) in [
            ("use deep::opened;", "use near::other;", "opened(&b)", false),
            ("use deep::opened;", "use near::other;", "let run = opened; run(&b)", false),
            ("use deep::opened;", "use near::other;", "for _ in 0..opened(&b) {}", false),
            ("use deep as kit;", "use near::other;", "self::kit::opened(&b)", false),
            ("use deep as kit;", "use kit::opened;", "opened(&b)", true),
            // The second line can have named the function before the change.
            ("use deep::*;", "use near::other;", "opened(&b)", true),
        ] {
            let body = format!("let old = TEST_MAX.replace(2);\n    {call};\n    TEST_MAX.set(old);");
            let test = format!("{modules}{import}\n{second}\n#[test]\nfn t() {{\n    {body}\n}}\n{far}");
            let found = hits_in(&test);
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [16], "{import} {call}");
            for (line, own) in [(3, true), (8, false), (11, true), (12, both), (20, false)] {
                assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), own, "{import} {call} line {line}");
            }
            assert_eq!(hits_in(&test.replace("use deep", "use near")), [], "{import} {call}");
        }
        // The import of the test no longer names the helper, so the one of the module does.
        let body = "use near::other;\n    let run = opened;\n    let old = TEST_MAX.replace(2);\n    run(&b);\n    TEST_MAX.set(old);";
        let test = format!("{modules}use deep::opened;\n#[test]\nfn t() {{\n    {body}\n}}\n");
        let found = hits_in(&test);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [17]);
        assert!(touches(&found[0], Some(&BTreeSet::from([14]))));
        assert_eq!(hits_in(&test.replace("near::other", "near::opened")), []);
    }

    #[test]
    fn the_import_of_a_helper_that_never_runs_is_not_part_of_the_hit() {
        let module = "mod near {\n    pub fn opened(b: &[u8]) -> D {\n        read(b, 0)\n    }\n    pub fn other() {}\n}\n";
        for (helper, own) in [
            ("let _unused = || opened(&b);", false),
            ("let _ = || opened(&b);", false),
            ("let _unused = Some(|| opened(&b));", false),
            ("fn unused(b: &[u8]) {\n        opened(b);\n    }", false),
            ("let _unused = || {\n        let run = opened;\n        run(&b)\n    };", false),
            ("opened(&b);", true),
            ("let later = || opened(&b);\n    later();", true),
            ("list.iter().for_each(|b| opened(b));", true),
        ] {
            let body = format!("let old = TEST_MAX.replace(2);\n    open(&b);\n    {helper}\n    TEST_MAX.set(old);");
            let found = hits_in(&format!("{module}use near::opened;\n#[test]\nfn t() {{\n    {body}\n}}\n"));
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [11], "{helper}");
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([7]))), own, "{helper}");
        }
    }

    #[test]
    fn an_import_names_the_function_that_a_call_runs() {
        let test = |import: &str, call: &str| {
            hits_in(&format!("{import}\n#[test]\nfn t() {{\n    let old = TEST_MAX.replace(2);\n    {call};\n    TEST_MAX.set(old);\n}}\n"))
        };
        for (import, call) in [
            ("use crate::import::inner::open;", "open(&b)"),
            ("use crate::import::inner::{self, open};", "open(&b)"),
            ("use crate::import::inner as kit;", "kit::open(&b)"),
            ("use crate::import::entry::read as open;", "open(&b, 0)"),
            ("use crate::Kit as kit;", "kit::open(&b)"),
        ] {
            assert_eq!(test(import, call), [], "{import}");
        }
        for (import, call) in [
            ("use crate::import::entry::open;", "open(&b)"),
            ("use crate::import::open;", "open(&b)"),
            ("use crate::import::entry as kit;", "kit::open(&b)"),
            ("use crate::import::entry::open_with as open;", "open(&b, 0)"),
        ] {
            let found = test(import, call);
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [5], "{import}");
            assert!(touches(&found[0], Some(&BTreeSet::from([1]))), "a change of the import is a change of the hit: {import}");
        }
        // The file does not tell what a `*` brings in.
        for import in ["use super::*;", "use crate::import::inner::other;"] {
            let found = test(import, "open(&b)");
            assert_eq!(found.len(), 1, "{import}");
            assert!(!touches(&found[0], Some(&BTreeSet::from([1]))), "{import}");
        }
        // The import is the one of the helper that the test calls.
        let helper = "use crate::import::entry::open;\nfn opened(b: &[u8]) -> D {\n    open(b)\n}\n#[test]\nfn t() {\n    \
                      let old = TEST_MAX.replace(2);\n    opened(&b);\n    TEST_MAX.set(old);\n}\n";
        let found = hits_in(helper);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [8]);
        assert!(touches(&found[0], Some(&BTreeSet::from([1]))));
        assert_eq!(hits_in(&helper.replace("entry::open", "inner::open")), []);
    }
}
