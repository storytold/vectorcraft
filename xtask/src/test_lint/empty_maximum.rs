//! The `empty-maximum` rule: an upper bound on the maximum of a collection that can be empty.
//!
//! `points.iter().map(off).fold(0.0, f64::max)` is 0.0 when `points` is empty, so
//! `assert!(worst < 0.5)` passes when the code under test gives no points at all. Assert that the
//! collection has entries as well.
//!
//! The rule reads the parts of an `assert!` that `&&` joins. It reports one that puts a number above a
//! `fold` whose start value is already below it, written there, in a local or as the value of a
//! function or a closure of the file. The function of the `fold` is a `max`, such as `f64::max` or
//! `|m, v| m.max(v.abs())`.
//!
//! These are not reported:
//!
//! - A collection whose entries the test writes out: an array, a range, a constant table, a color or a
//!   transform as an array, also through methods that keep an entry ([`KEEP`]), and the array that a
//!   function of the file gives. A `flat_map` and a `flatten` need lists that have entries, and a range
//!   up to the number of entries of a collection has some when the collection does.
//! - A test that shows entries: another assertion reads the collection, the maximum or what they come
//!   from, or the test takes an entry by its number, with `first().unwrap()` or with a `let […]`. An
//!   assertion that passes without entries shows none ([`passes_without`]): a second upper bound of this
//!   kind, an `.all(…)`, a `!` of an `.any(…)` or an `.is_finite()`.
//! - A collection that an asserting function of the test gets, or that the function of the `fold`
//!   asserts something about.
//! - A bound that is not a number, unless the start value is the lowest one of its type.
//! - An assertion in a function that the test calls, which does not know what the test asserts.

use super::flow::{Callable, Source, Span, arguments, binding, callables, called, locals, receiver, source, unborrowed, whole_call};
use super::{
    File, Hit, PLAIN_ASSERTS, Rule, calls_at, closure_body_start, closure_params_end, contains, enclosing_open, guard_arg_count, is_assert_macro,
    is_ident, macro_calls, matching, norm, skip_turbofish, skip_ws, split_args, statement_end, top_level_at, words,
};

/// Methods that give an entry when what they are called on has one.
const KEEP: &[&str] = &[
    "iter",
    "into_iter",
    "iter_mut",
    "map",
    "cloned",
    "copied",
    "enumerate",
    "rev",
    "zip",
    "chain",
    "step_by",
    "inspect",
    "collect",
    "clone",
    "to_vec",
    "to_owned",
    "as_slice",
    "as_ref",
    "values",
    "keys",
];

/// Methods that give an array.
const ARRAYS: &[&str] = &["as_coeffs", "to_array", "to_le_bytes", "to_srgba_unmultiplied"];

/// What takes an entry that is there, or fails the test.
const TAKES: &[&str] = &[".first().unwrap()", ".first().expect(", ".last().unwrap()", ".last().expect(", ".next().unwrap()", ".next().expect("];

/// How many locals and functions a value is followed through.
const STEPS: usize = 8;

/// A call of a function or a closure of the file, whose parameters stand for the arguments.
#[derive(Clone)]
struct Call {
    callee: usize,
    args: Vec<Span>,
}

/// Which value a `fold` keeps.
#[derive(Clone, Copy, PartialEq)]
enum Keeps {
    Largest,
    Smallest,
}

/// A maximum, or a minimum, that starts from a value.
struct Maximum {
    /// The collection.
    of: Span,
    start: f64,
    /// The side of the comparison that it is on.
    side: Span,
    /// Where the `fold` is, and the call that leads to it.
    at: usize,
    call: Option<Call>,
}

/// Names of a test, and the code that they come from.
#[derive(Default)]
struct Origins {
    names: Vec<String>,
    code: Vec<Span>,
    /// Whether the names in closures count.
    closures: bool,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b".fold(") {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for t in &file.tests {
        for a in macro_calls(m, t.open, t.close).iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())) {
            let Some(&condition) = a.args.first() else { continue };
            for part in parts(m, condition) {
                let Some(max) = passes_empty(file, &all, part) else { continue };
                if has_entries(file, &all, max.of, max.call.as_ref(), 0) {
                    continue;
                }
                let test = (t.open, t.close);
                let mut from = Origins::of(m, &all, max.of, max.call.as_ref(), test);
                if from.names.is_empty() {
                    // The function of the maximum fills its own list, so any argument can give the entries.
                    from = Origins::of(m, &all, max.side, None, test);
                }
                from.names.extend(given_names(m, &all, max.side));
                // The function that gives the maximum can assert that there are entries.
                let own = max.call.as_ref().map(|call| all[call.callee].body);
                let own_asserts = own.is_some_and(|own| asserts(file, &all, own, &Origins::of(m, &all, max.of, None, own)));
                if own_asserts || shows_entries(file, &all, test, &from) {
                    continue;
                }
                let mut hit = file.hit(a.at, Rule::EmptyMaximum, &t.name, "the maximum of no entries passes this bound".to_owned());
                hit.last = file.lines.of(condition.0 + m[condition.0..condition.1].trim_ascii_end().len());
                // An assertion that showed the entries can go from anywhere in the test.
                hit.gates.extend(file.lines.of(t.attr)..=file.lines.of(t.close));
                hit.gates.push(file.lines.of(max.at));
                // So can one from the function that gives the maximum.
                hit.gates.extend(own.into_iter().flat_map(|(open, close)| file.lines.of(open)..=file.lines.of(close)));
                hits.push(hit);
                break;
            }
        }
    }
    hits
}

