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
//! function of [`CHECKS`] before. It does not follow a value into a local or another function.

use super::flow::{Span, arguments, receiver, unborrowed};
use super::loops::shipped;
use super::{
    File, Hit, Rule, calls_at, closure_params_end, contains, enclosing_open, is_assignment, is_ident, matching, skip_turbofish, skip_ws, split_args,
    statement_end, words,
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
                    // `.map(|v| in_range(v, …))`: the methods after it get a checked number. `.map(|_| …)` can read
                    // the param again, and the other value of `map_or` can be unchecked. The closure of
                    // `unwrap_or_else` gets an error, not the number.
                    if matches!(method, "and_then" | "map")
                        && let Some((name, body)) = arguments.last().and_then(|&argument| closure(m, argument))
                        && words(m, name, body.0, body.1).into_iter().any(|at| !is_field(m, at))
                        && !unchecked(m, name, body)
                    {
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

/// Whether the word before the parenthesis at `open` is a keyword, so that no function is called.
fn after_keyword(m: &[u8], open: usize) -> bool {
    let before = m[..open].trim_ascii_end();
    let from = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    matches!(&before[from..], b"return" | b"in" | b"if" | b"match" | b"else")
}

/// The name of the one parameter of a closure, and its body. `None` for any other argument.
fn closure(m: &[u8], argument: Span) -> Option<(&[u8], Span)> {
    let (from, to) = unborrowed(m, argument);
    let bar = if m[from..to].starts_with(b"move ") { skip_ws(m, from + "move ".len()) } else { from };
    let end = (m.get(bar) == Some(&b'|')).then(|| closure_params_end(m, bar, to))??;
    let name = m[bar + 1..end].split(|&c| c == b':').next()?.trim_ascii();
    let name = name.strip_prefix(b"mut ").map_or(name, <[u8]>::trim_ascii_start);
    (!name.is_empty() && name.iter().all(|&c| is_ident(c))).then_some((name, (end + 1, to)))
}

/// The end of the call with which a closure limits its own parameter: `|v| v.clamp(1.0, 500.0)`. A
/// limited number that is only compared (`|v| v == v.clamp(0.0, 1.0)`) does not count, nor does one that
/// another method makes from the parameter (`|list| list.len().min(9)`).
fn clamped_in_closure(m: &[u8], argument: Span) -> Option<usize> {
    let (name, (from, to)) = closure(m, argument)?;
    let limits = calls_at(m, from, to).into_iter().filter(|(_, called, method)| *method && LIMITS.contains(&called.as_str()));
    limits.into_iter().find_map(|(at, called, _)| {
        let open = skip_ws(m, at + called.len());
        let close = matching(m, open)?;
        if skip_ws(m, open + 1) >= close {
            return None;
        }
        let number = receiver(m, at);
        let same = words(m, name, number.0, number.1)
            .into_iter()
            .any(|used| !is_field(m, used) && !makes_another(m, used + name.len(), number.1) && !computed_from(m, number.0, used));
        (same && unchecked(m, name, number) && !replaced(m, name, (from, at)) && !compared(m, (number.0, close + 1))).then_some(close)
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
/// it, such as `area(points)`. A conversion (`f64::from(v)`) gives the same number.
fn computed_from(m: &[u8], from: usize, at: usize) -> bool {
    let opens = std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from);
    opens.filter(|&open| m[open] == b'(' && !after_keyword(m, open)).any(|open| {
        let before = m[..open].trim_ascii_end();
        let start = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
        let called = std::str::from_utf8(&before[start..]).unwrap_or_default();
        !called.is_empty() && called != "from" && ![&KEEPS_VALUE[..], &LIMITS, &CHECKS].iter().any(|names| names.contains(&called))
    })
}

/// Whether the word at `at` is a field, as in `defaults.v`. `0..v` ends with a local.
fn is_field(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    before.ends_with(b".") && !before.ends_with(b"..")
}

/// Whether the code reads the local `name` anywhere but in the arguments of a function of [`CHECKS`].
/// A block in the arguments can leave before the check, so what it reads counts as unchecked.
fn unchecked(m: &[u8], name: &[u8], (from, to): Span) -> bool {
    let checks = |open: usize| {
        let ends_at_open = |check: &&str| words(m, check.as_bytes(), from, open).last().is_some_and(|&call| skip_ws(m, call + check.len()) == open);
        m[open] == b'(' && CHECKS.iter().any(ends_at_open)
    };
    let checked = |at: usize| {
        std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from && m[open] != b'{').any(checks)
    };
    words(m, name, from, to).into_iter().any(|at| !is_field(m, at) && !checked(at))
}

/// Whether a statement of the closure body `from..at` gives the local `name` a number that is not made
/// from its own unchecked one, on every way to `at`: `v = defaults.width;` or `let v = in_range(v, …)?;`.
/// A statement in a block that ends before `at` may not run, so it does not count.
fn replaced(m: &[u8], name: &[u8], (from, at): Span) -> bool {
    words(m, name, from, at).into_iter().any(|used| {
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
        let block = enclosing_open(m, used).filter(|&open| open >= from).and_then(|open| matching(m, open));
        end <= at && block.is_some_and(|close| close > at) && !unchecked(m, name, (eq + 1, end))
    })
}

/// Whether `==`, `!=` or an order comparison has the expression as an operand.
fn compared(m: &[u8], (from, to): Span) -> bool {
    let (mut from, mut to) = (from, to);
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
        (from, to) = (open, skip_ws(m, to) + 1);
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
