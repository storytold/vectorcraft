//! The `clamped-param` rule: a command param outside its range that is moved into it.
//!
//! `number_or(p, "sides", 6.0, C)?.clamp(3.0, 1000.0)` draws a triangle for `{"sides": 2}`, and the
//! command answers that all went well. `number_in` and `in_range` give an error that names the param and
//! its range, and `number_at_least` and `at_least` one that names its least value.
//!
//! In the code of the engine's commands that ships, the rule reports a method of [`LIMITS`] on a number
//! that comes from a reader of [`READERS`] or from `get`, called with the params (`p` or `params`) and a
//! literal key. It follows the methods of [`KEEPS_VALUE`], a `?`, arithmetic inside parentheses
//! (`(number_or(…)? / 100.0).clamp(0.0, 1.0)`), and a closure that limits its own parameter
//! (`.map(|v| v.max(0.0))`), unless the closure always gave the parameter another number or checked it with
//! a function of [`CHECKS`] before. A param that is read for the value of a call, as in
//! `unwrap_or(number_or(…)?)` or `unwrap_or_else(|| { number_or(…) })`, is followed into the methods after
//! that call. After a closure that gives a number of its own (`.map(|_| 0.5)`) or makes another value from
//! its parameter (`.map(|list| list.len())`), the rule stops.
//!
//! It does not follow a value into a local or another function, or out of a branch of an `if` or a
//! `match`, and it does not report a limited number that is only compared.

use std::collections::HashMap;

use super::flow::{Span, arguments, locals, plain_let, receiver, unborrowed};
use super::loops::shipped;
use super::missing_param::can_skip;
use super::name_scopes::binders;
use super::{
    File, Hit, Rule, calls_at, closure_body_start, closure_params_end, contains, enclosing_open, is_assignment, is_ident, let_pattern_end, matching,
    skip_turbofish, skip_ws, split_args, statement_end, words,
};

/// Where the engine's commands read their params.
const COMMANDS: [&str; 2] = ["crates/engine/src/cmd/", "crates/engine/src/cmd.rs"];

/// The functions that give the number of a key, called with the params and the key first.
const READERS: [&str; 8] = ["count_or", "f64_or", "f64_req", "given", "length_given", "number_given", "number_or", "whole_or"];

/// The methods that move a number into a range, or to one end of it.
const LIMITS: [&str; 3] = ["clamp", "max", "min"];

/// The functions that give an error for a number outside its range.
const CHECKS: [&str; 2] = ["in_range", "at_least"];

/// The methods that give the number they are called on, or one made from it.
const KEEPS_VALUE: &[&str] = &[
    "abs",
    "and_then",
    "as_f64",
    "as_i64",
    "as_number",
    "as_ref",
    "as_u64",
    "ceil",
    "cloned",
    "copied",
    "filter",
    "flatten",
    "floor",
    "map",
    "map_or",
    "map_or_else",
    "ok",
    "ok_or",
    "ok_or_else",
    "or",
    "or_else",
    "round",
    "to_degrees",
    "to_radians",
    "transpose",
    "trunc",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// The functions and methods that give the same number in another type.
const CONVERTS: [&str; 6] = ["Ok", "Some", "from", "into", "try_from", "try_into"];

/// Finds command params that are moved into their range.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !COMMANDS.iter().any(|start| file.path.starts_with(start)) || !LIMITS.iter().any(|limit| contains(&file.m, limit.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        let Some((expression, key)) = read(m, at, &name, method) else { continue };
        let Some(clamp) = clamped(m, expression) else { continue };
        let key = String::from_utf8_lossy(&file.src[key.0 + 1..key.1 - 1]);
        let mut hit = file.hit(expression.0, Rule::ClampedParam, "", format!("a `{key}` outside its range is moved into it"));
        hit.last = hit.last.max(file.lines.of(clamp));
        hits.push(hit);
    }
    hits
}

/// The expression of the call `name` at `at` that reads a param, and the literal key with its quotes.
fn read(m: &[u8], at: usize, name: &str, method: bool) -> Option<(Span, Span)> {
    let is_params = |span: Span| {
        let (from, to) = unborrowed(m, span);
        matches!(&m[from..to], b"p" | b"params")
    };
    let arguments = arguments(m, at);
    let (from, key) = match (method, arguments.as_slice()) {
        (true, [key]) if name == "get" => {
            let params = receiver(m, at);
            (is_params(params).then(|| skip_ws(m, params.0))?, *key)
        }
        (false, [params, key, ..]) if READERS.contains(&name) && is_params(*params) => (at, *key),
        _ => return None,
    };
    let (start, end) = unborrowed(m, key);
    let literal = end > start + 1 && m[start] == b'"' && m[end - 1] == b'"' && !m[start + 1..end - 1].contains(&b'"');
    let close = matching(m, skip_turbofish(m, skip_ws(m, at + name.len())))?;
    literal.then_some(((from, close + 1), (start, end)))
}

/// What comes next after an expression that gives the number of a param.
struct Step {
    /// The expression with the next part. `None` where that part no longer gives the number.
    next: Option<Span>,
    /// The end of the last call in the next part that limits the number.
    clamp: Option<usize>,
}

/// The end of the last call that limits the number of the expression, so that a change of any of its
/// limits counts.
fn clamped(m: &[u8], expression: Span) -> Option<usize> {
    let (mut expression, mut last) = (expression, None);
    while let Some(step) = followed(m, expression) {
        last = last.max(step.clamp);
        let Some(next) = step.next else { break };
        expression = next;
    }
    last
}

/// The next step after the expression. `None` where the rule does not follow the number.
fn followed(m: &[u8], (start, end): Span) -> Option<Step> {
    let at = skip_ws(m, end);
    let next = match m.get(at)? {
        b'?' => (start, at + 1),
        b'.' => return after_method(m, start, at),
        b'a' if m[at..].starts_with(b"as ") => {
            let kind = skip_ws(m, at + "as ".len());
            (start, kind + m[kind..].iter().take_while(|&&c| is_ident(c)).count())
        }
        b',' => value_of_call(m, start)?,
        // `number_or(…)? / 100.0` inside parentheses: the methods after them get the result.
        b'*' | b'/' | b'%' | b'+' | b'-' | b')' | b'}' | b';' => value_of_call(m, start).or_else(|| around(m, (start, end)))?,
        _ => return None,
    };
    Some(Step { next: Some(next), clamp: None })
}