/// The parts of a condition that `&&` joins, or none when a `||` does.
pub(super) fn parts(m: &[u8], (from, to): Span) -> Vec<Span> {
    let text = String::from_utf8_lossy(&m[from..to]);
    // Text outside ASCII is only in names, and a lossy copy of it could move the offsets.
    if text.len() != to - from || !top_level_at(&text, "||").is_empty() {
        return vec![];
    }
    let mut starts = vec![from];
    let mut found = vec![];
    for at in top_level_at(&text, "&&") {
        found.push((starts[starts.len() - 1], from + at));
        starts.push(from + at + 2);
    }
    found.push((starts[starts.len() - 1], to));
    found
}

/// The maximum that the comparison bounds from above when its start value is within the bound.
fn passes_empty(file: &File, all: &[Callable], part: Span) -> Option<Maximum> {
    bounded(file, all, part, Keeps::Largest).filter(|&(_, within)| within == Some(true)).map(|(max, _)| max)
}

/// The maximum that the comparison bounds from above, or the minimum that it bounds from below, and
/// whether its start value is within the bound. `None` for the second when the bound is not a number.
fn bounded(file: &File, all: &[Callable], (from, to): Span, keeps: Keeps) -> Option<(Maximum, Option<bool>)> {
    let m = &file.m;
    let text = std::str::from_utf8(&m[from..to]).ok()?;
    let one = |op: &str| match top_level_at(text, op).as_slice() {
        &[at] => Some(at),
        _ => None,
    };
    // `a < b`, `a <= b`, `b > a` and `b >= a`; the `<` of a type is not alone or not outside the brackets.
    let (left, right, op) = [" <= ", " < ", " >= ", " > "].into_iter().find_map(|op| one(op).map(|at| (at, at + op.len(), op)))?;
    let (left, right) = ((from, from + left), (from + right, to));
    let (small, large) = if op.contains('<') { (left, right) } else { (right, left) };
    let (side, limit) = if keeps == Keeps::Largest { (small, large) } else { (large, small) };
    let max = Maximum { side, ..maximum(file, all, side, keeps, None, 0)? };
    let within = match number(&norm(&m[limit.0..limit.1])) {
        Some(bound) if bound == max.start => Some(op.contains('=')),
        Some(bound) => Some((max.start < bound) == (keeps == Keeps::Largest)),
        None => max.start.is_infinite().then_some(true),
    };
    Some((max, within))
}

/// The `fold` that the expression is, or that its local or the function it calls gives.
fn maximum(file: &File, all: &[Callable], span: Span, keeps: Keeps, call: Option<&Call>, steps: usize) -> Option<Maximum> {
    let m = &file.m;
    let (from, to) = unborrowed(m, span);
    if steps > STEPS || from >= to {
        return None;
    }
    let fold = calls_at(m, from, to).into_iter().find(|(at, name, method)| *method && name == "fold" && call_end(m, *at) == Some(to));
    if let Some((at, ..)) = fold {
        let dot = m[..at].trim_ascii_end().len() - 1;
        let [start, step] = arguments(m, at)[..] else { return None };
        let start =
            start_value(&norm(&m[start.0..start.1]), keeps).filter(|_| is_chain(m, (from, dot)) && keeps_one(&norm(&m[step.0..step.1]), keeps))?;
        return Some(Maximum { of: (from, dot), start, side: span, at, call: call.cloned() });
    }
    if let Some(name) = plain(m, (from, to)) {
        return match source(m, all, name, from)? {
            Source::Let(value) => maximum(file, all, value, keeps, call, steps + 1),
            Source::Param(..) => None,
        };
    }
    // A function that calls another one has arguments of its own names.
    let (at, name) = whole_call(m, (from, to)).filter(|_| call.is_none())?;
    let [callee] = called(file, all, &name, at)[..] else { return None };
    maximum(file, all, last_value(m, &all[callee])?, keeps, Some(&Call { callee, args: arguments(m, at) }), steps + 1)
}

/// The locals that the maximum goes through on its way to the side of the comparison.
fn given_names(m: &[u8], all: &[Callable], side: Span) -> Vec<String> {
    let mut names = vec![];
    let mut span = unborrowed(m, side);
    while names.len() < STEPS
        && let Some(name) = plain(m, span)
    {
        names.push(name.to_owned());
        let Some(Source::Let(value)) = source(m, all, name, span.0) else { break };
        span = unborrowed(m, value);
    }
    names
}

/// The value that a `fold` starts from.
fn start_value(text: &str, keeps: Keeps) -> Option<f64> {
    let highest = keeps == Keeps::Smallest && !text.starts_with('-') && (text.ends_with("::MAX") || text.ends_with("::INFINITY"));
    if highest { Some(f64::INFINITY) } else { number(text) }
}

/// The value of a number, of the lowest value of a type or of the lowest infinity.
fn number(text: &str) -> Option<f64> {
    let kind = |text: &str| matches!(text, "f32" | "f64" | "i8" | "i16" | "i32" | "i64" | "i128" | "isize");
    if text.split_once("::").is_some_and(|(of, name)| kind(of) && matches!(name, "MIN" | "NEG_INFINITY"))
        || text.strip_prefix('-').and_then(|text| text.split_once("::")).is_some_and(|(of, name)| kind(of) && matches!(name, "MAX" | "INFINITY"))
    {
        return Some(f64::NEG_INFINITY);
    }
    let digits = ["f32", "f64", "u8", "u16", "u32", "u64", "usize", "i32", "i64"].iter().find_map(|end| text.strip_suffix(end)).unwrap_or(text);
    digits.trim_start_matches('-').starts_with(|c: char| c.is_ascii_digit()).then(|| digits.replace('_', "").parse().ok()).flatten()
}

