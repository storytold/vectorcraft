//! The `clamped-param` rule: a command param outside its range that is moved into it.
//!
//! `number_or(p, "sides", 6.0, C)?.clamp(3.0, 1000.0)` draws a triangle for `{"sides": 2}`, and the
//! command answers that all went well. `number_in` and `in_range` give an error that names the param and
//! its range.
//!
//! In the code of the engine's commands that ships, the rule reports a `clamp` on a number that comes
//! from a reader of [`READERS`] or from `get`, called with the params (`p` or `params`) and a literal
//! key. It follows the methods of [`KEEPS_VALUE`], a `?`, arithmetic inside parentheses
//! (`(number_or(…)? / 100.0).clamp(0.0, 1.0)`), and a closure that clamps its own parameter
//! (`.map(|v| v.clamp(1.0, 500.0))`), unless the closure gave the parameter another number or checked it
//! with `in_range` before. It also follows a param that `unwrap_or`, `unwrap_or_else`, `map_or` or
//! `map_or_else` takes for the fallback, into the methods after that call. It does not follow a value
//! into a local or another function, and it does not report a limit on one side, such as `max(0.0)`.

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

/// The methods that give the number they are called on, or one made from it.
const KEEPS_VALUE: [&str; 23] = [
    "abs",
    "and_then",
    "as_f64",
    "as_i64",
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
    "transpose",
    "trunc",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// Finds command params that are moved into their range.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !COMMANDS.iter().any(|start| file.path.starts_with(start)) || !contains(&file.m, b"clamp") {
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

/// The end of the last call that clamps the number of the expression, so that a change of any of its
/// clamps counts.
fn clamped(m: &[u8], expression: Span) -> Option<usize> {
    let (mut expression, mut last) = (expression, None);
    while let Some((longer, clamp)) = followed(m, expression) {
        expression = longer;
        last = last.max(clamp);
    }
    last
}

/// The expression with what comes next after it, and the end of the last call in that part that clamps
/// the number. `None` where the rule does not follow the number.
fn followed(m: &[u8], (start, end): Span) -> Option<(Span, Option<usize>)> {
    let at = skip_ws(m, end);
    match m.get(at)? {
        b'?' => Some(((start, at + 1), None)),
        b'.' => {
            let name = skip_ws(m, at + 1);
            let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
            let open = skip_turbofish(m, skip_ws(m, to));
            let close = matching(m, open).filter(|_| m[open] == b'(')?;
            let method = std::str::from_utf8(&m[name..to]).ok()?;
            let longer = (start, close + 1);
            if method == "clamp" {
                return Some((longer, Some(close)));
            }
            if !KEEPS_VALUE.contains(&method) {
                return None;
            }
            // The closure of a `filter` decides about the number and does not change it.
            if method == "filter" {
                return Some((longer, None));
            }
            let arguments = split_args(m, open + 1, close);
            let clamp = arguments.iter().filter_map(|&argument| clamped_in_closure(m, argument)).max();
            // `.map(|v| in_range(v, …))`: the methods after it get a checked number, and [`fallback_call`]
            // follows a param that is read for its fallback. `.map(|_| …)` can read the param again. The
            // closure of `unwrap_or_else` gets an error, not the number.
            if clamp.is_none()
                && matches!(method, "and_then" | "map" | "map_or" | "map_or_else")
                && let Some((name, body)) = arguments.last().and_then(|&argument| closure(m, argument))
                && words(m, name, body.0, body.1).into_iter().any(|at| !is_field(m, at))
                && !unchecked(m, name, body)
            {
                return None;
            }
            Some((longer, clamp))
        }
        b'a' if m[at..].starts_with(b"as ") => {
            let kind = skip_ws(m, at + "as ".len());
            Some(((start, kind + m[kind..].iter().take_while(|&&c| is_ident(c)).count()), None))
        }
        b',' => Some((fallback_call(m, start)?, None)),
        // `number_or(…)? / 100.0` inside parentheses: the methods after them get the result.
        b'*' | b'/' | b'+' | b'-' | b')' => {
            if let Some(call) = fallback_call(m, start) {
                return Some((call, None));
            }
            let open = enclosing_open(m, start).filter(|&open| m[open] == b'(')?;
            if m[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) && !after_keyword(m, open) || matches!(c, b'!' | b'>')) {
                return None;
            }
            Some(((open, matching(m, open)? + 1), None))
        }
        _ => None,
    }
}