/// The step over the method whose `.` is at `dot`, called on the number that starts at `start`.
fn after_method(m: &[u8], start: usize, dot: usize) -> Option<Step> {
    let name = skip_ws(m, dot + 1);
    let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
    let open = skip_turbofish(m, skip_ws(m, to));
    let close = matching(m, open).filter(|_| m[open] == b'(')?;
    let method = std::str::from_utf8(&m[name..to]).ok()?;
    let longer = (start, close + 1);
    let goes_on = Some(Step { next: Some(longer), clamp: None });
    if LIMITS.contains(&method) {
        let limits = skip_ws(m, open + 1) < close && !compared(m, longer);
        return limits.then_some(Step { next: Some(longer), clamp: Some(close) });
    }
    if !KEEPS_VALUE.contains(&method) {
        return None;
    }
    // The closure of a `filter` decides about the number and does not change it, and the closure of
    // `unwrap_or_else` gets an error. [`value_of_call`] follows a param that such a call reads.
    if !matches!(method, "and_then" | "map" | "map_or" | "map_or_else") {
        return goes_on;
    }
    let argument = *split_args(m, open + 1, close).last()?;
    if closure_body(m, argument).is_none() {
        return goes_on.filter(|_| converts(m, argument));
    }
    let (name, body) = closure(m, argument)?;
    let clamp = clamped_in_closure(m, name, body).filter(|_| !compared(m, longer));
    Some(Step { next: gives_parameter(m, name, body).then_some(longer), clamp })
}

/// Whether the function that a `map` gets by its path gives the same number, or one made from it:
/// `Value::as_f64`, but not `Vec::len`.
fn converts(m: &[u8], argument: Span) -> bool {
    let (from, to) = unborrowed(m, argument);
    let (_, name) = name_before(&m[from..to]);
    keeps(name)
}

/// Whether a function or method of this name gives the number it gets, or one made from it.
fn keeps(name: &[u8]) -> bool {
    [KEEPS_VALUE, &LIMITS[..], &CONVERTS[..]].iter().any(|names| names.iter().any(|known| known.as_bytes() == name))
}

/// The whole expression of the method call that gives the value at `at`: `given.unwrap_or(number_or(…)?)`
/// or `given.or_else(|| p.get("width"))`. The methods after the call can get that value.
fn value_of_call(m: &[u8], at: usize) -> Option<Span> {
    let open = enclosing_open(m, at).filter(|&open| m[open] == b'(')?;
    let close = matching(m, open)?;
    let argument = split_args(m, open + 1, close).into_iter().find(|&(from, to)| from <= at && at < to)?;
    let in_closure = closure_body(m, argument).is_some();
    let (name, method) = name_before(&m[..open]);
    let gives = match method {
        b"and_then" | b"map" | b"map_or_else" | b"or_else" | b"then" | b"unwrap_or_else" => in_closure,
        b"or" | b"then_some" | b"unwrap_or" => !in_closure,
        b"map_or" => true,
        _ => false,
    };
    (gives && m[..name].trim_ascii_end().ends_with(b".")).then(|| (skip_ws(m, receiver(m, name).0), close + 1))
}

/// The parentheses, the `Some(…)` or the plain block around the expression, when the expression, with
/// arithmetic after it, is the value they give. A block also gives what it returns (`{ return v; }`).
fn around(m: &[u8], (start, end): Span) -> Option<Span> {
    let open = enclosing_open(m, start)?;
    let close = matching(m, open)?;
    match m[open] {
        b'(' => Some((group(m, open)?, close + 1)),
        b'{' => {
            let given = statement_end(m, end) > close || name_before(&m[..start]).1 == b"return";
            (given && is_plain_block(m, open) && !m[end..close].contains(&b'{')).then_some((open, close + 1))
        }
        _ => None,
    }
}

/// Whether the block at `open` always runs and gives its last value: an argument, the body of a closure
/// or the value of a `let`, but not the branch of an `if`.
fn is_plain_block(m: &[u8], open: usize) -> bool {
    let typed_closure = || {
        let call = enclosing_open(m, open).filter(|&call| m[call] == b'(')?;
        let arguments = split_args(m, call + 1, matching(m, call)?);
        arguments.into_iter().find(|&argument| closure_body(m, argument).is_some_and(|body| body.0 == open))
    };
    matches!(m[..open].trim_ascii_end().last(), Some(b'(' | b',' | b'{' | b';' | b'|' | b'=')) || typed_closure().is_some()
}

/// Where the name at the end of the code starts, and the name. It is empty after anything else.
fn name_before(code: &[u8]) -> (usize, &[u8]) {
    let code = code.trim_ascii_end();
    let start = code.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    (start, &code[start..])
}

/// Whether the parenthesis at `open` holds the arguments of a call or a macro.
fn is_call(m: &[u8], open: usize) -> bool {
    let before = m[..open].trim_ascii_end();
    match before.last() {
        Some(b')' | b']') => true,
        Some(b'!') => before[..before.len() - 1].last().is_some_and(|&c| is_ident(c)),
        // The end of `retain::<f64>(…)`, not of `a > (…)` or `_ => (…)`.
        Some(b'>') => {
            let head = &before[..before.iter().rposition(|&c| c != b'>').map_or(0, |i| i + 1)];
            head.last().is_some_and(|&c| !c.is_ascii_whitespace() && c != b'=' && c != b'-')
        }
        Some(&c) if is_ident(c) => !matches!(name_before(before).1, b"return" | b"in" | b"if" | b"match" | b"else" | b"while" | b"break"),
        _ => false,
    }
}

/// Where the expression of the parenthesis at `open` starts, when it only groups or wraps what is inside:
/// `(v)` or `Some(v)`.
fn group(m: &[u8], open: usize) -> Option<usize> {
    if !is_call(m, open) {
        return Some(open);
    }
    let (start, name) = name_before(&m[..open]);
    matches!(name, b"Some" | b"Ok").then_some(start)
}

/// The body of a closure. `None` for any other argument.
fn closure_body(m: &[u8], argument: Span) -> Option<Span> {
    let (bar, to) = closure_start(m, argument)?;
    Some((closure_body_start(m, closure_params_end(m, bar, to)?, to), to))
}