/// Whether the function of a `fold` keeps one of its values: `f64::max` or `|m, v| m.max(v.abs())` for
/// the largest.
fn keeps_one(step: &str, keeps: Keeps) -> bool {
    let (method, path) = if keeps == Keeps::Largest { (".max(", "::max") } else { (".min(", "::min") };
    if let Some((params, body)) = step.strip_prefix('|').and_then(|rest| rest.split_once('|')) {
        let first = params.split([',', ':']).next().unwrap_or_default();
        return body.strip_prefix(first).is_some_and(|rest| rest.starts_with(method) && matching(rest.as_bytes(), 4) == Some(rest.len() - 1));
    }
    step.ends_with(path)
}

/// Whether the expression is one chain of names, calls and fields, without an operator.
fn is_chain(m: &[u8], (from, to): Span) -> bool {
    let mut at = from;
    while at < to {
        at = match m[at] {
            b'(' | b'[' => match matching(m, at) {
                Some(close) => close + 1,
                None => return false,
            },
            b':' if m[at..].starts_with(b"::<") => skip_turbofish(m, at),
            c if is_ident(c) || matches!(c, b'.' | b':' | b'?' | b'!') || c.is_ascii_whitespace() => at + 1,
            _ => return false,
        };
    }
    true
}

/// The end of the call whose name starts at `at`.
pub(super) fn call_end(m: &[u8], at: usize) -> Option<usize> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_turbofish(m, skip_ws(m, at + name));
    matching(m, open).filter(|_| m[open] == b'(').map(|close| close + 1)
}

/// The name that the expression is.
pub(super) fn plain(m: &[u8], (from, to): Span) -> Option<&str> {
    std::str::from_utf8(&m[from..to]).ok().filter(|name| name.bytes().all(is_ident) && !name.starts_with(|c: char| c.is_ascii_digit()))
}

/// The last expression of a function or a closure, after its statements.
pub(super) fn last_value(m: &[u8], own: &Callable) -> Option<Span> {
    let (open, close) = own.body;
    value_in(m, (if own.scope.is_some() { closure_body_start(m, open, close + 1) } else { open }, close + 1))
}

/// The expression, or the last one of the block that it is.
fn value_in(m: &[u8], (from, to): Span) -> Option<Span> {
    let close = to - 1;
    if m[from] != b'{' || matching(m, from) != Some(close) {
        return Some((from, to));
    }
    let (mut start, mut at) = (from + 1, from + 1);
    while at < close {
        match m[at] {
            b'(' | b'[' | b'{' => {
                let end = matching(m, at)?;
                // A block that is a statement, such as a loop: `{ … }.fold(…)` goes on.
                if m[at] == b'{' && !matches!(m[skip_ws(m, end + 1)], b'.' | b'?' | b';' | b',' | b')') {
                    start = end + 1;
                }
                at = end;
            }
            b';' => start = at + 1,
            _ => {}
        }
        at += 1;
    }
    let start = skip_ws(m, start);
    (start < close).then_some((start, close))
}

