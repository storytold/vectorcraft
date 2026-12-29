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
//! (`.map(|v| v.max(0.0))`), unless the closure gave the parameter another number or checked it with a
//! function of [`CHECKS`] before. It does not follow a value into a local or another function, nor past a
//! closure that makes another value from its parameter (`.map(|list| list.len())`). A limited number that
//! is only compared is not reported.

use super::flow::{Span, arguments, receiver, unborrowed};
use super::loops::shipped;
use super::{
    File, Hit, Rule, calls_at, closure_params_end, contains, enclosing_open, inner_binding, is_assignment, is_ident, let_binding, matching,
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
const KEEPS_VALUE: [&str; 26] = [
    "abs",
    "and_then",
    "as_f64",
    "as_i64",
    "as_number",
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
    "round",
    "to_degrees",
    "to_radians",
    "transpose",
    "trunc",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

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

/// The end of the call that limits the number of the expression.
fn clamped(m: &[u8], (mut start, mut end): Span) -> Option<usize> {
    loop {
        let at = skip_ws(m, end);
        match m.get(at)? {
            b'?' => end = at + 1,
            b'.' => {
                let name = skip_ws(m, at + 1);
                let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
                let open = skip_turbofish(m, skip_ws(m, to));
                let close = matching(m, open).filter(|_| m[open] == b'(')?;
                let method = std::str::from_utf8(&m[name..to]).ok()?;
                if LIMITS.contains(&method) {
                    return (skip_ws(m, open + 1) < close && !compared(m, (start, close + 1))).then_some(close);
                }
                if !KEEPS_VALUE.contains(&method) {
                    return None;
                }
                // The closure of a `filter` decides about the number and does not change it.
                if method != "filter" {
                    let arguments = split_args(m, open + 1, close);
                    if let Some(clamp) = arguments.iter().find_map(|&argument| clamped_in_closure(m, argument)) {
                        return Some(clamp);
                    }
                    if arguments.last().is_some_and(|&argument| ends_number(m, method, argument)) {
                        return None;
                    }
                }
                end = close + 1;
            }
            b'a' if m[at..].starts_with(b"as ") => {
                let kind = skip_ws(m, at + "as ".len());
                end = kind + m[kind..].iter().take_while(|&&c| is_ident(c)).count();
            }
            // `number_or(…)? / 100.0` inside parentheses: the methods after them get the result.
            b'*' | b'/' | b'+' | b'-' | b')' => {
                let open = enclosing_open(m, start).filter(|&open| m[open] == b'(')?;
                if m[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) && !after_keyword(m, open) || matches!(c, b'!' | b'>')) {
                    return None;
                }
                (start, end) = (open, matching(m, open)? + 1);
            }
            _ => return None,
        }
    }
}

/// Whether the methods after `method` no longer get the param's unchecked number, because the last
/// argument of `method` checks the number or makes another value from it.
fn ends_number(m: &[u8], method: &str, argument: Span) -> bool {
    // The closure of `unwrap_or_else` gets an error, not the number.
    if !matches!(method, "and_then" | "map" | "map_or" | "map_or_else") {
        return false;
    }
    let Some(v) = closure(m, argument) else {
        // `.map(Vec::len)`
        let (from, to) = unborrowed(m, argument);
        let path = &m[from..to];
        let last = path.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
        return !path.starts_with(b"|") && !path.starts_with(b"move ") && !keeps_number(&path[last..]);
    };
    // `.map(|v| in_range(v, …))` gives a checked number. `.map(|_| …)` can read the param again, and the
    // other value of `map_or` can be unchecked.
    let checked = matches!(method, "and_then" | "map") && !v.uses.is_empty() && !v.unchecked(m, v.body);
    // `|v| if v.is_finite() { v } else { 0.0 }` can still give the number.
    let another = |&used: &usize| makes_another(m, used + v.name.len(), v.body.1) || computed_from(m, v.body.0, used);
    checked || !v.uses.is_empty() && v.uses.iter().all(another)
}

/// Whether the function or method `called` gives the number it gets, or one made from it.
fn keeps_number(called: &[u8]) -> bool {
    matches!(called, b"from" | b"Some" | b"Ok") || KEEPS_VALUE.iter().any(|name| name.as_bytes() == called)
}

/// Whether the word before the parenthesis at `open` is a keyword, so that no function is called.
fn after_keyword(m: &[u8], open: usize) -> bool {
    let before = m[..open].trim_ascii_end();
    let from = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    matches!(&before[from..], b"return" | b"in" | b"if" | b"match" | b"else")
}

/// The one parameter of a closure.
struct Parameter<'a> {
    name: &'a [u8],
    /// The body of the closure.
    body: Span,
    /// Where the body names the parameter. A field and another binding with the same name are left out.
    uses: Vec<usize>,
}

