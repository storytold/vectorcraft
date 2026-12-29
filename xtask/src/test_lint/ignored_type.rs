//! The `ignored-type` rule: a command param of another type that counts as left out.
//!
//! `str_param(p, "axis").unwrap_or("vertical")`, `p.get("size").and_then(Value::as_f64).unwrap_or(12.0)` and
//! `bool_or(p, "copy", false)` give the default for `{"axis": 5}`, `{"size": "12 pt"}` and `{"copy": "true"}`
//! as they do for `{}`, so the command does something other than it was asked and answers that all went
//! well. `text_param`, `number_or`, `switch_or`, `index_opt` and `choice` give an error for a value of
//! another type.
//!
//! In the code of the commands that ships, the rule reports a `bool_or` with a literal key on `p` or
//! `params`. It also reports a `str_param` with a literal key, and a `get` with a literal key on `p` or
//! `params` that an `and_then(Value::as_…)` reads, when the result goes to a fallback (`unwrap_or`,
//! `map_or`, `is_some`, `== Some(…)`) or to a `match` that accepts `None` without an error. It
//! reads the arms in order and checks the first one whose pattern has `None` or `_`, including as an
//! alternative. It goes on to the arms after it when that arm has a guard and returns an error, or when
//! the guard holds only for a param that was left out. The rule follows adapters such as `map` and
//! `filter`. It skips `if let`, `ok_or_else` and an `if` that tests `is_none()` and directly returns an
//! error. It also skips a key that the same function gives to another call with the params, such as
//! `check_numbers(p, &["size"], C)`. These do not count as such a call: `p.get("size").is_some()`, a
//! call in a function declared inside that function, and another `bool_or`, `str_param` or
//! `and_then(Value::as_…)` read that does not lead to an error.

use super::flow::{Callable, Span, arguments, callables, receiver, unborrowed};
use super::loops::shipped;
use super::{
    File, Hit, Rule, arm_end, block_arm_end, calls_at, enclosing_open, is_ident, match_arm_arrow, matching, skip_turbofish, skip_ws, split_args,
    statement_end,
};

/// Where the commands read their params.
const COMMANDS: [&str; 3] = ["crates/engine/src/cmd/", "crates/engine/src/cmd.rs", "crates/ui-egui/src/menus/"];

/// The methods that pass on a `None`.
const ADAPTERS: [&str; 5] = ["and_then", "cloned", "copied", "filter", "map"];

/// The methods that take a `None` for a param that was left out.
const FALLBACKS: [&str; 9] =
    ["is_none", "is_none_or", "is_some", "is_some_and", "map_or", "map_or_else", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];

/// A param read by a literal key: the literal with its quotes, and what becomes of a value of another type.
struct Read {
    at: usize,
    key: Span,
    outcome: Outcome,
}

/// What the code after a read does with a value of another type.
#[derive(Clone, Copy, PartialEq)]
enum Outcome {
    /// A default replaces it. The fallback ends at the index.
    Default(usize),
    /// It is an error, or the read still gives the value itself (`p.get("size")`).
    Kept,
    /// It counts as left out, and no error or default follows directly (`if let`, `let axis = str_param(p, "axis");`).
    Dropped,
}

/// Finds command params that take a default when given a value of the wrong type.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !COMMANDS.iter().any(|start| file.path.starts_with(start)) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let reads: Vec<Read> = calls_at(m, 0, m.len()).into_iter().filter_map(|(at, name, method)| read(file, m, at, &name, method)).collect();
    if !reads.iter().any(|read| matches!(read.outcome, Outcome::Default(_))) {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for read in &reads {
        let Outcome::Default(end) = read.outcome else { continue };
        if checked(file, m, &all, &reads, read) {
            continue;
        }
        let key = String::from_utf8_lossy(&file.src[read.key.0 + 1..read.key.1 - 1]);
        let mut hit = file.hit(read.at, Rule::IgnoredType, "", format!("a `{key}` of another type counts as left out"));
        hit.last = hit.last.max(file.lines.of(end));
        hits.push(hit);
    }
    hits
}