/// The first `|` of a closure, and its end.
fn closure_start(m: &[u8], argument: Span) -> Option<Span> {
    let (from, to) = unborrowed(m, argument);
    let bar = if m[from..to].starts_with(b"move ") { skip_ws(m, from + "move ".len()) } else { from };
    (m.get(bar) == Some(&b'|')).then_some((bar, to))
}

/// The name of the one parameter of a closure, and its body. `None` for any other argument.
fn closure(m: &[u8], argument: Span) -> Option<(&[u8], Span)> {
    let (bar, to) = closure_start(m, argument)?;
    let end = closure_params_end(m, bar, to)?;
    let mut name = m[bar + 1..end].split(|&c| c == b':').next()?.trim_ascii();
    // `|&v|`, `|mut v|`
    while let Some(inner) = [&b"&"[..], b"mut ", b"ref "].iter().find_map(|start| name.strip_prefix(*start)) {
        name = inner.trim_ascii_start();
    }
    (!name.is_empty() && name.iter().all(|&c| is_ident(c))).then_some((name, closure_body(m, argument)?))
}

/// The end of the last call with which a closure limits its own parameter: `|v| v.clamp(1.0, 500.0)`. A
/// limited number that is only compared (`|v| v == v.clamp(0.0, 1.0)`) does not count, nor does one that
/// another method makes from the parameter (`|list| list.len().min(9)`).
fn clamped_in_closure(m: &[u8], name: &[u8], body: Span) -> Option<usize> {
    let limits = calls_at(m, body.0, body.1).into_iter().filter(|(_, called, method)| *method && LIMITS.contains(&called.as_str()));
    let mut settled = Settled::new();
    let own = limits.filter_map(|(at, called, _)| {
        let open = skip_ws(m, at + called.len());
        let close = matching(m, open).filter(|&close| skip_ws(m, open + 1) < close)?;
        let number = receiver(m, at);
        (carries(m, name, body, number, &mut settled) && !compared(m, (number.0, close + 1))).then_some(close)
    });
    own.max()
}

/// Whether the value of the closure body can be its parameter `name`, or a number made from it, as the
/// closure got it. `{ draw(v); 0.5 }` and `if v > 1.0 { 0.5 } else { 0.7 }` give numbers of their own.
fn gives_parameter(m: &[u8], name: &[u8], body: Span) -> bool {
    let code = &m[..body.1];
    let is_value = |at: usize| {
        let end = statement_end(code, at);
        end == code.len() || words(code, b"return", body.0, at).last().is_some_and(|&leaves| statement_end(code, leaves) == end)
    };
    let made = |at: usize| makes_another(m, at + name.len(), body.1) || computed_from(m, body.0, at);
    raw_uses(m, name, body, body, &mut Settled::new()).into_iter().any(|at| is_value(at) && !made(at) && !decides(m, (at, at + name.len())))
}

/// Whether the expression `span` gives the parameter `name` of the closure `body`, or a number made from
/// it, as the closure got it.
fn carries(m: &[u8], name: &[u8], body: Span, span: Span, settled: &mut Settled) -> bool {
    raw_uses(m, name, body, span, settled).into_iter().any(|at| !makes_another(m, at + name.len(), span.1) && !computed_from(m, span.0, at))
}

/// Whether each assignment to the parameter of a closure gives it a number that is not made from its own unchecked
/// one, by the place of the `=`. An assignment can read what each earlier one gave, so each is worked out once.
type Settled = HashMap<usize, bool>;

/// Where `span` reads the parameter `name` of the closure `body` before the closure gave it another
/// number or checked it. A check around the whole `span`, as in `in_range(v.clamp(0.0, 1.0), …)`, gets
/// what `span` gives and not the parameter.
fn raw_uses(m: &[u8], name: &[u8], body: Span, span: Span, settled: &mut Settled) -> Vec<usize> {
    let is_use = |at: usize| {
        // `'v: { break 'v }`
        let is_label = m[..at].ends_with(b"'");
        !is_label && !binders(&m[body.0..body.1]).let_declares(name, at - body.0)
    };
    let names = locals(m, span).into_iter().filter(|(_, local)| name != b"_" && local.as_bytes() == name);
    let uses = names.map(|(at, _)| at).filter(|&at| is_use(at) && !checked(m, span.0, at));
    uses.filter(|&at| !replaced(m, name, body, at, settled) && !shadowed(m, name, body, at, settled)).collect()
}

/// Whether the parameter that ends at `end` gets a method or a field that gives another value, such as
/// `len`.
fn makes_another(m: &[u8], mut end: usize, to: usize) -> bool {
    loop {
        let dot = skip_ws(m, end);
        if dot < to && m[dot] == b'?' {
            end = dot + 1;
            continue;
        }
        // `v..9` is a range.
        if dot >= to || m[dot] != b'.' || m.get(dot + 1) == Some(&b'.') {
            return false;
        }
        let name = skip_ws(m, dot + 1);
        let name_end = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, name_end));
        match matching(m, open).filter(|_| m[open] == b'(' && keeps(&m[name..name_end])) {
            Some(close) => end = close + 1,
            None => return true,
        }
    }
}

/// Whether the parameter at `at` is an argument of a call after `from` that computes another value from
/// it, such as `area(points)`. A conversion (`f64::from(v)`) and `Some(v)` give the same number.
fn computed_from(m: &[u8], from: usize, at: usize) -> bool {
    let opens = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from);
    opens.filter(|&open| m[open] == b'(' && is_call(m, open)).any(|open| {
        let name = name_before(&m[..open]).1;
        !keeps(name) && !CHECKS.iter().any(|check| check.as_bytes() == name)
    })
}

/// Whether the name at `at` is in the arguments of a function of [`CHECKS`] that starts after `from`.
/// A block in the arguments can leave before the check, so what it reads is not checked.
fn checked(m: &[u8], from: usize, at: usize) -> bool {
    let opens = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from && m[open] != b'{');
    let mut calls = opens.filter(|&open| m[open] == b'(').map(|open| name_before(&m[..open]).1);
    calls.any(|name| CHECKS.iter().any(|check| check.as_bytes() == name))
}