/// Whether the code shows that the collection has entries.
fn has_entries(file: &File, all: &[Callable], span: Span, call: Option<&Call>, steps: usize) -> bool {
    let m = &file.m;
    let (from, to) = unborrowed(m, span);
    if steps > STEPS || from >= to {
        return false;
    }
    let from = if m[from..to].starts_with(b"vec!") { skip_ws(m, from + "vec!".len()) } else { from };
    let (mut has, mut at) = match m[from] {
        b'[' | b'(' => {
            let Some(close) = matching(m, from).filter(|&close| close < to) else { return false };
            let inside = norm(&m[from + 1..close]);
            let has = if m[from] == b'[' {
                !inside.is_empty()
            } else {
                let range = !top_level_at(&inside, "..").is_empty();
                range && (inside.starts_with("0..=") || !counts_entries(file, all, (from + 1, close), call, steps + 1))
                    || has_entries(file, all, (from + 1, close), call, steps + 1)
            };
            (has, close + 1)
        }
        _ => {
            let path = from + m[from..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
            let last = from + m[from..path].iter().rposition(|&c| c == b':').map_or(0, |at| at + 1);
            let table = m[last..path].iter().all(|&c| c.is_ascii_uppercase() || c == b'_' || c.is_ascii_digit());
            let of = |span: Span, call: Option<&Call>| has_entries(file, all, span, call, steps + 1);
            let called = call_end(m, last).filter(|&end| end <= to);
            let has = match plain(m, (from, path)).filter(|name| !name.is_empty() && called.is_none()) {
                _ if path > last && table && !m[last].is_ascii_digit() => true,
                Some(name) => match binding(m, all, name, from) {
                    Some((_, Some(Source::Let(value)))) => of(value, call),
                    Some((_, Some(Source::Param(own, index)))) => {
                        let arg = call.filter(|call| call.callee == own).and_then(|call| call.args.get(index));
                        takes_array(m, &all[own], name) || arg.is_some_and(|&arg| of(arg, None))
                    }
                    Some((at, None)) => part_of_let(m, at, name).is_some_and(|value| of(value, call)),
                    None => false,
                },
                None => called.is_some_and(|end| gives_array(file, all, (from, end))),
            };
            (has, called.unwrap_or(path))
        }
    };
    // Each method and index after it.
    while at < to {
        match m[at] {
            b'.' => {
                let name = skip_ws(m, at + 1);
                let end = name + m[name..to].iter().take_while(|&&c| is_ident(c)).count();
                let method = String::from_utf8_lossy(&m[name..end]);
                let next = call_end(m, name).filter(|_| end > name);
                // A `zip` ends with the shorter of the two.
                let zipped = || method != "zip" || arguments(m, name).first().is_some_and(|&with| has_entries(file, all, with, call, steps + 1));
                has = match &*method {
                    "flat_map" | "flatten" => {
                        has && next.is_some() && inner_entries(file, all, (from, to), arguments(m, name).first(), call, steps + 1)
                    }
                    method => ARRAYS.contains(&method) || has && next.is_some() && KEEP.contains(&method) && zipped(),
                };
                at = next.unwrap_or(end.max(at + 1));
            }
            b'[' => {
                let Some(close) = matching(m, at) else { return false };
                // `points[..5]` fails with fewer entries.
                has = norm(&m[at + 1..close])
                    .strip_prefix("..")
                    .is_some_and(|end| end.trim_start_matches('=').starts_with(|c: char| c.is_ascii_digit()));
                at = close + 1;
            }
            c if c.is_ascii_whitespace() => at += 1,
            _ => return false,
        }
    }
    has
}

/// Whether the value depends on the number of entries of a collection that can be empty, written there or
/// in a local: `points.len()`, `path.segment_count()`.
fn counts_entries(file: &File, all: &[Callable], span: Span, call: Option<&Call>, steps: usize) -> bool {
    let m = &file.m;
    // A block does more than count.
    if steps > STEPS || m[span.0..span.1].contains(&b'{') {
        return false;
    }
    let counts = |name: &str| matches!(name, "len" | "count") || name.ends_with("_count") || name.ends_with("_len");
    let mut calls = calls_at(m, span.0, span.1).into_iter().filter(|(_, name, method)| *method && counts(name));
    calls.any(|(at, ..)| !has_entries(file, all, receiver(m, at), call, steps + 1))
        || locals(m, span).into_iter().any(|(at, name)| match source(m, all, &name, at) {
            Some(Source::Let(value)) => counts_entries(file, all, value, call, steps + 1),
            Some(Source::Param(own, index)) => {
                let arg = call.filter(|call| call.callee == own).and_then(|call| call.args.get(index));
                arg.is_some_and(|&arg| counts_entries(file, all, arg, None, steps + 1))
            }
            None => false,
        })
}

/// Whether each list that a `flat_map` with the closure `each`, or a `flatten` without one, joins in the
/// chain `span` has entries.
fn inner_entries(file: &File, all: &[Callable], span: Span, each: Option<&Span>, call: Option<&Call>, steps: usize) -> bool {
    let m = &file.m;
    let lists = || written(m, all, span, 0).is_some_and(|lists| lists.into_iter().all(|list| has_entries(file, all, list, call, steps + 1)));
    let Some(&(from, to)) = each else { return lists() };
    let pipe = from + m[from..to].iter().take_while(|&&c| c != b'|').count();
    if !matches!(norm(&m[from..pipe]).as_str(), "" | "move") {
        return false;
    }
    let Some(end) = closure_params_end(m, pipe, to) else { return false };
    let Some(value) = value_in(m, (closure_body_start(m, end, to), to)) else { return false };
    let (start, stop) = unborrowed(m, value);
    let first = start + m[start..stop].iter().take_while(|&&c| is_ident(c)).count();
    // `|list| list.iter()` gives the entries of each list.
    if first > start && norm(&m[start..first]) == norm(&m[pipe + 1..end]).trim_start_matches('&') {
        return lists() && calls_at(m, first, stop).iter().all(|(_, name, method)| !method || KEEP.contains(&name.as_str()));
    }
    has_entries(file, all, value, call, steps + 1)
}

/// The entries of the array that the expression starts with, written there or in its local.
fn written(m: &[u8], all: &[Callable], span: Span, steps: usize) -> Option<Vec<Span>> {
    let (from, to) = unborrowed(m, span);
    let from = if m[from..to].starts_with(b"vec!") { skip_ws(m, from + "vec!".len()) } else { from };
    if steps > STEPS || from >= to {
        return None;
    }
    if m[from] == b'[' {
        return matching(m, from).map(|close| split_args(m, from + 1, close));
    }
    let end = from + m[from..to].iter().take_while(|&&c| is_ident(c)).count();
    let name = plain(m, (from, end)).filter(|name| !name.is_empty())?;
    match source(m, all, name, from)? {
        Source::Let(value) => written(m, all, value, steps + 1),
        Source::Param(..) => None,
    }
}

/// Whether the type of the parameter is an array:`a: [f32; 3]`, `a: &[f32; 3]`.
fn takes_array(m: &[u8], own: &Callable, name: &str) -> bool {
    words(m, name.as_bytes(), own.span.0, own.body.0).into_iter().any(|at| {
        let kind = skip_ws(m, at + name.len());
        let kind = if m[kind] == b':' { skip_ws(m, kind + 1) } else { return false };
        let kind = if m[kind] == b'&' { skip_ws(m, kind + 1) } else { kind };
        m[kind] == b'[' && matching(m, kind).is_some_and(|close| m[kind..close].contains(&b';'))
    })
}

/// Whether the function that the expression calls gives an array.
fn gives_array(file: &File, all: &[Callable], span: Span) -> bool {
    let m = &file.m;
    let Some((at, name)) = whole_call(m, span) else { return false };
    let [callee] = called(file, all, &name, at)[..] else { return false };
    let given = String::from_utf8_lossy(&m[all[callee].span.0..=all[callee].body.0]);
    top_level_at(&given, "->").first().is_some_and(|&at| given[at + 2..].trim_start().starts_with('['))
}

/// The value of `name` in the `let` at `at` that takes two or more values apart: `let (a, b) = (c, d);`.
fn part_of_let(m: &[u8], at: usize, name: &str) -> Option<Span> {
    let open = skip_ws(m, m[at..].strip_prefix(b"let").map(|_| at + "let".len())?);
    let close = matching(m, open).filter(|_| m[open] == b'(')?;
    let equals = skip_ws(m, close + 1);
    let value = skip_ws(m, equals + 1);
    let end = matching(m, value).filter(|&end| m[equals] == b'=' && m[value] == b'(' && m[skip_ws(m, end + 1)] == b';')?;
    let index = split_args(m, open + 1, close).into_iter().position(|(from, to)| norm(&m[from..to]) == name)?;
    split_args(m, value + 1, end).get(index).copied()
}

/// Whether `at` is in a closure that is an argument in the expression from `from`.
fn in_closure(m: &[u8], from: usize, mut at: usize) -> bool {
    while let Some(open) = enclosing_open(m, at).filter(|&open| open >= from) {
        let head = m[open + 1..at].trim_ascii_start();
        if m[open] == b'(' && head.strip_prefix(b"move").unwrap_or(head).trim_ascii_start().starts_with(b"|") {
            return true;
        }
        at = open;
    }
    false
}

impl Origins {
    /// The names in `scope` that the expression comes from.
    fn of(m: &[u8], all: &[Callable], span: Span, call: Option<&Call>, scope: Span) -> Origins {
        let mut found = Origins::default();
        found.follow(m, all, span, call, scope, 0);
        found
    }

    /// Adds the names of the expression in `scope`, and those that their values come from. A parameter
    /// of the function that `call` runs stands for the argument.
    fn follow(&mut self, m: &[u8], all: &[Callable], span: Span, call: Option<&Call>, scope: Span, steps: usize) {
        if steps > STEPS || self.code.contains(&span) {
            return;
        }
        self.code.push(span);
        for (at, name) in locals(m, span) {
            // The parameter of a closure in the expression, or a local of one.
            let own = binding(m, all, &name, at).is_some_and(|(bound, _)| span.0 <= bound && bound < span.1);
            // What a closure in a chain uses, such as a center, is not what the chain goes over.
            if own || !self.closures && in_closure(m, span.0, at) {
                continue;
            }
            match source(m, all, &name, at) {
                Some(Source::Param(own, index)) if call.is_some_and(|call| call.callee == own) => {
                    if let Some(&arg) = call.and_then(|call| call.args.get(index)) {
                        self.follow(m, all, arg, None, scope, steps + 1);
                    }
                }
                found => {
                    if scope.0 < at && at < scope.1 {
                        self.names.push(name);
                    }
                    if let Some(Source::Let(value)) = found {
                        self.follow(m, all, value, call, scope, steps + 1);
                    }
                }
            }
        }
    }
}

/// Whether the expression reads something that the names stand for.
fn reads(m: &[u8], all: &[Callable], scope: Span, of: &Origins, span: Span) -> bool {
    let mut read = Origins { closures: true, ..Origins::default() };
    read.follow(m, all, span, None, scope, 0);
    read.names.iter().any(|name| of.names.contains(name))
}

/// Whether an assertion in `scope` reads what the names stand for, and does not pass without entries.
fn asserts(file: &File, all: &[Callable], scope: Span, of: &Origins) -> bool {
    let m = &file.m;
    macro_calls(m, scope.0, scope.1).iter().filter(|a| is_assert_macro(&a.name)).any(|a| {
        let operands = &a.args[..a.args.len().min(guard_arg_count(&a.name))];
        if a.name.ends_with("_eq") && matches!(operands, &[one, two] if equal_without(file, all, one, two)) {
            return false;
        }
        let mut read = operands.iter().flat_map(|&span| if a.name.contains("assert_") { vec![span] } else { split(m, span) });
        read.any(|part| !passes_without(file, all, part) && reads(m, all, scope, of, part))
    })
}

/// Whether the condition also holds when what it reads has no entries.
fn passes_without(file: &File, all: &[Callable], part: Span) -> bool {
    let m = &file.m;
    let code = norm(&m[part.0..part.1]);
    // What a closure does with an entry, as in `points.iter().any(|p| p.iter().all(near))`, is no part of it.
    let outside = |text: &str| !top_level_at(&code, text).is_empty();
    let of_each = outside(".all(") || code.starts_with('!') && outside(".any(");
    // `worst.is_finite()`, `!worst.is_nan()`.
    let of_value = code.ends_with(".is_finite()") || code.starts_with('!') && code.ends_with(".is_nan()");
    // `points.len() < 10`, `10 >= points.len()`.
    let over = || matches!(top_level_at(&code, ">")[..], [at] if code.ends_with(".len()") && !code[..at].contains(".len()"));
    let at_most = outside(".len()<") || over();
    let equal = || {
        let text = std::str::from_utf8(&m[part.0..part.1]).unwrap_or_default();
        matches!(top_level_at(text, " == ")[..], [at] if equal_without(file, all, (part.0, part.0 + at), (part.0 + at + " == ".len(), part.1)))
    };
    let within = |keeps| bounded(file, all, part, keeps).is_some_and(|(_, within)| within != Some(false));
    of_each || of_value || at_most || within(Keeps::Largest) || within(Keeps::Smallest) || equal()
}

/// Whether the two are equal without entries: two lengths, neither of them of a collection that is known
/// to have some, or a maximum and the value that it starts from.
fn equal_without(file: &File, all: &[Callable], one: Span, two: Span) -> bool {
    let m = &file.m;
    let empty = |(from, to): Span| {
        let of = m[from..to].trim_ascii_end().strip_suffix(b".len()").map(|of| (from, from + of.len()));
        of.is_some_and(|of| !has_entries(file, all, of, None, 0))
    };
    let start = |of: Span, value: Span| {
        let value = number(&norm(&m[value.0..value.1]));
        value.is_some() && maximum(file, all, of, Keeps::Largest, None, 0).map(|max| max.start) == value
    };
    empty(one) && empty(two) || start(one, two) || start(two, one)
}

/// Whether the test shows entries of what the names stand for.
fn shows_entries(file: &File, all: &[Callable], test: Span, of: &Origins) -> bool {
    let m = &file.m;
    let read = |span: Span| reads(m, all, test, of, span);
    let checked = || {
        let checks = |name: &str| ["assert", "check", "verify", "ensure", "expect_"].iter().any(|start| name.starts_with(start));
        let mut calls = calls_at(m, test.0, test.1).into_iter().filter(|(_, name, method)| !method && !name.ends_with('!') && checks(name));
        calls.any(|(at, ..)| arguments(m, at).into_iter().any(read))
    };
    // `let [first, ..] = &loops[..] else { … };`
    let listed = || {
        words(m, b"let", test.0, test.1).into_iter().any(|at| {
            let open = skip_ws(m, at + "let".len());
            let open = if m.get(open) == Some(&b'&') { skip_ws(m, open + 1) } else { open };
            let equals = matching(m, open).filter(|_| m[open] == b'[').map(|close| skip_ws(m, close + 1));
            equals.is_some_and(|at| m.get(at) == Some(&b'=') && read((at + 1, statement_end(m, at))))
        })
    };
    asserts(file, all, test, of) || takes_entry(m, test, of) || checked() || listed()
}

/// [`parts`], or the whole condition when a `||` joins it.
fn split(m: &[u8], span: Span) -> Vec<Span> {
    Some(parts(m, span)).filter(|parts| !parts.is_empty()).unwrap_or_else(|| vec![span])
}

/// Whether the normalized code takes an entry by its number, or its first or last one.
fn takes(code: &str) -> bool {
    let numbered = |(at, _): (usize, &str)| {
        let digits = code[at + 1..].bytes().take_while(u8::is_ascii_digit).count();
        let after = code[..at].bytes().last().is_some_and(|c| is_ident(c) || matches!(c, b')' | b']'));
        after && digits > 0 && code[at + 1 + digits..].starts_with(']')
    };
    code.match_indices('[').any(numbered) || TAKES.iter().any(|taken| code.contains(taken))
}

/// Whether the test takes an entry of one of the names anywhere: `loops[0]`, `loops.first().unwrap()`. In
/// what the maximum goes over, as in `loops[0].iter()`, that shows nothing about the entries of `loops[0]`.
fn takes_entry(m: &[u8], test: Span, of: &Origins) -> bool {
    let inside = |at: usize| of.code.iter().any(|&(from, to)| from <= at && at < to);
    of.names.iter().any(|name| {
        words(m, name.as_bytes(), test.0, test.1).into_iter().filter(|&at| !inside(at)).any(|at| {
            let mut end = at + name.len();
            while end < test.1 {
                end = match m[end] {
                    b'(' | b'[' => match matching(m, end) {
                        Some(close) => close + 1,
                        None => break,
                    },
                    b'.' => end + 1,
                    c if is_ident(c) => end + 1,
                    c if c.is_ascii_whitespace() && m[skip_ws(m, end)] == b'.' => skip_ws(m, end),
                    _ => break,
                };
            }
            // What a closure takes from each entry is not an entry of the collection.
            norm(&m[at..end]).split('|').next().is_some_and(takes)
        })
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "empty-maximum").collect()
    }

    /// The hits in a test with the body `body`, next to the functions `sharpest` and `offs`.
    fn in_test(body: &str) -> usize {
        hits(&format!(
            "fn sharpest(loops: &[Vec<f64>]) -> f64 {{\n    let turn = |l: &Vec<f64>, i: usize| l[i];\n    loops.iter().flat_map(|l| (0..l.len()).map(move |i| turn(l, i))).fold(0.0, f64::max)\n}}\nfn off(p: &[f64], r: f64) -> f64 {{\n    p.iter().map(|p| (p - r).abs()).fold(0.0, f64::max)\n}}\nfn pair() -> [u8; 2] {{\n    [1, 2]\n}}\n#[test]\nfn t() {{\n{body}\n}}\n"
        ))
        .len()
    }

    #[test]
    fn a_bound_that_the_start_value_passes_is_reported() {
        for body in [
            "let p = points();\nassert!(p.iter().map(|p| p.x).fold(0.0, f64::max) < 0.5);",
            "let p = points();\nlet worst = p.iter().copied().fold(0.0, f64::max);\nassert!(worst < 0.5, \"{worst}\");",
            "let worst = points().into_iter().fold(0.0_f64, |m, v| m.max(v.abs()));\nassert!(worst <= 0.0);",
            "let worst = points().into_iter().fold(0.0, f64::max);\nassert!(0.5 > worst);",
            "let worst = points().into_iter().fold(0.0, f64::max);\nassert!(ready() && worst < 0.5);",
            "let p = points();\nlet worst = p.iter().zip(&other).map(|(a, b)| a.abs_diff(*b)).fold(0, u8::max);\nassert!(worst <= 2);",
            "let far = |d: &Data| d.points().map(|p| p.x).fold(f64::MIN, f64::max);\nassert!(far(&a) <= limit + 1e-9);",
            // Each loop of the outline, and a function with the bound's own arguments.
            "for side in [10.0, 20.0] {\n    let loops = traced(side);\n    let turn = sharpest(&loops);\n    assert!(turn < 20.0, \"{side}: {turn}\");\n}",
            "let p = points();\nassert!(off(&p, 2.0) < 0.1);",
            // A bound above, and `.all(…)`, pass without points too.
            "let p = points();\nassert!(off(&p, 2.0) < 0.1);\nassert!(p.iter().all(|p| *p > 1.0));",
            "let p = points();\nassert!(off(&p, 2.0) < limit);\nassert!(off(&p, 2.0) < 0.1);",
            "let p = points();\nassert!(p.len() <= 10);\nassert!(off(&p, 2.0) < 0.1);",
            "let (a, b) = (points(), others());\nassert_eq!(a.len(), b.len());\nassert!(a.iter().zip(&b).map(at).fold(0.0, f64::max) < 0.1);",
            // A part of each point, and a center that the test asserts.
            "let p = points();\nassert!(p.iter().map(|q| q[0].abs()).fold(0.0, f64::max) < 0.5);",
            "let c = center();\nassert_eq!(c, 5.0);\nlet p = points();\nassert!(p.iter().map(|q| (q - c).abs()).fold(0.0, f64::max) < 0.5);",
            // As many as there are points.
            "let p = points();\nassert!((0..p.len()).map(|i| p[i].abs()).fold(0.0, f64::max) < 0.5);",
            "let p = points();\nassert!([1.0, 2.0].iter().zip(&p).map(at).fold(0.0, f64::max) < 0.5);",
            "let p = points();\nlet n = p.len();\nassert!((0..n).map(|i| p[i].abs()).fold(0.0, f64::max) < 0.5);",
            "let path = traced();\nassert!((0..path.segment_count()).map(at).fold(0.0, f64::max) < 0.5);",
            // The lists of the code under test, one for each input that the test writes out.
            "let worst = [10.0, 20.0].iter().flat_map(|&r| traced(r)).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = [10.0, 20.0].iter().flat_map(traced).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let (a, b) = (points(), others());\nassert!([a, b].iter().flatten().copied().fold(0.0, f64::max) < 0.5);",
            // An entry of a list, which can have no entries itself.
            "let loops = traced();\nassert!(loops[0].iter().copied().fold(0.0, f64::max) < 0.5);",
            "let loops = traced();\nlet ring = &loops[0];\nassert!(off(ring, 2.0) < 0.5);",
            // A center that the function of the maximum gets.
            "let c = center();\nassert_eq!(c, 5.0);\nlet p = points();\nlet worst = off(&p, c);\nassert!(worst < 0.1);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        assert_eq!(in_test("let p = points();\nassert!(off(&p, 2.0) < 0.1);\nassert!(off(&p, 3.0) < 2.0);"), 2);
    }

    #[test]
    fn an_assertion_that_passes_without_entries_shows_none() {
        for passes in [
            "assert!(!p.iter().any(|v| *v > 9.0));",
            "assert!(worst.is_finite());",
            "assert!(!worst.is_nan());",
            "assert!(10 >= p.len());",
            "assert!(p.len() == others().len());",
            "assert!(p.iter().copied().fold(f64::MAX, f64::min) > 1.0);",
            "assert!(p.iter().copied().fold(f64::INFINITY, f64::min) >= limit);",
        ] {
            let body = format!("let p = points();\nlet worst = off(&p, 2.0);\n{passes}\nassert!(worst < 0.1);");
            assert_eq!(in_test(&body), 1, "{passes}");
        }
        // The first one compares with the start value, and the second bound is still an upper one.
        assert_eq!(in_test("let p = points();\nlet worst = off(&p, 2.0);\nassert_eq!(worst, 0.0);\nassert!(worst < 0.1);"), 1);
        for shows in [
            "assert!(p.iter().copied().fold(9.0, f64::min) < 1.0);",
            "assert_eq!(worst, 0.05);",
            "assert!(p.len() > others().len());",
            "assert!(p.iter().any(|v| v.iter().all(near)));",
            "assert_eq!(p.iter().filter(|v| v.len() < 4).count(), 3);",
        ] {
            let body = format!("let p = points();\nlet worst = off(&p, 2.0);\n{shows}\nassert!(worst < 0.1);");
            assert_eq!(in_test(&body), 0, "{shows}");
        }
    }

    #[test]
    fn entries_that_the_test_writes_out_are_not_reported() {
        for body in [
            "let worst = [a(), b()].iter().copied().fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = (0..=9).map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = SIZES.iter().map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let p = vec![a(), b()];\nassert!(off(&p, 2.0) < 0.1);",
            "let want = [1.0, 2.0];\nlet worst = made.as_coeffs().iter().zip(want).map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = p[..4].iter().map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let n = SIZES.len();\nlet worst = (0..n).map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = (0..=p.len()).map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = (0..4).flat_map(|x| (0..4).map(move |y| (x, y))).map(at).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let worst = [1.0, 2.0].iter().flat_map(|x| {\n    let y = x + 1.0;\n    [*x, y]\n}).fold(0.0, f64::max);\nassert!(worst < 0.5);",
            "let rows = [[1.0, 2.0], [3.0, 4.0]];\nassert!(rows.iter().flatten().copied().fold(0.0, f64::max) < 5.0);",
            "let worst = [[1.0, 2.0], [3.0, 4.0]].iter().flat_map(|row| row.iter().copied()).fold(0.0, f64::max);\nassert!(worst < 5.0);",
            // The array that a function gives, alone and next to another one.
            "let a = pair();\nassert!(a.iter().copied().fold(0, u8::max) <= 2);",
            "let (a, b) = (pair(), pair());\nassert!(b.iter().zip(a).map(at).fold(0, u8::max) <= 2);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_test_that_shows_entries_is_not_reported() {
        for shown in [
            "assert_eq!(p.len(), 4);",
            "assert_eq!(p.len(), [1, 2].len());",
            "assert!(p.len() > 3);",
            "assert!(!p.is_empty());",
            "assert!(p.iter().any(|p| *p > 1.0));",
            "assert!(worst > 0.1);",
            "assert_eq!(p[0], 1.0);",
            "let first = p[0];",
            "let first = p.first().unwrap();",
            "let [first, ..] = &p[..] else { panic!(\"no points\") };",
            "assert_points(&p);",
        ] {
            let body = format!("let p = points();\nlet worst = off(&p, 2.0);\n{shown}\nassert!(worst < 0.1);");
            assert_eq!(in_test(&body), 0, "{shown}");
        }
        assert_eq!(in_test("let p = points();\nlet worst = off(&p, 2.0);\nassert!(worst > 0.1 && worst < 0.2);"), 0);
        // The function of the maximum fills its own list from the points.
        let src = "fn width(p: &[f64], to: f64) -> f64 {\n    let mut seen = vec![];\n    all(p, &mut seen);\n    seen.iter().copied().fold(0.0, f64::max)\n}\n#[test]\nfn t() {\n    let p = points();\n    assert!(near(width(&p, 2.0), 5.0));\n    assert!(width(&p, 9.0) < 0.2);\n}\n";
        assert_eq!(hits(src).len(), 0);
        assert_eq!(hits(&src.replace("    assert!(near(width(&p, 2.0), 5.0));\n", "")).len(), 1);
        // The function of the maximum takes arrays, or asserts it.
        let src = "fn apart(a: [f64; 3], b: &[f64; 3]) -> f64 {\n    a.iter().zip(b).map(at).fold(0.0, f64::max)\n}\n#[test]\nfn t() {\n    assert!(apart(made(), &want()) < 0.1);\n}\n";
        assert_eq!(hits(src).len(), 0);
        assert_eq!(hits(&src.replace("&[f64; 3]", "&[f64]")).len(), 1);
        let src = "fn apart(a: &[f64], b: &[f64]) -> f64 {\n    ASSERT\n    a.iter().zip(b).map(at).fold(0.0, f64::max)\n}\n#[test]\nfn t() {\n    let (a, b) = (points(), others());\n    assert!(apart(&a, &b) < 0.1);\n}\n";
        assert_eq!(hits(&src.replace("ASSERT", "assert!(!a.is_empty() && a.len() == b.len());")).len(), 0);
        assert_eq!(hits(&src.replace("ASSERT", "assert!(a.iter().all(|a| a.is_finite()));")).len(), 1);
        let found = hits(&src.replace("ASSERT", "assert!(ready());"));
        assert_eq!(found.len(), 1);
        assert!(touches(&found[0], Some(&[2].into())), "a change to that function can take the assertion away");
    }

    #[test]
    fn other_bounds_and_other_folds_are_not_reported() {
        for body in [
            // No entries fail it.
            "assert!(points().into_iter().fold(0.0, f64::max) > 0.5);",
            "assert!(points().into_iter().fold(1.0, f64::max) < 0.5);",
            "assert!(points().into_iter().fold(0.0, f64::max) < -0.5);",
            // A bound that can be 0.0, and a fold that is not a maximum.
            "assert!(points().into_iter().fold(0.0, f64::max) < limit);",
            "assert!(points().into_iter().fold(0.0, |sum, v| sum + v) < 0.5);",
            "assert!(points().into_iter().fold(0.0, |m, v| other.max(v)) < 0.5);",
            "assert!(points().into_iter().fold(9.0, f64::min) < 0.5);",
            "assert!(points().into_iter().fold(0.0, f64::max) < 0.5 || empty());",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        // Code that ships has no test to show it.
        assert_eq!(hits("fn f() {\n    assert!(points().into_iter().fold(0.0, f64::max) < 0.5);\n}\n").len(), 0);
    }

    #[test]
    fn a_hit_is_on_the_assertion_and_can_be_allowed() {
        let src = "#[test]\nfn t() {\n    let p = points();\n    let worst = p.iter().copied().fold(0.0, f64::max);\n    assert!(worst < 0.5);\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(5, "t")]);
        // A change anywhere in the test can take away the assertion that showed the entries.
        for (line, touched) in [(1, true), (3, true), (4, true), (5, true), (6, true), (7, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[empty-maximum]") && failed.contains("empty-maximum: also assert the number of entries"), "{failed}");
        let allowed = src.replace("    assert!", "    // test-lint: allow empty-maximum the points are counted by another test\n    assert!");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