/// The param that the call `name` at `at` reads, when its key is a literal.
fn read(file: &File, m: &[u8], at: usize, name: &str, method: bool) -> Option<Read> {
    let arguments = arguments(m, at);
    let (from, key, typed) = match (name, method, arguments.as_slice()) {
        ("str_param", false, [_, key]) => (at, *key, true),
        // The default is an argument, so the call itself is the fallback.
        ("bool_or", false, [params, key, _]) if is_params(m, *params) => {
            let key = literal(m, *key)?;
            let end = matching(m, skip_ws(m, at + name.len()))?;
            return Some(Read { at, key, outcome: Outcome::Default(end) });
        }
        ("get", true, [key]) => {
            let (from, to) = receiver(m, at);
            if !matches!(m[from..to].trim_ascii(), b"p" | b"params") {
                return None;
            }
            (skip_ws(m, from), *key, false)
        }
        _ => return None,
    };
    let key = literal(m, key)?;
    let end = matching(m, skip_turbofish(m, skip_ws(m, at + name.len())))? + 1;
    Some(Read { at, key, outcome: outcome(file, m, (from, end), key, typed) })
}

/// Checks for a keyword before the call, including a call with a module path.
fn follows_keyword(m: &[u8], start: usize, keyword: &[u8]) -> bool {
    let path = m[..start].iter().rposition(|&c| !is_ident(c) && c != b':').map_or(0, |i| i + 1);
    m[..path].trim_ascii_end().strip_suffix(keyword).is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)))
}

/// What the `match` on the read in `start..end` of the param `key` does with a `None`: the outcome of the first
/// arm that takes it. `None` when the read is not matched on, or no pattern has a `None` or a `_`.
fn matched(file: &File, m: &[u8], (start, end): Span, key: Span) -> Option<Outcome> {
    if !follows_keyword(m, start, b"match") {
        return None;
    }
    let open = skip_ws(m, end);
    let close = matching(m, open).filter(|_| m[open] == b'{')?;
    let mut arm = skip_ws(m, open + 1);
    while arm < close {
        let arrow = match_arm_arrow(m, arm, close)?;
        let guard = guard(m, (arm, arrow));
        let from = skip_ws(m, arrow + 2);
        let to = block_arm_end(m, from).unwrap_or_else(|| arm_end(m, from).min(close));
        if takes_none(m, (arm, guard.map_or(arrow, |condition| condition - 2))) {
            let body = m[from..to].trim_ascii_end();
            let last = if body.starts_with(b"{") && matching(body, 0) == body.len().checked_sub(1) {
                last_statement(&body[1..body.len() - 1])
            } else {
                body
            };
            let refused = returns_err(last);
            // An arm with a guard can still pass a `None` on to the arms after it: when it returns an error, and
            // when its default is only for a param that was left out (`None if p.get("axis").is_none()`).
            let passes_on = if refused { guard.is_some() } else { needs_left_out(file, m, (arm, arrow), key) };
            if !passes_on {
                return Some(if refused { Outcome::Kept } else { Outcome::Default((from + body.len()).saturating_sub(1)) });
            }
        }
        arm = skip_ws(m, to);
        if m.get(arm) == Some(&b',') {
            arm = skip_ws(m, arm + 1);
        }
    }
    None
}

/// Whether the pattern of a `match` arm, without its guard, has a `None` or a `_` outside brackets.
fn takes_none(m: &[u8], (from, to): Span) -> bool {
    let mut at = from;
    while at < to {
        if matches!(m[at], b'(' | b'[' | b'{')
            && let Some(close) = matching(m, at)
        {
            at = close + 1;
            continue;
        }
        let word = m[at..to].iter().take_while(|&&c| is_ident(c)).count();
        if matches!(&m[at..at + word], b"None" | b"_") {
            return true;
        }
        at += word.max(1);
    }
    false
}