/// Whether a statement of the closure `body` settles the number of the local `name` on every way to
/// `at`: it gives the local a number that is not made from its own unchecked one (`v = defaults.width;`
/// or `let v = in_range(v, …)?;`), or it leaves with the error of a check (`in_range(v, …)?;`).
/// A statement in a block that ends before `at` may not run, so it does not count. Neither does a check that
/// its statement can leave out, as in `exact.then(|| in_range(v, …)).transpose()?;`.
fn replaced(m: &[u8], name: &[u8], body: Span, at: usize, settled: &mut Settled) -> bool {
    let from = body.0;
    words(m, name, from, at).into_iter().any(|used| {
        let Some(block) = enclosing_open_block(m, used).filter(|&open| open >= from) else { return false };
        if matching(m, block).is_none_or(|close| close <= at) {
            return false;
        }
        let ends = statement_end(m, used);
        if ends <= at && m[..ends].trim_ascii_end().ends_with(b"?") && checked(m, from, used) && !can_skip(m, block, used) {
            return true;
        }
        let before = m[..used].trim_ascii_end();
        let before = before.strip_suffix(b" mut").map_or(before, <[u8]>::trim_ascii_end);
        let declares = before.strip_suffix(b"let").filter(|start| !start.last().is_some_and(|&c| is_ident(c)));
        let after = skip_ws(m, used + name.len());
        // `let v: f64 = …`
        let typed = declares.is_some() && m.get(after) == Some(&b':');
        let eq = if typed { after + m[after..at].iter().take_while(|&&c| c != b'=').count() } else { after };
        // The arm `Unit::Point => v = 1.0,` is no statement of its own.
        let starts = matches!(declares.unwrap_or(before).trim_ascii_end().last(), Some(b'{' | b'}' | b';'));
        if !starts || !is_assignment(m, eq) {
            return false;
        }
        let end = statement_end(m, eq);
        if end > at {
            return false;
        }
        if let Some(&known) = settled.get(&eq) {
            return known;
        }
        let gives_another = raw_uses(m, name, body, (eq + 1, end), settled).is_empty();
        settled.insert(eq, gives_another);
        gives_another
    })
}

/// The `{` of the innermost block around `at`.
fn enclosing_open_block(m: &[u8], at: usize) -> Option<usize> {
    std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).find(|&open| m[open] == b'{')
}

/// Whether the name at `at` is not the parameter of the closure `body` but one of the same name that an
/// inner closure, a pattern or a loop binds to another value. In `v.as_f64().map(|v| v.max(0.0))` the
/// inner `v` is the same number. [`replaced`] reads a plain `let v = …;`.
fn shadowed(m: &[u8], name: &[u8], body: Span, at: usize, settled: &mut Settled) -> bool {
    let (from, to) = body;
    let (found, pos) = (binders(&m[from..to]), at - from);
    let (closure, arm) = (found.closure_at(name, pos), found.arm_at(name, pos));
    let own = found.let_at(name, pos, &|_| true);
    let Some(binder) = closure.max(arm).max(own).max(found.for_at(name, pos)) else { return false };
    let start = from + binder;
    let value = if own == Some(binder) {
        if plain_let(m, start).is_some_and(|(local, _)| local.as_bytes() == name) {
            return false;
        }
        pattern_value(m, start)
    } else if closure == Some(binder) {
        enclosing_open(m, start).filter(|&open| m[open] == b'(').and_then(|open| {
            let method = name_before(&m[..open]).0;
            m[..method].trim_ascii_end().ends_with(b".").then(|| receiver(m, method))
        })
    } else if arm == Some(binder) {
        enclosing_open_block(m, start).and_then(|open| Some((words(m, b"match", from, open).last()? + "match".len(), open)))
    } else {
        None
    };
    !value.is_some_and(|value| carries(m, name, body, value, settled))
}

/// The value that the `let` at `at` takes apart: `v.as_f64()` in `if let Some(v) = v.as_f64() {`.
fn pattern_value(m: &[u8], at: usize) -> Option<Span> {
    let from = let_pattern_end(m, at + "let".len()) + 1;
    let mut to = from;
    while !matches!(m.get(to)?, b'{' | b';') && !m[to..].starts_with(b"&&") {
        to = if matches!(m[to], b'(' | b'[') { matching(m, to)? + 1 } else { to + 1 };
    }
    Some((from, to))
}

/// Whether the number of the expression is only compared, also after a cast, a method or arithmetic:
/// `n.min(50) as usize != count`.
fn compared(m: &[u8], span: Span) -> bool {
    operand_ends(m, span).into_iter().any(|(from, to)| compared_before(m, from) || is_comparison(m, to))
}

/// Whether the number of the expression is only compared, or is what an `if` or a `match` reads.
fn decides(m: &[u8], span: Span) -> bool {
    compared(m, span) || operand_ends(m, span).into_iter().any(|(_, to)| m.get(to) == Some(&b'{'))
}

/// Where the expression starts, and where the operand that it belongs to ends. The same for each group
/// around it (`((v)) == k`), from the inside out.
fn operand_ends(m: &[u8], span: Span) -> Vec<Span> {
    let outer = |&(from, _): &Span| {
        let open = enclosing_open(m, from).filter(|&open| m[open] == b'(')?;
        Some((group(m, open)?, operand_end(m, matching(m, open)? + 1)))
    };
    std::iter::successors(Some((span.0, operand_end(m, span.1))), outer).collect()
}

/// The first token from `at` on that is no part of an operand of a comparison: the comparison, `&&`, an
/// `=`, a block or the end of the expression. A cast, a method and arithmetic bind tighter.
fn operand_end(m: &[u8], mut at: usize) -> usize {
    while let Some(&c) = m.get(at) {
        let next = m.get(at + 1).copied().unwrap_or(b' ');
        at = match c {
            b'(' | b'[' => match matching(m, at) {
                Some(close) => close + 1,
                None => return m.len(),
            },
            b')' | b']' | b'{' | b'}' | b',' | b';' | b'=' => return at,
            b'!' if next == b'=' => return at,
            b'&' | b'|' if next == c => return at,
            // A shift.
            b'<' | b'>' if next == c => at + 2,
            // Not the brackets of `into::<f64>()`.
            b'<' | b'>' if m[..at].last().is_some_and(|&c| c.is_ascii_whitespace() || matches!(c, b')' | b']' | b'?')) => return at,
            _ => at + 1,
        };
    }
    m.len()
}

/// Whether the token that [`operand_end`] found at `at` compares.
fn is_comparison(m: &[u8], at: usize) -> bool {
    matches!(m.get(at), Some(b'!' | b'<' | b'>')) || m[at..].starts_with(b"==")
}