impl Parameter<'_> {
    /// Where the code in `from..to` names the parameter.
    fn uses_in(&self, (from, to): Span) -> impl Iterator<Item = usize> + '_ {
        self.uses.iter().copied().filter(move |at| (from..to).contains(at))
    }

    /// Whether the code reads the parameter anywhere but in the arguments of a function of [`CHECKS`].
    /// A block in the arguments can leave before the check, so what it reads counts as unchecked.
    fn unchecked(&self, m: &[u8], (from, to): Span) -> bool {
        let checks = |open: usize| {
            let ends_at_open =
                |check: &&str| words(m, check.as_bytes(), from, open).last().is_some_and(|&call| skip_ws(m, call + check.len()) == open);
            m[open] == b'(' && CHECKS.iter().any(ends_at_open)
        };
        let checked = |at: usize| {
            std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open))
                .take_while(|&open| open >= from && m[open] != b'{')
                .any(checks)
        };
        self.uses_in((from, to)).any(|at| !checked(at))
    }
}

/// Whether the `name` at `at` in a closure's body is another binding than the closure's parameter: the
/// parameter of an inner closure, or a name in the pattern of a `for`, a match arm or a `let`. A plain
/// `let v = …` is left to [`replaced`], which reads the number it gives.
fn shadowed(body: &[u8], name: &[u8], at: usize) -> bool {
    let in_pattern = |at: usize| {
        let start = skip_ws(body, at + "let".len());
        let start = if body[start..].starts_with(b"mut ") { skip_ws(body, start + "mut ".len()) } else { start };
        words(body, name, start, start + name.len()).is_empty()
    };
    inner_binding(body, &String::from_utf8_lossy(name), at).is_some() || let_binding(body, name, at).is_some_and(in_pattern)
}

/// The one parameter of a closure. `None` for any other argument.
fn closure(m: &[u8], argument: Span) -> Option<Parameter<'_>> {
    let (from, to) = unborrowed(m, argument);
    let bar = if m[from..to].starts_with(b"move ") { skip_ws(m, from + "move ".len()) } else { from };
    let end = (m.get(bar) == Some(&b'|')).then(|| closure_params_end(m, bar, to))??;
    let name = m[bar + 1..end].split(|&c| c == b':').next()?.trim_ascii();
    let name = name.strip_prefix(b"mut ").map_or(name, <[u8]>::trim_ascii_start);
    if name.is_empty() || !name.iter().all(|&c| is_ident(c)) {
        return None;
    }
    let from = end + 1;
    let mut uses = words(m, name, from, to);
    uses.retain(|&at| !is_field(m, at) && !shadowed(&m[from..to], name, at - from));
    Some(Parameter { name, body: (from, to), uses })
}

/// The end of the call with which a closure limits its own parameter: `|v| v.clamp(1.0, 500.0)`. A
/// limited number that is only compared (`|v| v == v.clamp(0.0, 1.0)`) does not count, nor does one that
/// another method makes from the parameter (`|list| list.len().min(9)`).
fn clamped_in_closure(m: &[u8], argument: Span) -> Option<usize> {
    let v = closure(m, argument)?;
    let (from, to) = v.body;
    let limits = calls_at(m, from, to).into_iter().filter(|(_, called, method)| *method && LIMITS.contains(&called.as_str()));
    limits.into_iter().find_map(|(at, called, _)| {
        let open = skip_ws(m, at + called.len());
        let close = matching(m, open)?;
        if skip_ws(m, open + 1) >= close {
            return None;
        }
        let number = receiver(m, at);
        let same = v.uses_in(number).any(|used| !makes_another(m, used + v.name.len(), number.1) && !computed_from(m, number.0, used));
        (same && v.unchecked(m, number) && !replaced(m, &v, (from, at)) && !compared(m, (number.0, close + 1))).then_some(close)
    })
}

/// Whether the parameter that ends at `end` gets a method that gives another value, such as `len`.
fn makes_another(m: &[u8], end: usize, to: usize) -> bool {
    let dot = skip_ws(m, end);
    m.get(dot) == Some(&b'.')
        && calls_at(m, dot, to).iter().any(|(at, called, method)| {
            let called = called.as_str();
            *method && *at == skip_ws(m, dot + 1) && !KEEPS_VALUE.contains(&called) && !LIMITS.contains(&called)
        })
}