/// Whether the guard between a pattern and its arrow holds only when the param `key` (the literal with its
/// quotes) was left out: `p.get("axis").is_none()`, alone or joined to other conditions by `&&`.
fn needs_left_out(file: &File, m: &[u8], (from, arrow): Span, key: Span) -> bool {
    let Some(mut part) = guard(m, (from, arrow)) else { return false };
    let key = &file.src[key.0..key.1];
    let is_test = |from: usize, to: usize| {
        let condition: Vec<u8> = file.src[from..to].iter().copied().filter(|c| !c.is_ascii_whitespace()).collect();
        [&b"p.get("[..], b"params.get("].iter().any(|&get| condition == [get, key, b").is_none()"].concat())
    };
    let mut found = false;
    let mut at = part;
    while at < arrow {
        if matches!(m[at], b'(' | b'[' | b'{')
            && let Some(close) = matching(m, at)
        {
            at = close;
        } else if m[at..].starts_with(b"||") {
            return false;
        } else if m[at..].starts_with(b"&&") {
            found |= is_test(part, at);
            at += 1;
            part = at + 1;
        }
        at += 1;
    }
    found || is_test(part, arrow)
}

/// The end of an `if` outside brackets between a pattern of a `match` arm and its arrow.
fn guard(m: &[u8], (from, arrow): Span) -> Option<usize> {
    let mut at = from;
    while at < arrow {
        if matches!(m[at], b'(' | b'[' | b'{')
            && let Some(close) = matching(m, at)
        {
            at = close;
        } else if m[at..].starts_with(b"if") && !is_ident(m[at - 1]) && !is_ident(m[at + 2]) {
            return Some(at + 2);
        }
        at += 1;
    }
    None
}

/// Finds the last statement or expression at the top level of a block body.
fn last_statement(body: &[u8]) -> &[u8] {
    let mut from = skip_ws(body, 0);
    let mut last = &body[..0];
    while from < body.len() {
        let end = block_arm_end(body, from).unwrap_or_else(|| statement_end(body, from));
        let next = skip_ws(body, end);
        let end = next + usize::from(body.get(next) == Some(&b';'));
        last = &body[from..end];
        from = skip_ws(body, end);
    }
    last.trim_ascii()
}

/// Checks for a bare `Err` call or a `return Err` with an optional semicolon.
fn returns_err(statement: &[u8]) -> bool {
    let call = match statement.strip_prefix(b"return").filter(|rest| rest.first().is_some_and(u8::is_ascii_whitespace)) {
        Some(rest) => rest.strip_suffix(b";").unwrap_or(rest).trim_ascii(),
        None => statement,
    };
    let Some(args) = call.strip_prefix(b"Err").map(<[u8]>::trim_ascii_start) else { return false };
    args.starts_with(b"(") && matching(args, 0) == args.len().checked_sub(1)
}

/// Checks whether the `is_none()` condition leads straight to a return of `Err`.
fn none_returns_error(m: &[u8], (start, end): Span) -> bool {
    let block = skip_ws(m, end);
    if !follows_keyword(m, start, b"if") || m.get(block) != Some(&b'{') {
        return false;
    }
    let Some(after_return) = m[block + 1..].trim_ascii_start().strip_prefix(b"return") else { return false };
    if !after_return.first().is_some_and(u8::is_ascii_whitespace) {
        return false;
    }
    let Some(call) = after_return.trim_ascii_start().strip_prefix(b"Err").map(<[u8]>::trim_ascii_start) else { return false };
    call.starts_with(b"(") && matching(call, 0).is_some_and(|close| matches!(call.get(skip_ws(call, close + 1)), Some(b';' | b'}')))
}

/// The span of the argument without the space around it, when it is one string literal.
fn literal(m: &[u8], (from, to): Span) -> Option<Span> {
    let from = skip_ws(m, from);
    let to = from + m.get(from..to)?.trim_ascii_end().len();
    let quoted = to > from + 1 && m[from] == b'"' && m[to - 1] == b'"' && !m[from + 1..to - 1].contains(&b'"');
    quoted.then_some((from, to))
}