/// The whole expression of the method call that takes the number at `at` for its fallback:
/// `given.unwrap_or(number_or(…)?)`. The methods after the call can get that number.
fn fallback_call(m: &[u8], at: usize) -> Option<Span> {
    let open = enclosing_open(m, at).filter(|&open| m[open] == b'(')?;
    let close = matching(m, open)?;
    let before = m[..open].trim_ascii_end();
    let name = before.iter().rposition(|&c| !is_ident(c))? + 1;
    let takes_fallback = matches!(&before[name..], b"map_or" | b"map_or_else" | b"unwrap_or" | b"unwrap_or_else");
    let first = split_args(m, open + 1, close).first().is_some_and(|&(from, to)| from <= at && at < to);
    (takes_fallback && first && m[..name].trim_ascii_end().ends_with(b".")).then(|| (skip_ws(m, receiver(m, name).0), close + 1))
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

/// The end of the last call with which a closure clamps its own parameter: `|v| v.clamp(1.0, 500.0)`. A
/// clamped number that is only compared (`|v| v == v.clamp(0.0, 1.0)`) does not count.
fn clamped_in_closure(m: &[u8], argument: Span) -> Option<usize> {
    let (name, (from, to)) = closure(m, argument)?;
    let clamps = calls_at(m, from, to).into_iter().filter(|(_, called, method)| *method && called == "clamp");
    let own = clamps.filter_map(|(at, ..)| {
        let number = receiver(m, at);
        let close = matching(m, skip_ws(m, at + "clamp".len()))?;
        (unchecked(m, name, number) && !replaced(m, name, (from, at)) && !compared(m, (number.0, close + 1))).then_some(close)
    });
    own.max()
}

/// Whether the word at `at` is a field, as in `defaults.v`. `0..v` ends with a local.
fn is_field(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    before.ends_with(b".") && !before.ends_with(b"..")
}

/// Whether the code reads the local `name` anywhere but in the arguments of `in_range`, which checks it.
/// A block in the arguments can leave before the check, so what it reads counts as unchecked.
fn unchecked(m: &[u8], name: &[u8], (from, to): Span) -> bool {
    let checked = |at: usize| {
        std::iter::successors(enclosing_open(m, at), |&open| enclosing_open(m, open))
            .take_while(|&open| open >= from && m[open] != b'{')
            .any(|open| m[open] == b'(' && words(m, b"in_range", from, open).last().is_some_and(|&call| skip_ws(m, call + "in_range".len()) == open))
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
    ["==", "!=", "<=", ">=", " <", " >"].iter().any(|sign| before.trim_end().ends_with(sign))
        || ["==", "!=", "<", ">"].iter().any(|sign| after.trim_start().starts_with(sign))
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
        ] {
            assert_eq!(in_command(body), 1, "{body}");
        }
    }

    #[test]
    fn a_checked_param_and_another_number_are_not_reported() {
        for body in [
            "    let sides = number_in(p, \"sides\", 6.0, (3.0, 1000.0), C)?;",
            "    let t = number_in(p, \"t\", 0.5, (0.0, 1.0), C)?.clamp(0.05, 0.95);",
            "    let r = number_or(p, \"radius\", 40.0, C)?.max(0.0);",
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
            "    let k = number_given(p, \"k\", C)?.map(|v| in_range(v, \"k\", UNIT, C)).transpose()?.unwrap_or(number_in(p, \"other\", 0.5, UNIT, C)?).clamp(0.05, 0.95);",
            "    let k = number_given(p, \"k\", C)?.map_or(Ok(0.5), |v| in_range(v, \"k\", UNIT, C))?.clamp(0.05, 0.95);",
            "    let k = width.map_or(0.5, |w| w.min(f64_or(p, \"k\", 0.5))).clamp(0.05, 0.95);",
            "    let k = scaled(number_or(p, \"k\", 0.0, C)?, 2.0).clamp(0.0, 1.0);",
            "    let c = scaled(number_or(p, \"c\", 0.0, C)? / 2.0).clamp(0.0, 1.0);",
            "    let t = stop.get(\"offset\").and_then(Value::as_f64).map(|t| t.clamp(0.0, 1.0));",
        ] {
            assert_eq!(in_command(body), 0, "{body}");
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
        for src in [branches, chain] {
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