/// Whether a comparison comes before the expression at `at`, with only arithmetic between them.
fn compared_before(m: &[u8], mut at: usize) -> bool {
    while let Some(last) = at.checked_sub(1) {
        let before = last.checked_sub(1).map_or(b' ', |i| m[i]);
        at = match m[last] {
            b')' | b']' => match enclosing_open(m, last) {
                Some(open) => open,
                None => return false,
            },
            b'(' | b'[' | b'{' | b'}' | b',' | b';' | b'|' => return false,
            b'&' if before == b'&' => return false,
            b'=' => return matches!(before, b'=' | b'!') || matches!(before, b'<' | b'>') && !m[..last - 1].ends_with(&[before]),
            b'>' if matches!(before, b'=' | b'-') => return false,
            b'<' | b'>' if before == m[last] => last - 1,
            b'<' | b'>' if before.is_ascii_whitespace() => return true,
            _ => last,
        };
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const COMMAND: &str = "crates/engine/src/cmd/create.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "clamped-param").collect()
    }

    fn in_command(body: &str) -> usize {
        hits_in(COMMAND, &format!("fn polygon(s: &mut Session, p: &Value) -> Result<Value> {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_param_moved_into_its_range_is_reported() {
        for body in [
            "    let sides = count_or(p, \"sides\", 6, C)?.clamp(3, 1000) as u32;",
            "    let level = super::number_or(&p, \"level\", 50.0, C)?.round().clamp(0.0, 100.0);",
            "    let k = (number_or(p, \"percentage\", 100.0, C)? / 100.0).clamp(0.0, 1.0) as f32;",
            "    let k = ((f64_req(p, \"k\", C)? - 1.0) * 2.0).clamp(0.0, 1.0);",
            "    let miter = number_given(p, \"miterLimit\", C)?.unwrap_or(4.0).clamp(1.0, 500.0);",
            "    let weight = p.get(\"weight\").and_then(Value::as_f64).map(|w| w.clamp(0.0, 1000.0));",
            "    let k = p.get(\"k\").and_then(Value::as_f64).map(|v: f64| v.clamp(0.0, 1.0));",
            "    let angle = number_given(p, \"angle\", C)?.map(|v| v.to_degrees().clamp(-180.0, 180.0));",
            "    let k = number_given(p, \"k\", C)?.map(|mut v| { v += 1.0; v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| (defaults.v + v).clamp(0.0, 1.0));",
            "    let k = number_given(p, \"k\", C)?.map(|mut v| { v = v / 100.0; v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|mut v| { v = v.clamp(0.0, 1.0); v });",
            "    let k = number_given(p, \"k\", C)?.map(|mut v| { if wide { v = defaults.width; } v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { { let v = 2.0; draw(v); } v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { defaults.v = 2.0; v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|mut v| { match unit { Unit::Em => v = 1.0, _ => { v += v.clamp(0.0, 1.0); } } v });",
            "    let k = number_given(p, \"k\", C)?.and_then(|v| { let v = 'v: { in_range(if raw { break 'v v } else { v }, \"k\", UNIT, C).ok()? }; Some(v.clamp(0.0, 1.0)) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| v * 2.0).map(|v| v.clamp(0.0, 1.0));",
            // A check that gets the limited number, and checks that may not run.
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v.clamp(0.0, 1.0), \"k\", (0.0, 1.0), C)).transpose()?;",
            "    let k = number_given(p, \"k\", C)?.map(|v| { let v = in_range(v.max(0.0), \"k\", UNIT, C)?; Ok(v) }).transpose()?;",
            "    let k = number_given(p, \"k\", C)?.map(|v| -> Result<f64> { exact.then(|| in_range(v, \"k\", UNIT, C)).transpose()?; Ok(v.clamp(0.0, 1.0)) }).transpose()?;",
            "    let k = number_given(p, \"k\", C)?.map(|v| -> Result<f64> { let _ = exact && in_range(v, \"k\", UNIT, C).map(|_| true)?; Ok(v.clamp(0.0, 1.0)) }).transpose()?;",
            "    let k = p.get(\"k\").map(|_| f64_req(p, \"k\", C)).transpose()?.unwrap_or(0.0).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map_or(f64_req(p, \"other\", C), |v| in_range(v, \"k\", UNIT, C))?.clamp(0.0, 1.0);",
            "    let k = f64_req(p, \"k\", C).unwrap_or_else(|_| 1.0).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.unwrap_or(number_or(p, \"other\", 0.5, C)?).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.unwrap_or_else(|| f64_or(p, \"other\", 50.0) / 100.0).clamp(0.0, 1.0);",
            "    let k = style.width.unwrap_or(number_or(p, \"k\", 0.5, C)?).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map(|v| { let v = if exact { in_range(v, \"k\", UNIT, C)? } else { v }; v.clamp(0.0, 1.0) });",
            "    let rows = p.get(\"rows\").and_then(Value::as_f64).map(|v| (v as u32).clamp(1, 500));",
            "    let k = number_given(p, \"k\", C)?.map(|k| retain::<f64>(k.clamp(0.0, 1.0)) == k);",
            "    let k = (number_or(p, \"k\", 1.0, C)? as f32).clamp(0.0, 1.0);",
            "    let expand = params\n        .get(\"expand\")\n        .and_then(Value::as_f64)\n        .unwrap_or(3.0)\n        .clamp(0.0, 1000.0);",
            "    apply(Some(number_or(p, \"spacing\", 0.0, C)?.clamp(-1000.0, 1000.0)));",
            "    let tol = erase.then(|| f64_or(p, \"tolerance\", 2.0).clamp(0.0, 1000.0));",
            "    let r = number_or(p, \"radius\", 40.0, C)?.max(0.0);",
            "    let rays = count_or(p, \"rays\", 15, cmd)?.min(50);",
            "    let w = number_or(p, \"width\", 200.0, C)?.abs().max(1.0);",
            "    let seed = Rng(whole_or(p, \"seed\", 7, C)?.max(1));",
            "    let k = whole_or(p, \"n\", 1, C)?.clamp(1, 8) >> 1;",
            "    let gap = p.get(\"gap\").and_then(Value::as_f64).map(|v| v.round().max(0.0));",
            "    let k = number_given(p, \"k\", C)?.map(|v| (v / bounds.width()).clamp(0.0, 1.0));",
            "    let k = p.get(\"k\").map(|v| v.as_number().and_then(Number::as_f64).unwrap_or(0.0).clamp(0.0, 1.0));",
            "    let k = number_given(p, \"k\", C)?.map(|v| f64::from(v).max(0.0));",
            "    let r = number_or(p, \"radius\", 0.0, C)?.max(0.0).min(1.0);",
            "    let r = number_or(p, \"radius\", 0.0, C)?.max(0.0).min(1.0) as f32;",
            "    let k = p.get(\"k\").and_then(|v| v.as_f64()).map(f64::abs).and_then(|v| Some(v / 100.0)).map(|v| v.clamp(0.0, 1.0));",
            "    let k = p.get(\"k\").map(|v| v.as_f64().ok_or_else(|| bad(C, \"k\"))).transpose()?.unwrap_or(0.0).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map(|v| if v.is_finite() { v } else { 0.0 }).unwrap_or(0.0).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map(|v| { let _f = |v: f64| v.abs(); v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { for v in 0..3 { draw(v); } v.clamp(0.0, 1.0) });",
        ] {
            assert_eq!(in_command(body), 1, "{body}");
        }
    }

    #[test]
    fn a_checked_param_and_another_number_are_not_reported() {
        for body in [
            "    let sides = number_in(p, \"sides\", 6.0, (3.0, 1000.0), C)?;",
            "    let t = number_in(p, \"t\", 0.5, (0.0, 1.0), C)?.clamp(0.05, 0.95);",
            "    let r = number_at_least(p, \"radius\", 40.0, 0.0, C)?;",
            "    let r = number_at_least(p, \"radius\", 40.0, 0.0, C)?.min(half);",
            "    if number_or(p, \"radius\", 0.0, C)?.max(0.0) != radius { return Ok(()); }",
            "    let n = p.get(\"ids\").and_then(Value::as_array).map(|list| list.len().min(9));",
            "    let area = p.get(\"points\").map(|points| polygon_area(points).min(MAX_AREA));",
            "    let last = p.get(\"ids\").and_then(Value::as_array).and_then(|list| list.iter().filter_map(Value::as_u64).max());",
            "    let last = whole_or(p, \"n\", 1, C).map(|n| (0..n).max());",
            "    let any = p.get(\"k\").and_then(Value::as_f64).filter(|k| k.max(0.0) == *k);",
            "    let w = width.max(number_or(p, \"width\", 200.0, C)?);",
            "    let g = |k: &str| f64_or(p, k, 0.0).clamp(-100.0, 100.0);",
            "    let x = number_or(p, \"x\", 0.0, C)?;\n    let y = width.clamp(0.0, 1.0);",
            "    let n = p.get(\"ids\").and_then(Value::as_array).map(|a| a.len().min(size.clamp(1, 9)));",
            "    let k = p.get(\"k\").and_then(Value::as_f64).filter(|k| *k == k.clamp(0.0, 1.0)).ok_or_else(|| bad(C, \"k\"))?;",
            "    let inside = number_given(p, \"k\", C)?.map(|k| k == k.clamp(0.0, 1.0));",
            "    let inside = number_given(p, \"k\", C)?.map(|k| k == (k.clamp(0.0, 1.0)));",
            "    let inside = number_given(p, \"k\", C)?.map(|k| ((k.clamp(0.0, 1.0))) == k);",
            "    let inside = number_given(p, \"k\", C)?.map(|k| k.clamp(0.0, 1.0) == k);",
            "    let k = number_given(p, \"k\", C)?.map(|v| v + defaults.v.clamp(0.0, 1.0));",
            "    let k = number_given(p, \"k\", C)?.map(|mut v| { v = defaults.width; v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { let mut v: f64 = defaults.v; if wide { v += 1.0; } v.clamp(0.0, 1.0) });",
            "    let k = number_given(p, \"k\", C)?.and_then(|mut v| { v = in_range(v, \"k\", (0.0, 1.0), C).ok()?; Some(v.clamp(0.05, 0.95)) });",
            "    let k = number_given(p, \"k\", C)?.and_then(|v| Some(super::in_range(v / 100.0, \"k\", (0.0, 1.0), C).ok()?.clamp(0.05, 0.95)));",
            "    let k = number_given(p, \"k\", C)?.map(|v| -> Result<f64> { in_range(v, \"k\", UNIT, C)?; Ok(v.clamp(0.05, 0.95)) }).transpose()?;",
            "    let k = number_given(p, \"k\", C)?.map(|v| -> Result<f64> { let _ = size(on && wide) + in_range(v, \"k\", UNIT, C)?; Ok(v.clamp(0.05, 0.95)) }).transpose()?;",
            "    let k = number_given(p, \"k\", C)?.map(|v| -> Result<f64> { if on { draw(); } in_range(v, \"k\", UNIT, C)?; Ok(v.clamp(0.05, 0.95)) }).transpose()?;",
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.map(|v| v.clamp(0.05, 0.95));",
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.unwrap_or(0.5).clamp(0.05, 0.95);",
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.unwrap_or(number_in(p, \"other\", 0.5, UNIT, C)?).clamp(0.05, 0.95);",
            "    let k = number_given(p, \"k\", C)?.map_or(Ok(0.5), |v| in_range(v, \"k\", UNIT, C))?.clamp(0.05, 0.95);",
            "    let k = width.map_or(0.5, |w| w.min(f64_or(p, \"k\", 0.5))).clamp(0.05, 0.95);",
            "    let k = scaled(number_or(p, \"k\", 0.0, C)?, 2.0).clamp(0.0, 1.0);",
            "    let c = scaled(number_or(p, \"c\", 0.0, C)? / 2.0).clamp(0.0, 1.0);",
            "    let t = stop.get(\"offset\").and_then(Value::as_f64).map(|t| t.clamp(0.0, 1.0));",
            "    if number_or(p, \"radius\", 0.0, C)?.max(0.0).min(1.0) != radius { return Ok(()); }",
            "    if number_or(p, \"radius\", 0.0, C)?.max(0.0).min(1.0) as f32 != radius { return Ok(()); }",
            "    if (number_or(p, \"radius\", 0.0, C)?.max(0.0)).min(1.0) != radius { return Ok(()); }",
            "    let inside = number_given(p, \"k\", C)?.map(|k| k.max(0.0).min(1.0) == k);",
            "    let n = p.get(\"ids\").and_then(Value::as_array).map(|a| a.len()).map(|n| n.min(9));",
            "    let n = p.get(\"ids\").and_then(|v| v.as_array()).map(Vec::len).map(|n| n.min(9));",
            "    let n = p.get(\"ids\").map_or(0, |a| count(a)).min(9);",
            "    let k = number_given(p, \"k\", C)?.map(|v| { let _f = |v: f64| v.clamp(0.0, 1.0); in_range(v, \"k\", UNIT, C) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { let _f = |v: f64| v.abs(); in_range(v, \"k\", UNIT, C) }).transpose()?.map(|v| v.min(0.9));",
            "    let k = number_given(p, \"k\", C)?.map(|v| { for v in sizes { draw(v.max(1.0)); } in_range(v, \"k\", UNIT, C) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { match size { Some(v) => draw(v.max(1.0)), None => {} } in_range(v, \"k\", UNIT, C) });",
            "    let k = number_given(p, \"k\", C)?.map(|v| { if let Some(v) = size { draw(v.max(1.0)); } in_range(v, \"k\", UNIT, C) });",
        ] {
            assert_eq!(in_command(body), 0, "{body}");
        }
    }

    /// Each assignment reads what the ones before it gave. With each of them worked out again for each read, this test
    /// does not end.
    #[test]
    fn a_closure_with_many_assignments_is_read() {
        let halved = "v = v / 2.0; ".repeat(60);
        let command = |first: &str| format!("    let k = number_given(p, \"k\", C)?.map(|mut v| {{ {first}{halved}v.clamp(0.0, 1.0) }});");
        assert_eq!(in_command(&command("")), 1);
        assert_eq!(in_command(&command("v = 0.5; ")), 0, "the first one gives another number");
    }

    #[test]
    fn a_number_is_followed_only_while_a_closure_gives_it() {
        for (count, body) in [
            (0, "number_given(p, \"k\", C)?.map(|v| { let v = 0.5; v }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (0, "number_given(p, \"k\", C)?.map(|v| { let v = 0.5; v.clamp(0.0, 1.0) })"),
            (0, "number_given(p, \"k\", C)?.map(|v| { draw(v); 0.5 }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (0, "number_given(p, \"k\", C)?.map(|v| if v > 1.0 { 0.5 } else { 0.7 }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (0, "number_given(p, \"k\", C)?.map(|v| match v as u32 { 1 => 0.5, _ => 0.7 }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (0, "width.map_or(f64_req(p, \"k\", C), |_| Ok(0.5)).map(|_| 0.5_f64).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (0, "p.get(\"ids\").and_then(Value::as_array).map_or(0, Vec::len).min(9)"),
            (0, "p.get(\"ids\").map(|ids| ids.to_string().len()).unwrap_or(0).min(9)"),
            (0, "p.get(\"k\").map(|v| matches!(v, Value::Null) as u8).unwrap_or(0).min(9)"),
            (0, "number_given(p, \"k\", C)?.and_then(|v| { in_range(v, \"k\", UNIT, C).ok()?; Some(v) }).unwrap_or(0.5).clamp(0.05, 0.95)"),
            (1, "number_given(p, \"k\", C)?.map(|v| { let v = v / 100.0; v }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.map(|v| { draw(v); v }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.map(|v| if v > 1.0 { v / 100.0 } else { 0.7 }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.map(|v| { if v > 1.0 { return v; } 0.7 }).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.and_then(|v| { if on { in_range(v, \"k\", UNIT, C).ok()?; } Some(v) }).unwrap_or(0.5).min(1.0)"),
            (1, "p.get(\"k\").and_then(Value::as_f64).as_ref().copied().unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.map(f64::from).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.as_ref().map(|&v| v.clamp(0.0, 1.0))"),
        ] {
            assert_eq!(in_command(&format!("    let k = {body};")), count, "{body}");
        }
    }

    #[test]
    fn a_name_that_is_bound_to_another_value_is_not_the_param() {
        for (count, body) in [
            (0, "|v| other.map(|v| v.clamp(0.0, 1.0))"),
            (0, "|v| other.map(|v| { let v = v / 2.0; v.clamp(0.0, 1.0) })"),
            (0, "|v| if let Some(v) = other { v.clamp(0.0, 1.0) } else { 0.5 }"),
            (0, "|v| match other { Some(v) => v.clamp(0.0, 1.0), None => 0.5 }"),
            (0, "|v| { let (v, w) = pair; v.clamp(0.0, 1.0) }"),
            (0, "|v| { for v in widths { draw(v.clamp(0.0, 1.0)); } }"),
            (1, "|v| other.map(|w| w + v.clamp(0.0, 1.0))"),
            (1, "|v| Some(v).map(|v| v.clamp(0.0, 1.0))"),
            (1, "|v| if let Some(v) = Some(v) { v.clamp(0.0, 1.0) } else { 0.5 }"),
            (1, "|v| match v { v => v.clamp(0.0, 1.0) }"),
            (1, "|v| { let Some(v) = Some(v) else { return 0.5 }; v.clamp(0.0, 1.0) }"),
            (1, "|v| { other.map(|v| draw(v)); v.clamp(0.0, 1.0) }"),
        ] {
            assert_eq!(in_command(&format!("    let k = number_given(p, \"k\", C)?.map({body});")), count, "{body}");
        }
    }

    #[test]
    fn a_param_that_a_call_gives_is_followed() {
        for (count, body) in [
            (1, "width.unwrap_or_else(|| { f64_or(p, \"k\", 0.5) }).clamp(0.0, 1.0)"),
            (1, "width.unwrap_or_else(|| -> f64 { f64_or(p, \"k\", 0.5) }).clamp(0.0, 1.0)"),
            (1, "width.unwrap_or_else(|| { draw(); f64_or(p, \"k\", 50.0) / 100.0 }).clamp(0.0, 1.0)"),
            (1, "width.unwrap_or({ f64_or(p, \"k\", 0.5) }).clamp(0.0, 1.0)"),
            (1, "width.map_or({ f64_or(p, \"k\", 0.5) }, |w| w / 2.0).clamp(0.0, 1.0)"),
            (1, "width.map_or(0.5, |_| f64_or(p, \"k\", 0.5)).clamp(0.0, 1.0)"),
            (1, "width.map_or_else(|| { f64_or(p, \"k\", 0.5) }, |w| w / 2.0).clamp(0.0, 1.0)"),
            (1, "width.or_else(|| p.get(\"k\").and_then(Value::as_f64)).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "width.or(Some(f64_or(p, \"k\", 0.5))).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "wide.then(|| f64_or(p, \"k\", 0.5)).unwrap_or(0.5).clamp(0.0, 1.0)"),
            (1, "(f64_or(p, \"k\", 0.5) % 360.0).clamp(0.0, 1.0)"),
            (1, "width.unwrap_or_else(|| { return f64_or(p, \"k\", 0.5); }).clamp(0.0, 1.0)"),
            (1, "width.unwrap_or_else(|| { return f64_or(p, \"k\", 50.0) / 100.0; }).clamp(0.0, 1.0)"),
            (1, "number_given(p, \"k\", C)?.map_or(f64_req(p, \"other\", C)?, |v| v.signum()).clamp(0.0, 1.0)"),
            (0, "width.unwrap_or_else(|| { 0.5 }).clamp(0.0, 1.0)"),
            (0, "width.unwrap_or_else(|| { f64_or(p, \"k\", 0.5); 0.5 }).clamp(0.0, 1.0)"),
            (0, "width.unwrap_or_else(|| { f64_or(p, \"k\", 0.5) / 2.0; 0.5 }).clamp(0.0, 1.0)"),
            (0, "width.filter(|w| { f64_or(p, \"k\", 0.5) }).unwrap_or(0.5).clamp(0.0, 1.0)"),
        ] {
            assert_eq!(in_command(&format!("    let k = {body};")), count, "{body}");
        }
    }

    #[test]
    fn a_limited_number_that_is_only_compared_is_not_reported() {
        for (count, body) in [
            (0, "whole_or(p, \"n\", 1, C)?.min(50) as usize != count"),
            (0, "number_or(p, \"k\", 0.0, C)?.max(0.0).min(1.0) != value"),
            (0, "value != number_or(p, \"k\", 0.0, C)?.max(0.0).min(1.0)"),
            (0, "number_or(p, \"k\", 0.0, C)?.max(0.0) * 2.0 < value"),
            (0, "value >= 2.0 * number_or(p, \"k\", 0.0, C)?.max(0.0)"),
            (0, "(number_or(p, \"k\", 0.0, C)?.max(0.0) as f32).round() == value"),
            (0, "value == Some(number_or(p, \"k\", 0.0, C)?.max(0.0))"),
            (0, "number_given(p, \"k\", C)?.map(|v| v.max(0.0)) == value"),
            (1, "a == b && set(number_or(p, \"k\", 0.0, C)?.max(0.0))"),
            (1, "[a == b, set(number_or(p, \"k\", 0.0, C)?.max(0.0) as u32)]"),
            (1, "match a { _ if a > b => number_or(p, \"k\", 0.0, C)?.max(0.0), _ => 0.5 }"),
            (1, "number_or(p, \"k\", 0.0, C)?.max(0.0).then::<f64>(b)"),
        ] {
            assert_eq!(in_command(&format!("    let k = {body};")), count, "{body}");
        }
    }

    #[test]
    fn a_param_read_for_a_fallback_is_named() {
        let src = "fn f(p: &Value) -> Result<f64> {\n    number_given(p, \"k\", C)?.map_or(f64_req(p, \"other\", C), |v| in_range(v, \"k\", UNIT, C)).map(|v| v.clamp(0.0, 1.0))\n}\n";
        let hits = hits_in(COMMAND, src);
        assert_eq!(hits.len(), 1);
        assert!(hits[0].note.contains("`other`"), "{}", hits[0].note);
    }

    #[test]
    fn a_change_of_only_a_later_clamp_counts() {
        let branches = "fn f(p: &Value) -> Option<f64> {\n    number_given(p, \"t\", C).map(|t| {\n        if wide {\n            t.clamp(0.0, 2.0)\n        } else {\n            t.clamp(0.0, 1.0)\n        }\n    })\n}\n";
        let chain = "fn f(p: &Value) -> f64 {\n    number_given(p, \"t\", C)\n        .map(|t| t.clamp(0.0, 1.0))\n        .map(|t| t / 2.0)\n        .unwrap_or(2.0)\n        .clamp(0.0, 1.0)\n}\n";
        let sides =
            "fn f(p: &Value) -> f64 {\n    f64_or(p, \"t\", 0.5)\n        .max(0.0)\n        .round()\n        .abs()\n        .min(1.0)\n}\n";
        for src in [branches, chain, sides] {
            let hits = hits_in(COMMAND, src);
            assert_eq!(hits.iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(2, 6)], "{src}");
            assert!(touches(&hits[0], Some(&[6].into())), "{src}");
        }
    }

    #[test]
    fn only_the_shipped_code_of_the_commands_is_read() {
        let src = "fn f(p: &Value) -> f64 {\n    f64_or(p, \"t\", 0.5).clamp(0.0, 1.0)\n}\n";
        assert_eq!(hits_in(COMMAND, src).len(), 1);
        assert_eq!(hits_in("crates/tools/src/shape.rs", src).len(), 0);
        assert_eq!(hits_in(COMMAND, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")).len(), 0);
    }

    #[test]
    fn a_changed_line_of_the_expression_counts_and_a_reason_allows_it() {
        let src = "fn f(p: &Value) -> f64 {\n    f64_or(p, \"t\", 0.5)\n        .clamp(\n            0.0,\n            1.0,\n        )\n}\n";
        let in_closure = "fn f(p: &Value) -> Option<f64> {\n    number_given(p, \"t\", C)\n        .map(|t| t.clamp(\n            0.0,\n            1.0,\n        ))\n}\n";
        for src in [src, in_closure] {
            let hits = hits_in(COMMAND, src);
            assert_eq!(hits.iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(2, 6)], "{src}");
        }
        let hits = hits_in(COMMAND, src);
        assert!(touches(&hits[0], Some(&[5].into())), "the line of a bound");
        assert!(!touches(&hits[0], Some(&[7].into())), "the line below the call");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("clamped-param") && failed.contains("number_in"), "{failed}");
        let allowed = src.replace("    f64_or", "    // test-lint: allow clamped-param the params text says the nearest end counts\n    f64_or");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(COMMAND, &allowed).len(), 0);
    }
}