/// What the code does with a value of another type for the param `key`, read in `start..end`, after the methods
/// that pass on a `None`. `typed`: the read already gives a `None` for such a value.
fn outcome(file: &File, m: &[u8], (start, end): Span, key: Span, mut typed: bool) -> Outcome {
    let mut at = end;
    loop {
        at = skip_ws(m, at);
        // What the read gives when nothing below knows the code after it.
        let unknown = if typed { Outcome::Dropped } else { Outcome::Kept };
        if typed && [&b"=="[..], b"!="].iter().any(|equals| m[at..].starts_with(equals)) {
            return Outcome::Default(at + 1);
        }
        if m.get(at) != Some(&b'.') {
            return match matched(file, m, (start, at), key) {
                Some(outcome) if typed => outcome,
                None if typed && else_returns_err(m, at) => Outcome::Kept,
                _ => unknown,
            };
        }
        let name = skip_ws(m, at + 1);
        let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, to));
        let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return unknown };
        let Ok(method) = std::str::from_utf8(&m[name..to]) else { return unknown };
        if typed && FALLBACKS.contains(&method) {
            let refused = method == "is_none" && none_returns_error(m, (start, close + 1));
            return if refused { Outcome::Kept } else { Outcome::Default(close) };
        }
        if typed && matches!(method, "ok_or" | "ok_or_else") {
            return Outcome::Kept;
        }
        if !ADAPTERS.contains(&method) {
            return unknown;
        }
        typed |= method == "and_then" && reads_type(file.src[open + 1..close].trim_ascii());
        at = close + 1;
    }
}

/// Whether the `else` of a `let … else` at `at` ends with an error.
fn else_returns_err(m: &[u8], at: usize) -> bool {
    let open = skip_ws(m, at + "else".len());
    m[at..].starts_with(b"else")
        && m.get(open) == Some(&b'{')
        && matching(m, open).is_some_and(|close| returns_err(last_statement(&m[open + 1..close])))
}

/// Whether the argument of an `and_then` is `Value::as_str` or another reader of one type.
fn reads_type(argument: &[u8]) -> bool {
    let path = argument.strip_prefix(b"serde_json::").unwrap_or(argument);
    path.strip_prefix(b"Value::as_").is_some_and(|kind| kind.iter().all(|&c| is_ident(c)))
}

/// Whether the key at `at` goes to a call that can refuse the value: one that also takes the params, as
/// `check_numbers(p, &["size"], C)`, or `p.get("size")`. A key in a list that a loop or an iterator goes
/// through counts too. A call that only tells whether the param was given (`given(p, "size").is_some()`)
/// does not.
fn refusing(m: &[u8], at: usize) -> bool {
    let mut open = enclosing_open(m, at);
    while let Some(from) = open.filter(|&from| m[from] == b'[') {
        let before = m[..from].trim_ascii_end();
        let before = before.strip_suffix(b"&").unwrap_or(before).trim_ascii_end();
        let listed = before.strip_suffix(b"in").is_some_and(|b| b.last().is_some_and(u8::is_ascii_whitespace));
        if listed || matching(m, from).is_some_and(|close| m.get(skip_ws(m, close + 1)) == Some(&b'.')) {
            return true;
        }
        open = enclosing_open(m, from);
    }
    let Some(open) = open.filter(|&open| m[open] == b'(') else { return false };
    let Some(close) = matching(m, open) else { return false };
    let after = &m[skip_ws(m, close + 1)..];
    if after.starts_with(b".is_some()") || after.starts_with(b".is_none()") {
        return false;
    }
    let name = m[..open].iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    (&m[name..open] == b"get" && is_params(m, receiver(m, name))) || split_args(m, open + 1, close).into_iter().any(|span| is_params(m, span))
}

/// Whether the expression is `p` or `params`, borrowed or not.
fn is_params(m: &[u8], span: Span) -> bool {
    let (from, to) = unborrowed(m, span);
    matches!(&m[from..to], b"p" | b"params")
}