/// Whether the parameter at `at` is an argument of a call after `from` that computes another value from
/// it, such as `area(points)`. A conversion (`f64::from(v)`) and `Some(v)` give the same number.
fn computed_from(m: &[u8], from: usize, at: usize) -> bool {
    let opens = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from);
    opens.filter(|&open| m[open] == b'(' && !after_keyword(m, open)).any(|open| {
        let before = m[..open].trim_ascii_end();
        let start = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
        let called = std::str::from_utf8(&before[start..]).unwrap_or_default();
        !called.is_empty() && !keeps_number(called.as_bytes()) && !LIMITS.contains(&called) && !CHECKS.contains(&called)
    })
}

/// Whether the word at `at` is a field, as in `defaults.v`. `0..v` ends with a local.
fn is_field(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    before.ends_with(b".") && !before.ends_with(b"..")
}

/// Whether a statement of the closure body `from..at` gives the parameter `v` a number that is not made
/// from its own unchecked one, on every way to `at`: `v = defaults.width;` or `let v = in_range(v, …)?;`.
/// A statement in a block that ends before `at` may not run, so it does not count.
fn replaced(m: &[u8], v: &Parameter<'_>, (from, at): Span) -> bool {
    v.uses_in((from, at)).any(|used| {
        let before = m[..used].trim_ascii_end();
        let before = before.strip_suffix(b" mut").map_or(before, <[u8]>::trim_ascii_end);
        let declares = before.strip_suffix(b"let").filter(|start| !start.last().is_some_and(|&c| is_ident(c)));
        let after = skip_ws(m, used + v.name.len());
        // `let v: f64 = …`
        let typed = declares.is_some() && m.get(after) == Some(&b':');
        let eq = if typed { after + m[after..at].iter().take_while(|&&c| c != b'=').count() } else { after };
        // The arm `Unit::Point => v = 1.0,` is no statement of its own.
        let starts = matches!(declares.unwrap_or(before).trim_ascii_end().last(), Some(b'{' | b'}' | b';'));
        if !starts || !is_assignment(m, eq) {
            return false;
        }
        let end = statement_end(m, eq);
        let block = enclosing_open(m, used).filter(|&open| open >= from).and_then(|open| matching(m, open));
        end <= at && block.is_some_and(|close| close > at) && !v.unchecked(m, (eq + 1, end))
    })
}

/// The end of the methods and the `as` conversions after `end`: of `.min(1.0) as f32` after `v.max(0.0)`.
fn chain_end(m: &[u8], mut end: usize) -> usize {
    loop {
        let at = skip_ws(m, end);
        let word = |from: usize| from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
        if m[at..].starts_with(b"as ") {
            end = word(skip_ws(m, at + "as ".len()));
        } else if m.get(at) == Some(&b'.') {
            let open = skip_turbofish(m, skip_ws(m, word(skip_ws(m, at + 1))));
            let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return end };
            end = close + 1;
        } else {
            return end;
        }
    }
}

/// Whether `==`, `!=` or an order comparison has the expression, with the methods after it, as an operand.
fn compared(m: &[u8], (from, to): Span) -> bool {
    let (mut from, mut to) = (from, chain_end(m, to));
    while let Some(open) = m[..from].trim_ascii_end().len().checked_sub(1)
        && m[open] == b'('
        && m.get(skip_ws(m, to)) == Some(&b')')
    {
        let before = m[..open].trim_ascii_end();
        if before
            .last()
            .is_some_and(|&c| is_ident(c) && !after_keyword(m, open) || matches!(c, b'!' | b')' | b']') || c == b'>' && !before.ends_with(b" >"))
        {
            break;
        }
        (from, to) = (open, chain_end(m, skip_ws(m, to) + 1));
    }
    let before = String::from_utf8_lossy(&m[..from]);
    let after = String::from_utf8_lossy(&m[to..]);
    let (before, after) = (before.trim_end(), after.trim_start());
    let before_comparison =
        !before.ends_with("<<=") && !before.ends_with(">>=") && ["==", "!=", "<=", ">=", " <", " >"].iter().any(|sign| before.ends_with(sign));
    let after_comparison = !after.starts_with("<<") && !after.starts_with(">>") && ["==", "!=", "<", ">"].iter().any(|sign| after.starts_with(sign));
    before_comparison || after_comparison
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
            "    let k = p.get(\"k\").map(|_| f64_req(p, \"k\", C)).transpose()?.unwrap_or(0.0).clamp(0.0, 1.0);",
            "    let k = number_given(p, \"k\", C)?.map_or(f64_req(p, \"other\", C), |v| in_range(v, \"k\", UNIT, C))?.clamp(0.0, 1.0);",
            "    let k = f64_req(p, \"k\", C).unwrap_or_else(|_| 1.0).clamp(0.0, 1.0);",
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
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.map(|v| v.clamp(0.05, 0.95));",
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.unwrap_or(0.5).clamp(0.05, 0.95);",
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