/// Whether the function around `read` gives the same key to another call, which can refuse the value. A
/// function declared in it does not count: nothing says that it runs. Another read counts only when a value of
/// another type is an error there, or when it gives the value itself.
fn checked(file: &File, m: &[u8], all: &[Callable], reads: &[Read], read: &Read) -> bool {
    let holds = |c: &&Callable| c.scope.is_none() && c.span.0 <= read.at && read.at < c.span.1;
    let Some(function) = all.iter().filter(holds).min_by_key(|c| c.span.1 - c.span.0) else { return false };
    let key = &file.src[read.key.0..read.key.1];
    let (start, end) = function.span;
    let nested: Vec<Span> = all.iter().filter(|c| c.scope.is_none() && start < c.span.0 && c.span.1 <= end).map(|c| c.span).collect();
    (start..end).any(|at| {
        let given = m[at] == b'"' && file.src[at..].starts_with(key) && refusing(m, at);
        given
            && !nested.iter().any(|&(from, to)| from <= at && at < to)
            && !reads.iter().any(|other| other.key.0 == at && other.outcome != Outcome::Kept)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const COMMAND: &str = "crates/engine/src/cmd/cut.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "ignored-type").collect()
    }

    fn in_command(body: &str) -> usize {
        hits_in(COMMAND, &format!("fn cut(s: &mut Session, p: &Value) -> Result<Value> {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_param_of_another_type_that_takes_the_default_is_reported() {
        for body in [
            "    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let axis = super::str_param(p, \"axis\").unwrap_or_default();",
            "    let smooth = str_param(p, \"to\") == Some(\"smooth\");",
            "    let out = str_param(p, \"which\") != Some(\"in\");",
            "    let named = str_param(p, \"name\").is_some();",
            "    if str_param(p, \"name\").is_none() { note(\"give a name\"); }",
            "    let copy = bool_or(p, \"copy\", false);",
            "    let copy = !super::bool_or(&params, \"copy\", s.prefs.copies(&[1, 2]));",
            "    let given = p.get(\"copy\").is_some();\n    let copy = bool_or(p, \"copy\", false);",
            "    let keeps = bool_or(source, \"keepModel\", bool_or(p, \"keepModel\", false));",
            "    let name = str_param(p, \"name\")\n        .map(str::trim)\n        .filter(|n| !n.is_empty())\n        .unwrap_or(\"New Symbol\");",
            "    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    let size = p.get(\"size\").filter(|v| !v.is_null()).and_then(serde_json::Value::as_f64).map_or(12.0, f64::abs);",
            "    let on = params.get(\"on\").and_then(Value::as_bool).unwrap_or(true);",
            "    let fill = match str_param(p, \"to\") {\n        Some(\"fill\") => true,\n        Some(_) => return Err(bad(C, \"x\")),\n        None => kind.fills(),\n    };",
            "    match str_param(p, \"axis\") { Some(\"horizontal\") => x, _ => y }",
            "    match str_param(p, \"format\") { None | Some(\"json\") => false, Some(_) => true }",
            "    match str_param(p, \"format\") { Some(\"json\") | None => false, Some(_) => true }",
            "    match super::str_param(p, \"key\") {\n        None => Ok(all),\n        Some(k) => one(k),\n    }",
            "    let folder = match str_param(p, \"folder\").filter(|f| !f.is_empty()) {\n        Some(f) => f,\n        None => beside(st),\n    };",
            "    let size = match p.get(\"size\").and_then(Value::as_f64) {\n        Some(size) => size,\n        None => 12.0,\n    };",
            "    let name = match str_param(p, \"name\") {\n        Some(n) => n,\n        None => {\n            count += 1;\n            \"New\"\n        }\n    };",
            "    match str_param(p, \"axis\") {\n        Some(_) => Ok(x),\n        None => {\n            if strict { return Err(bad(C, \"axis\")); }\n            Ok(y)\n        }\n    }",
            // With a guard, the `None` can go on to the wildcard arm.
            "    match str_param(p, \"axis\") {\n        None | Some(\"\") if strict => return Err(bad(C, \"axis\")),\n        Some(axis) => axis,\n        _ => \"both\",\n    }",
            "    match str_param(p, \"axis\") {\n        None if strict => return Err(bad(C, \"axis\")),\n        Some(axis) => axis,\n        _ => \"both\",\n    }",
            "    match str_param(p, \"axis\") { None if other == None => Err(bad(C, \"axis\")), Some(_) => Ok(x), _ => Ok(y) }",
            // With the guard true, the default is taken before the arm that returns an error.
            "    match str_param(p, \"axis\") { None | Some(\"\") if lenient => Ok(y), Some(_) => Ok(x), None => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if lenient => Ok(y), Some(_) => Ok(x), None => Err(bad(C, \"axis\")) }",
            // The guard does not say that this param was left out.
            "    match str_param(p, \"axis\") { None | Some(\"\") if hint.is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if p.get(\"mode\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if !p.get(\"axis\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if p.get(\"axis\").is_none() || lenient => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            // The guard is on the wildcard arm.
            "    match str_param(p, \"axis\") {\n        Some(axis) => Ok(axis),\n        _ if lenient => Ok(\"both\"),\n        _ => Err(bad(C, \"axis\")),\n    }",
            "    match str_param(p, \"axis\") { Some(\"x\") => Ok(x), Some(\"\") | _ if lenient => Ok(y), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { Some(axis) => Ok(axis), _ if strict => Err(bad(C, \"axis\")), _ => Ok(\"both\") }",
            // Another read that counts the value as left out too.
            "    let _axis = str_param(p, \"axis\");\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if let Some(axis) = str_param(p, \"axis\") { note(axis); }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let Some(axis) = str_param(p, \"axis\") else { return Ok(json!({})) };\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let _size = p.get(\"size\").and_then(Value::as_f64);\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            // A function declared in the command, which nothing calls.
            "    fn check(p: &Value) -> Result<()> {\n        text_param(p, \"axis\", C)?;\n        Ok(())\n    }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            // Asking whether the param was given does not refuse another type.
            "    let given = p.get(\"axis\").is_some();\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let given = given(p, \"axis\").is_some();\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            // A key that the function writes to its answer, or names in a message.
            "    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");\n    reply.insert(\"axis\", json!(axis));",
            "    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");\n    note(\"axis\");",
            "    let name = str_param(p, \"name\").unwrap_or(\"A\");\n    Ok(json!({\"name\": name}))",
        ] {
            assert_eq!(in_command(body), 1, "{body}");
        }
        // Neither read refuses the value for the other.
        assert_eq!(in_command("    if str_param(p, \"name\").is_none() {}\n    str_param(p, \"name\").unwrap_or(\"A\");"), 2);
        assert_eq!(in_command("    if bool_or(p, \"copy\", false) {}\n    bool_or(p, \"copy\", false);"), 2);
    }

    #[test]
    fn a_param_that_is_refused_or_that_no_default_replaces_is_not_reported() {
        for body in [
            "    let axis = text_param(p, \"axis\", C)?.unwrap_or(\"vertical\");",
            "    let name = str_param(p, \"name\").ok_or_else(|| bad(C, \"missing `name`\"))?;",
            "    if str_param(p, \"name\").is_none() { return Err(bad(C, \"give a name\")); }",
            "    let name = str_param(p, \"name\").map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| bad(C, \"missing `name`\"))?;",
            "    let Some(size) = p.get(\"size\").and_then(Value::as_f64) else { return Err(bad(C, \"missing `size`\")) };",
            "    check_numbers(p, &[\"size\", \"x\"], C)?;\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    for key in [\"size\", \"x\"] {\n        number_or(p, key, 0.0, C)?;\n    }\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    [\"size\", \"x\"].iter().try_for_each(|key| check(p, key))?;\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    if let Some(v) = p.get(\"size\") {\n        size_of(v)?;\n    }\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    text_param(p, \"name\", C)?;\n    let named = str_param(p, \"name\").is_some();",
            "    let given = p.get(\"size\").is_some();",
            "    let smooth = match str_param(p, \"to\") {\n        Some(\"smooth\") => true,\n        _ => return Err(bad(C, \"x\")),\n    };",
            "    match str_param(p, \"axis\") { Some(\"horizontal\") => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { Some(_) => Ok(x), None => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if p.get(\"axis\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if (a || b) && p.get(\"axis\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(params, \"axis\") { None if params.get(\"axis\").is_none() && a => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            // A `None` or a `_` in the guard or the body of another arm.
            "    match str_param(p, \"axis\") {\n        Some(axis) if hint == None => Ok(axis),\n        Some(axis) => Ok(axis),\n        None => Err(bad(C, \"axis\")),\n    }",
            "    match str_param(p, \"axis\") { Some(axis) if matches!(hint, _ if a) || None == hint => Ok(axis), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { Some(axis) => hint == None, _ => return Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { Some(_) => Ok(x), _ if p.get(\"axis\").is_none() => Ok(y), _ => Err(bad(C, \"axis\")) }",
            // Another read that gives an error for the value.
            "    let axis = str_param(p, \"axis\").ok_or_else(|| bad(C, \"axis\"))?;\n    let named = str_param(p, \"axis\").is_some();",
            "    let Some(axis) = str_param(p, \"axis\") else { return Err(bad(C, \"axis\")) };\n    let named = str_param(p, \"axis\").is_some();",
            "    if str_param(p, \"axis\").is_none() { return Err(bad(C, \"axis\")); }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    match str_param(p, \"axis\") { Some(_) => note(), _ => return Err(bad(C, \"axis\")) }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    match str_param(p, \"axis\") { None | Some(\"\") => Err(bad(C, \"axis\")), _ => Ok(x) }",
            "    match str_param(p, \"axis\") { None | Some(\"\") if strict => Err(bad(C, \"axis\")), Some(_) => Ok(x), None => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"op\") {\n        Some(o) => run(o, match hint { None => 1, Some(n) => n }),\n        None => Err(bad(C, \"missing op\")),\n    }",
            "    match str_param(p, \"op\") {\n        Some(o) => run(o),\n        None => return Err(bad(C, \"missing op\")),\n    }",
            "    match str_param(p, \"op\") {\n        Some(o) => run(o),\n        None => {\n            let known = ops();\n            return Err(bad(C, known));\n        }\n    }",
            "    match str_param(p, \"axis\") { Some(_) => Ok(x), None => { if report { note(); } Err(bad(C, \"axis\")) } }",
            "    match str_param(p, \"axis\") { Some(_) => Ok(x), None => { note(); return Err(bad(C, \"axis\")) } }",
            "    match text_param(p, \"key\", C)? {\n        None => Ok(all),\n        Some(k) => one(k),\n    }",
            "    let copy = switch_or(p, \"copy\", false, C)?;",
            "    check_switches(p, &[\"copy\", \"big\"], C)?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let copy = bool_or(p, key, false);",
            "    let copy = bool_or(entry, \"copy\", false);",
            "    let first = p.get(\"names\").and_then(first_name).unwrap_or(\"A\");",
            // The value of a stored object, and a key that is no literal.
            "    let size = saved.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    let size = p.get(key).and_then(Value::as_f64).unwrap_or(12.0);",
        ] {
            assert_eq!(in_command(body), 0, "{body}");
        }
    }

    #[test]
    fn a_check_in_another_function_does_not_count() {
        let src = "fn check(p: &Value) -> Result<()> {\n    text_param(p, \"axis\", C)?;\n    Ok(())\n}\n\
            fn cut(p: &Value) {\n    str_param(p, \"axis\").unwrap_or(\"vertical\");\n}\n";
        assert_eq!(hits_in(COMMAND, src).iter().map(|h| h.line).collect::<Vec<_>>(), [6]);
    }

    #[test]
    fn only_the_commands_that_ship_are_read() {
        let src = "fn cut(p: &Value) {\n    str_param(p, \"axis\").unwrap_or(\"vertical\");\n}\n";
        for path in [COMMAND, "crates/engine/src/cmd.rs", "crates/ui-egui/src/menus/run.rs"] {
            assert_eq!(hits_in(path, src).len(), 1, "{path}");
        }
        for path in ["crates/svg/src/import.rs", "crates/engine/src/cmd/tests.rs", "xtask/src/main.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in(COMMAND, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_names_the_key_and_takes_a_reason() {
        let src = "fn cut(p: &Value) {\n    str_param(p, \"axis\")\n        .unwrap_or(\"vertical\");\n}\n";
        let found = hits_in(COMMAND, src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(2, "a `axis` of another type counts as left out")]);
        assert!(touches(&found[0], Some(&[3].into())), "the line of the default");
        assert!(!touches(&found[0], Some(&[1].into())), "the line above the read");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("ignored-type") && failed.contains("text_param"), "{failed}");
        let allowed = src.replace("    str_param", "    // test-lint: allow ignored-type the caller checked it\n    str_param");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(COMMAND, &allowed), []);
    }

    #[test]
    fn the_hit_includes_the_default_arm_body() {
        let src = "fn cut(p: &Value) {\n    match str_param(p, \"axis\") {\n        None => {\n            default_axis()\n        }\n        Some(axis) => axis,\n    }\n}\n";
        let found = hits_in(COMMAND, src);
        assert_eq!(found.len(), 1);
        assert!(touches(&found[0], Some(&[4].into())));
        assert!(!touches(&found[0], Some(&[6].into())));
    }
}
