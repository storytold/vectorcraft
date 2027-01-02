//! The `ignored-type` rule: a command param of another type that counts as left out.
//!
//! `str_param(p, "axis").unwrap_or("vertical")`, `p.get("size").and_then(Value::as_f64).unwrap_or(12.0)`,
//! `f64_or(p, "size", 12.0)` and `bool_or(p, "copy", false)` give the default for `{"axis": 5}`,
//! `{"size": "12 pt"}` and `{"copy": "true"}` as they do for `{}`, so the command does something other than
//! it was asked and answers that all went well. `text_param`, `number_or`, `switch_or`, `index_opt` and
//! `choice` give an error for a value of another type.
//!
//! In the code of the commands that ships, the rule reports a `bool_or` or an `f64_or` with a literal key on
//! `p` or `params`. It also reports a `str_param` with a literal key, and a `get` with a literal key on `p` or
//! `params` that an `and_then(Value::as_…)` reads, when the result goes to a fallback (`unwrap_or`,
//! `map_or`, `is_some`, `== Some(…)`) or to a `match` that accepts `None` without an error. It
//! reads the arms in order and checks the first one whose pattern has `None` or `_`, including as an
//! alternative. It goes on to the arms after it when that arm has a guard and returns an error, or when
//! the guard holds only for a param that was left out. The rule follows adapters such as `map` and
//! `filter`. It skips `if let`, `ok_or_else` and an `if` that tests `is_none()` and directly returns an
//! error. It also skips a key that the same function gives to another call with the same params object,
//! such as `check_numbers(p, &["size"], C)`, also when a loop or an iterator over a list of keys makes the
//! call. These do not count as such a call: `p.get("size").is_some()`, a call in a function declared inside
//! that function or in a closure that is not called, a call whose error the code drops
//! (`let _ = switch_or(…);`), a call in a closure whose own error the code drops (`check().ok();`), and another
//! `bool_or`, `f64_or`, `str_param` or `and_then(Value::as_…)` read that does not lead to an error. An error that
//! a `break` or a `continue` before it can skip, on the way to the read, does not count, and neither does an
//! `if let None` in a condition that can leave it out for a param that was given.

use super::flow::{Callable, IN_ORDER, Span, arguments, callables, can_run_by, conditions, receiver, unborrowed};
use super::loops::{is_word, jump_target, shipped};
use super::os_paths::grouping_paren;
use super::{
    File, Hit, Rule, arm_end, block_arm_end, calls_at, closure_params_end, enclosing_open, int_literal, is_ident, let_pattern_end, match_arm_arrow,
    matching, skip_turbofish, skip_ws, split_args, statement_end, statement_start, turbofish_head, words,
};

/// Where the commands read their params.
const COMMANDS: [&str; 3] = ["crates/engine/src/cmd/", "crates/engine/src/cmd.rs", "crates/ui-egui/src/menus/"];

/// The methods that pass on a `None`.
const ADAPTERS: [&str; 5] = ["and_then", "cloned", "copied", "filter", "map"];

/// The methods that take a `None` for a param that was left out.
const FALLBACKS: [&str; 9] =
    ["is_none", "is_none_or", "is_some", "is_some_and", "map_or", "map_or_else", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];

/// The methods of an iterator that can leave out some of its items.
const PARTIAL: [&str; 9] = ["filter", "filter_map", "map_while", "nth", "skip", "skip_while", "step_by", "take", "take_while"];

/// A param that the code reads: the object it is in ([`object_name`]), and its key as written (a literal with
/// its quotes, or the name that a loop gives it).
struct Param {
    object: String,
    key: Span,
}

/// A param read by a literal key, and what becomes of a value of another type.
struct Read {
    at: usize,
    param: Param,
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
        if checked(file, m, &all, read) {
            continue;
        }
        let key = String::from_utf8_lossy(&file.src[read.param.key.0 + 1..read.param.key.1 - 1]);
        let mut hit = file.hit(read.at, Rule::IgnoredType, "", format!("a `{key}` of another type counts as left out"));
        hit.last = hit.last.max(file.lines.of(end));
        hits.push(hit);
    }
    hits
}

/// The param that the call `name` at `at` reads, when its key is a literal.
fn read(file: &File, m: &[u8], at: usize, name: &str, method: bool) -> Option<Read> {
    let arguments = arguments(m, at);
    let (from, object, key, typed) = match (name, method, arguments.as_slice()) {
        ("str_param", false, [params, key]) => (at, *params, *key, true),
        // The default is an argument, so the call itself is the fallback.
        ("bool_or" | "f64_or", false, [params, key, _]) if is_params(m, *params) => {
            let param = Param { object: object_name(file, m, *params), key: literal(m, *key)? };
            let end = matching(m, skip_ws(m, at + name.len()))?;
            return Some(Read { at, param, outcome: Outcome::Default(end) });
        }
        ("get", true, [key]) => {
            let object = receiver(m, at);
            if !is_params(m, object) {
                return None;
            }
            (skip_ws(m, object.0), object, *key, false)
        }
        _ => return None,
    };
    let param = Param { object: object_name(file, m, object), key: literal(m, key)? };
    let end = matching(m, skip_turbofish(m, skip_ws(m, at + name.len())))? + 1;
    let outcome = outcome(file, m, (from, end), &param, typed, None);
    Some(Read { at, param, outcome })
}

/// The object a param is read from as the code names it, without a `&`, comments and parentheses around it: `p`.
fn object_name(file: &File, m: &[u8], object: Span) -> String {
    file.src_norm(ungrouped(m, object))
}

/// `span` without the `&` in front of it and the parentheses around it.
fn ungrouped(m: &[u8], span: Span) -> Span {
    let (mut from, mut to) = unborrowed(m, span);
    while m[from..to].starts_with(b"(") && matching(m, from) == Some(to - 1) {
        (from, to) = unborrowed(m, (from + 1, to - 1));
    }
    (from, to)
}

/// Checks for a keyword before the call, including a call with a module path.
fn follows_keyword(m: &[u8], start: usize, keyword: &[u8]) -> bool {
    let path = m[..start].iter().rposition(|&c| !is_ident(c) && c != b':').map_or(0, |i| i + 1);
    m[..path].trim_ascii_end().strip_suffix(keyword).is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)))
}

/// What the `match` on the read in `start..end` of `param` does with a `None`: the outcome of the first
/// arm that takes it. `None` when the read is not matched on, or no pattern has a `None` or a `_`. `used` is where the
/// code uses the param, for a read that checks it ([`goes_on_to`]).
fn matched(file: &File, m: &[u8], (start, end): Span, param: &Param, used: Option<usize>) -> Option<Outcome> {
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
            let passes_on = if refused { guard.is_some() } else { needs_left_out(file, m, (arm, arrow), param) };
            if !passes_on {
                return Some(match refused {
                    true if goes_on_to(m, (from, from + body.len()), used) => Outcome::Dropped,
                    true => Outcome::Kept,
                    false => Outcome::Default((from + body.len()).saturating_sub(1)),
                });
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

/// Whether the guard between a pattern and its arrow holds only when `param` was left out:
/// `p.get("axis").is_none()`, alone or joined to other conditions by `&&`.
fn needs_left_out(file: &File, m: &[u8], (from, arrow): Span, param: &Param) -> bool {
    guard(m, (from, arrow)).is_some_and(|condition| only_left_out(file, m, (condition, arrow), param))
}

/// Whether `condition` holds only when `param` was left out: the test for it, alone or joined to other
/// conditions by `&&`, also in parentheses.
fn only_left_out(file: &File, m: &[u8], condition: Span, param: &Param) -> bool {
    let (from, to) = ungrouped(m, condition);
    let mut found = false;
    let (mut part, mut at) = (from, from);
    while at < to {
        if matches!(m[at], b'(' | b'[' | b'{')
            && let Some(close) = matching(m, at)
        {
            at = close;
        } else if m[at..].starts_with(b"||") {
            return false;
        } else if m[at..].starts_with(b"&&") {
            found |= only_left_out(file, m, (part, at), param);
            at += 1;
            part = at + 1;
        }
        at += 1;
    }
    if part > from {
        return found || only_left_out(file, m, (part, to), param);
    }
    let text = file.src_norm((from, to));
    let test = format!(".get({}).is_none()", file.src_norm(param.key));
    let Some(mut object) = text.strip_suffix(&test) else { return false };
    while object != param.object {
        let Some(inner) = object.strip_prefix('(').and_then(|inner| inner.strip_suffix(')')) else { return false };
        object = inner;
    }
    true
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

/// Whether the read in `start..end` is the whole value of an `if let` whose pattern takes a `None` and whose block
/// ends with the return of an error and does not go on to `used` ([`goes_on_to`]):
/// `if let None = str_param(p, "axis") { return Err(…); }`. One that [`is_left_out`] does not count.
fn if_let_returns_err(file: &File, m: &[u8], (start, end): Span, param: &Param, used: Option<usize>) -> bool {
    let from = statement_start(m, 0, start);
    let Some(at) = words(m, b"let", from, start).last().copied().filter(|&at| follows_keyword(m, at, b"if")) else { return false };
    let equals = let_pattern_end(m, at + "let".len());
    // The path of the reader: `super::str_param`.
    let is_value = equals < start && m[equals + 1..start].iter().all(|&c| is_ident(c) || c == b':' || c.is_ascii_whitespace());
    let Some(close) = matching(m, end).filter(|_| m[end] == b'{') else { return false };
    let last = last_statement(&m[end + 1..close]);
    let refuses = is_value && takes_none(m, (at + "let".len(), equals)) && last.starts_with(b"return") && returns_err(last);
    refuses && !goes_on_to(m, (end, close), used) && !used.is_some_and(|used| is_left_out(file, m, at, param, used))
}

/// Whether a condition around the check of `param` at `at`, and not around the code at `used`, can leave the check out.
/// One that only asks whether the param was given (`if p.get("axis").is_some()`) does not. Neither does the loop that
/// gives the check its key (`for key in ["axis", "size"]`): [`each_checked`] knows which keys it leaves out.
fn is_left_out(file: &File, m: &[u8], at: usize, param: &Param, used: usize) -> bool {
    let read = format!("{}.get({})", param.object, file.src_norm(param.key));
    let asks_given = |head: Span| {
        let head = file.src_norm(head);
        let Some(condition) = head.strip_prefix("if") else { return false };
        let pattern = condition.strip_suffix(read.as_str()).and_then(|head| head.strip_prefix("letSome(")?.strip_suffix(")="));
        condition.strip_suffix(".is_some()") == Some(read.as_str()) || pattern.is_some_and(|name| name.bytes().all(is_ident))
    };
    let key = file.src_norm(param.key);
    let key = key.trim_start_matches(['&', '*']);
    let gives_key = |(from, open): Span| {
        let pattern_end = words(m, b"in", from, open).first().copied().filter(|_| is_word(m, from, b"for"));
        pattern_end.is_some_and(|end| !words(m, key.as_bytes(), from, end).is_empty())
    };
    conditions(m, at, used).any(|head| !gives_key(head) && !asks_given(head))
}

/// Whether a `break` or a `continue` in `m[from..to]` skips the error at its end and lets the code at `used` run. The
/// code in the block or the loop that it leaves does not run after it in this pass.
fn goes_on_to(m: &[u8], (from, to): Span, used: Option<usize>) -> bool {
    let Some(used) = used else { return false };
    [&b"break"[..], b"continue"].into_iter().flat_map(|word| words(m, word, from, to)).any(|at| {
        let leaves = |(open, close): Span| open < from && !(to <= used && used < close);
        jump_target(m, at).is_some_and(leaves)
    })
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

/// What the code does with a value of another type for `param`, read in `start..end`, after the methods
/// that pass on a `None`. `typed`: the read already gives a `None` for such a value. `used` is where the code uses the
/// param, for a read that checks it ([`goes_on_to`]).
fn outcome(file: &File, m: &[u8], (start, end): Span, param: &Param, mut typed: bool, used: Option<usize>) -> Outcome {
    let mut at = end;
    loop {
        at = skip_ws(m, at);
        // What the read gives when nothing below knows the code after it.
        let unknown = if typed { Outcome::Dropped } else { Outcome::Kept };
        if typed && [&b"=="[..], b"!="].iter().any(|equals| m[at..].starts_with(equals)) {
            return Outcome::Default(at + 1);
        }
        if m.get(at) != Some(&b'.') {
            return match matched(file, m, (start, at), param, used) {
                Some(outcome) if typed => outcome,
                None if typed && (else_returns_err(m, at, used) || if_let_returns_err(file, m, (start, at), param, used)) => Outcome::Kept,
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

/// Whether the `else` of a `let … else` at `at` ends with an error and does not go on to `used` ([`goes_on_to`]).
fn else_returns_err(m: &[u8], at: usize, used: Option<usize>) -> bool {
    let open = skip_ws(m, at + "else".len());
    m[at..].starts_with(b"else")
        && m.get(open) == Some(&b'{')
        && matching(m, open).is_some_and(|close| returns_err(last_statement(&m[open + 1..close])) && !goes_on_to(m, (open, close), used))
}

/// Whether the argument of an `and_then` is `Value::as_str` or another reader of one type.
fn reads_type(argument: &[u8]) -> bool {
    let path = argument.strip_prefix(b"serde_json::").unwrap_or(argument);
    path.strip_prefix(b"Value::as_").is_some_and(|kind| kind.iter().all(|&c| is_ident(c)))
}

/// Whether the key at `at` goes to a call that can refuse the value ([`refuses`]), as in
/// `check_numbers(p, &["size"], C)`, or is in a list that a loop or an iterator goes through with such a call.
/// `read` is the read that the call checks the param for, and `runs` tells whether the code at an index runs.
fn refusing(file: &File, m: &[u8], at: usize, read: &Read, runs: &dyn Fn(usize) -> bool) -> bool {
    let mut open = enclosing_open(m, at);
    while let Some(from) = open.filter(|&from| m[from] == b'[') {
        let Some(close) = matching(m, from) else { return false };
        if let Some(checked) = each_checked(file, m, ((from, close), at), read, runs) {
            return checked;
        }
        open = enclosing_open(m, from);
    }
    let Some(open) = open.filter(|&open| m[open] == b'(') else { return false };
    let name = m[..open].trim_ascii_end().iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    let key = m[at + 1..].iter().position(|&c| c == b'"').map_or(at, |i| at + i + 2);
    let param = Param { object: read.param.object.clone(), key: (at, key) };
    refuses(file, m, name, &param, read.at)
}

/// Whether the call whose name starts at `at` gets the object and the key of `param` and can refuse a value of
/// another type. A call that only tells whether the param was given (`given(p, "size").is_some()`) cannot, except
/// a `str_param` whose `is_none()` leads straight to an error. Neither can a read that takes such a value for a
/// param that was left out, or a call whose error is dropped ([`drops_error`]). `used` is where the code uses the param
/// ([`goes_on_to`]).
fn refuses(file: &File, m: &[u8], at: usize, param: &Param, used: usize) -> bool {
    let name = &m[at..at + m[at..].iter().take_while(|&&c| is_ident(c)).count()];
    let open = skip_turbofish(m, skip_ws(m, at + name.len()));
    let Some(close) = matching(m, open) else { return false };
    let object = |span: Span| object_name(file, m, span) == param.object;
    let from_object = name == b"get" && object(receiver(m, at));
    if !from_object && !split_args(m, open + 1, close).into_iter().any(object) {
        return false;
    }
    let after = &m[skip_ws(m, close + 1)..];
    match name {
        b"bool_or" | b"f64_or" => false,
        // It gives a `None` for another type too, so an error for the `None` refuses the value ([`none_returns_error`]).
        b"str_param" => outcome(file, m, (at, close + 1), param, true, Some(used)) == Outcome::Kept,
        _ if after.starts_with(b".is_some()") || after.starts_with(b".is_none()") => false,
        b"get" if from_object => outcome(file, m, (skip_ws(m, receiver(m, at).0), close + 1), param, false, Some(used)) == Outcome::Kept,
        // `given(p, "size")` gives the value itself, which the code after a fallback can still refuse.
        b"given" if arguments(m, at).len() == 2 => true,
        _ => !drops_error(m, at, close),
    }
}

/// Whether the code drops an error of the call whose name starts at `at` and whose `)` is at `close`:
/// `let _ = switch_or(…);`, `switch_or(…).ok();` or `switch_or(…).unwrap_or(false)`. A `?` before that keeps it.
fn drops_error(m: &[u8], at: usize, close: usize) -> bool {
    let path = m[..at].iter().rposition(|&c| !is_ident(c) && c != b':').map_or(0, |i| i + 1);
    // A method is in the expression that starts with its receiver.
    let start = if m[..path].trim_ascii_end().ends_with(b".") { receiver(m, path).0 } else { path };
    let before = m[..start].trim_ascii_end();
    let is_statement = before.last().is_none_or(|c| matches!(c, b';' | b'{' | b'}'));
    let mut next = skip_ws(m, close + 1);
    while m.get(next) == Some(&b'.') {
        let name = skip_ws(m, next + 1);
        let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, to));
        let Some(end) = matching(m, open).filter(|_| m[open] == b'(') else { return false };
        next = skip_ws(m, end + 1);
        match &m[name..to] {
            b"unwrap_or" | b"unwrap_or_default" | b"unwrap_or_else" if m.get(next) != Some(&b'?') => return true,
            b"ok" if is_statement && m.get(next) == Some(&b';') => return true,
            _ => {}
        }
    }
    let unnamed = before.strip_suffix(b"=").and_then(|before| before.trim_ascii_end().strip_suffix(b"_"));
    m.get(next) == Some(&b';') && unnamed.is_some_and(|before| follows_keyword(before, before.len(), b"let"))
}

/// Whether the code drops the error of the closure at `span`, or of the one whose name is there ([`drops_error`]): in its
/// call (`check().ok();`, `(|| …)().ok();`), or in the call of a `try_for_each` or of a function that gets it. Another
/// method, and a fallback after a function, can keep the error: `found.map(check).unwrap_or(Ok(()))`.
fn drops_closure_error(m: &[u8], (mut from, mut to): Span) -> bool {
    loop {
        let next = skip_ws(m, to);
        if m.get(next) == Some(&b'(') {
            return matching(m, next).is_some_and(|close| drops_error(m, from, close));
        }
        let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'(') else { return false };
        let Some(close) = matching(m, open) else { return false };
        if !grouping_paren(m, open) {
            let head = turbofish_head(m[..open].trim_ascii_end());
            let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
            let is_method = head[..name].trim_ascii_end().ends_with(b".");
            // The fallback after `Option::map(found, check)` or `catch_unwind(check)` is not for the error of the closure.
            let end = statement_end(m, close + 1);
            let has_fallback = || ["unwrap_or", "unwrap_or_default", "unwrap_or_else"].iter().any(|f| !words(m, f.as_bytes(), close, end).is_empty());
            let gives_error = head[name..].starts_with(b"try_") || name < head.len() && !is_method && !has_fallback();
            return gives_error && drops_error(m, name, close);
        }
        (from, to) = (open, close + 1);
    }
}

/// Whether the loop or the iterator that goes through the list at `from..close` gives the key at `key` to a call that
/// [`refuses`]. `None` when no loop goes through the list and no iterator does that, so that the call around the
/// list decides (`check_switches(p, ["copy"].as_slice(), C)`).
fn each_checked(file: &File, m: &[u8], ((from, close), key): (Span, usize), read: &Read, runs: &dyn Fn(usize) -> bool) -> Option<bool> {
    let (end, arguments) = chain(m, close + 1);
    let before = m[..from].trim_ascii_end();
    let before = before.strip_suffix(b"&").unwrap_or(before).trim_ascii_end();
    // What comes after an adapter that leaves out the key does not get it.
    let cut = leaves_out_key(m, (from, close), key, &read.param.object);
    let arguments: Vec<Span> = arguments.into_iter().filter(|&(from, _)| cut.is_none_or(|cut| from < cut)).collect();
    if let Some(head) = before.strip_suffix(b"in").filter(|head| head.last().is_some_and(u8::is_ascii_whitespace)) {
        if cut.is_some() {
            return Some(false);
        }
        let pattern = words(head, b"for", 0, head.len()).last().map_or(head.len(), |&at| at + "for".len());
        let body = matching(m, end).filter(|_| m[end] == b'{').map(|to| (end, to));
        return Some(body.is_some_and(|body| key_checked(file, m, body, &head[pattern..], read, runs)));
    }
    let checked = arguments.into_iter().any(|(from, to)| {
        closure_params(m, (from, to)).is_some_and(|(pipe, list)| key_checked(file, m, (list + 1, to), &m[pipe + 1..list], read, runs))
    });
    checked.then_some(true).or(cut.map(|_| false))
}

/// The `|` before and the one after the parameters of the closure that is the argument `m[from..to]`.
fn closure_params(m: &[u8], (from, to): Span) -> Option<Span> {
    let from = skip_ws(m, from);
    let pipe = if m[from..to].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
    closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|').map(|list| (pipe, list))
}

/// Whether the closure that is the argument `m[from..to]` binds no name to its item: `|_| "big"`.
fn ignores_item(m: &[u8], (from, to): Span) -> bool {
    closure_params(m, (from, to)).is_some_and(|(pipe, list)| {
        let name = m[pipe + 1..list].split(|&c| c == b':').next().unwrap_or_default();
        name.trim_ascii() == b"_"
    })
}

/// The end of the first call after the list at `from..list_end` that leaves out its key at `key`, as `take(0)` does, or
/// that gives something else for each key, as `map(|_| "big")` does. One that reads `object` in its argument leaves out
/// the params that were not given, which need no check.
fn leaves_out_key(m: &[u8], (from, list_end): Span, key: usize, object: &str) -> Option<usize> {
    let (at, keys) = (list_end + 1, split_args(m, from + 1, list_end));
    let end = chain(m, at).0;
    let index = keys.iter().position(|&(from, to)| from <= key && key < to);
    let mut place = index.map(|index| Place { index, count: keys.len() });
    let calls = calls_at(m, at, end).into_iter().filter(|(call, _, method)| *method && enclosing_open(m, *call) == enclosing_open(m, at));
    for (call, name, _) in calls {
        let open = skip_turbofish(m, skip_ws(m, call + name.len()));
        let close = matching(m, open)?;
        if name == "map" && ignores_item(m, (open + 1, close)) {
            return Some(close);
        }
        let number = std::str::from_utf8(&m[open + 1..close]).ok().and_then(|number| int_literal(number.trim()));
        place = match (place, number) {
            (Some(place), Some(number)) if PARTIAL.contains(&name.as_str()) => match place.after(&name, number) {
                Some(place) => Some(place),
                None => return Some(close),
            },
            (Some(Place { index, count }), None) if name == "rev" => Some(Place { index: count - 1 - index, count }),
            (place, None) if IN_ORDER.contains(&name.as_str()) => place,
            _ => {
                let keeps_all = match (name.as_str(), number) {
                    ("take", Some(number)) => number >= keys.len(),
                    ("skip", Some(number)) => number == 0,
                    ("step_by", Some(number)) => number == 1,
                    _ => !words(m, object.as_bytes(), open, close).is_empty(),
                };
                if PARTIAL.contains(&name.as_str()) && !keeps_all {
                    return Some(close);
                }
                None
            }
        };
    }
    None
}

/// Where a key is in what an iterator gives: its index, and the count of all items.
#[derive(Clone, Copy)]
struct Place {
    index: usize,
    count: usize,
}

impl Place {
    /// The place after the method `name` of [`PARTIAL`] with the argument `number`. `None` when it leaves out the key.
    fn after(self, name: &str, number: usize) -> Option<Self> {
        let Self { index, count } = self;
        match name {
            "take" => (index < number).then_some(Self { index, count: count.min(number) }),
            "skip" => index.checked_sub(number).map(|index| Self { index, count: count - number }),
            "step_by" => (number > 0 && index.is_multiple_of(number)).then(|| Self { index: index / number, count: count.div_ceil(number) }),
            "nth" => (index == number).then_some(Self { index: 0, count: 1 }),
            _ => None,
        }
    }
}

/// The end of the method calls and the `?` after an expression that ends at `at`, and the arguments of the calls.
fn chain(m: &[u8], mut at: usize) -> (usize, Vec<Span>) {
    let mut all = vec![];
    loop {
        at = skip_ws(m, at);
        match m.get(at) {
            Some(b'?') => at += 1,
            Some(b'.') => {
                let name = skip_ws(m, at + 1);
                let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
                let open = skip_turbofish(m, skip_ws(m, to));
                at = to.max(at + 1);
                if let Some(close) = matching(m, open).filter(|_| m[open] == b'(') {
                    all.extend(split_args(m, open + 1, close));
                    at = close + 1;
                }
            }
            _ => return (at, all),
        }
    }
}

/// Whether the code in `body` gives a name that `pattern` binds, as the key, to a call that [`refuses`].
fn key_checked(file: &File, m: &[u8], body: Span, pattern: &[u8], read: &Read, runs: &dyn Fn(usize) -> bool) -> bool {
    let names: Vec<&[u8]> = pattern.split(|&c| !is_ident(c)).filter(|name| !name.is_empty()).collect();
    let is_key = |&(from, to): &Span| m[from..to].split(|&c| !is_ident(c)).any(|word| names.contains(&word));
    calls_at(m, body.0, body.1).into_iter().any(|(at, ..)| {
        let Some(key) = arguments(m, at).into_iter().find(is_key) else { return false };
        refuses(file, m, at, &Param { object: read.param.object.clone(), key }, read.at) && runs(at)
    })
}

/// Whether the expression is `p` or `params`, borrowed or not.
fn is_params(m: &[u8], span: Span) -> bool {
    let (from, to) = ungrouped(m, span);
    matches!(&m[from..to], b"p" | b"params")
}

/// Whether the function around `read` gives the same object and key to a call that can refuse the value. A
/// function declared in it does not count, and neither does a closure that is not called: nothing says that
/// they run. A closure whose error is dropped ([`drops_closure_error`]) does not refuse the value.
fn checked(file: &File, m: &[u8], all: &[Callable], read: &Read) -> bool {
    let holds = |c: &&Callable| c.scope.is_none() && c.span.0 <= read.at && read.at < c.span.1;
    let Some(function) = all.iter().filter(holds).min_by_key(|c| c.span.1 - c.span.0) else { return false };
    let key = &file.src[read.param.key.0..read.param.key.1];
    let (start, end) = function.span;
    let nested: Vec<Span> = all.iter().filter(|c| c.scope.is_none() && start < c.span.0 && c.span.1 <= end).map(|c| c.span).collect();
    // A check after the read refuses the value too, so a closure can be called up to the end of the function.
    let runs = |at: usize| {
        !nested.iter().any(|&(from, to)| from <= at && at < to)
            && [read.at, end].into_iter().any(|pos| can_run_by(m, all, at, pos, &|closure| !drops_closure_error(m, closure)))
    };
    (start..end).any(|at| m[at] == b'"' && file.src[at..].starts_with(key) && refusing(file, m, at, read, &runs) && runs(at))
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
            "    let gap = super::f64_or(p, \"gap\", 0.0);",
            "    let _ = check_numbers(p, &[\"gap\"], C);\n    let gap = f64_or(p, \"gap\", 0.0);",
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
            "    if p.get(\"axis\").is_none() { return Err(bad(C, \"axis\")); }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            // A key that the function writes to its answer, or names in a message.
            "    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");\n    reply.insert(\"axis\", json!(axis));",
            "    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");\n    note(\"axis\");",
            "    let name = str_param(p, \"name\").unwrap_or(\"A\");\n    Ok(json!({\"name\": name}))",
            // The read itself, with a comment before its arguments.
            "    let copy = bool_or /* off */ (p, \"copy\", false);",
            // A loop or an iterator over the key that does not check the param.
            "    let labels = [\"copy\"].map(str::to_owned);\n    let copy = bool_or(p, \"copy\", false);",
            "    [\"copy\"].iter().for_each(|key| note(key));\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"] {\n        note(key);\n        check(p);\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"] {\n        if p.get(key).is_some() { note(key); }\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"] {\n        note(bool_or(p, key, true));\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"] {\n        switch_or(params, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            // An iterator that leaves out keys before the check.
            "    for key in [\"copy\"].iter().take(0) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"copy\"].iter().take(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"copy\"].iter().rev().skip(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\", \"big\"].iter().rev().take(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\", \"big\"].iter().skip(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"copy\", \"all\"].iter().step_by(2) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"all\", \"copy\"].iter().skip(1).take(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\", \"big\"].iter().nth(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            // Nothing is known of the key after a `map`, or of the order after a sort.
            "    for key in [\"copy\", \"big\"].into_iter().map(|_| \"big\").take(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\", \"big\"].iter().sorted().take(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    [\"copy\"].iter().filter(|key| known(key)).try_for_each(|key| check(p, key))?;\n    let copy = bool_or(p, \"copy\", false);",
            "    check_switches(p, [\"copy\"].iter().take(0), C)?;\n    let copy = bool_or(p, \"copy\", false);",
            // A `map` that gives the same text for each key.
            "    for key in [\"copy\", \"big\"].into_iter().take(1).map(|_| \"big\") {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"].into_iter().map(move |_: &str| \"big\") {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    [\"copy\"].iter().map(|_| \"big\").try_for_each(|key| check(p, key))?;\n    let copy = bool_or(p, \"copy\", false);",
            // The default arm comes after a bitwise or whose first operand is a raw name.
            "    let axis = match str_param(p, \"axis\") {\n        Some(\"x\") => r#return | a,\n        None | Some(_) => 3,\n    };",
            // The default arm comes after a closure with two parameters.
            "    let place = match str_param(p, \"axis\") {\n        Some(\"x\") => |a, b| a + b,\n        Some(_) => return Err(bad(C, \"axis\")),\n        None => |a, b| a - b,\n    };",
            "    let place = match str_param(p, \"axis\") {\n        Some(\"x\") => move |a, b| -> Pair<A, B> { pair(a, b) },\n        _ => other,\n    };",
            // An `if let` that takes the `None` and gives no error, and one that gives it for the text only.
            "    if let None = str_param(p, \"axis\") { note(\"axis\"); }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if let Some(\"z\") = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if let None = str_param(p, \"axis\") { if strict { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            // A `break` or a `continue` that skips the error and goes on to the read.
            "    'check: {\n        if let None = str_param(p, \"axis\") {\n            if !strict { break 'check; }\n            return Err(bad(C, \"axis\"));\n        }\n    }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    'check: { let Some(_) = str_param(p, \"axis\") else { if !strict { break 'check; } return Err(bad(C, \"axis\")) }; }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    'check: { match str_param(p, \"axis\") { Some(_) => note(), _ => { if !strict { break 'check; } return Err(bad(C, \"axis\")) } } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for row in rows { if let None = str_param(p, \"axis\") { if !strict { continue; } return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            // A condition that can leave out the check of a param that was given.
            "    if strict { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let _ = strict && { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } true };\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if strict { note(); } else { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    match mode { Mode::Strict => { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } } _ => {} }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let _ = strict && { true } == { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } true };\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for row in rows { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for _ in [0].iter().take(0) { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if p.get(\"mode\").is_some() { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if p.get(\"axis\").is_none() { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let Some(_) = hint else { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } return Ok(x) };\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for key in [\"axis\"] { if strict { if let None = str_param(p, key) { return Err(bad(C, key)); } } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for key in [\"big\", \"copy\"].iter().take(0x1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            // A check whose error is dropped.
            "    let _ = switch_or(p, \"copy\", false, C);\n    let copy = bool_or(p, \"copy\", false);",
            "    let _ = super::switch_or(p, \"copy\", false, C).map_err(note);\n    let copy = bool_or(p, \"copy\", false);",
            "    switch_or(p, \"copy\", false, C).ok();\n    let copy = bool_or(p, \"copy\", false);",
            "    let first = switch_or(p, \"copy\", false, C).unwrap_or(false);\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"] {\n        let _ = switch_or(p, key, false, C);\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    let _ = given(p, \"size\", None, C);\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            // Parentheses around a condition that also holds for another type.
            "    match str_param(p, \"axis\") { None if (p.get(\"axis\").is_none() || a) && b => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if !(p.get(\"axis\").is_none() && a) => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            // A closure that is not called.
            "    let check = || check_switches(p, &[\"copy\"], C);\n    let copy = bool_or(p, \"copy\", false);",
            // A closure whose error is dropped.
            "    let check = || {\n        if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); }\n        Ok(())\n    };\n    check().ok();\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    let _ = check();\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    check().unwrap_or_default();\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    let all = || { check()?; Ok(()) };\n    all().ok();\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    run(&check).ok();\n    let copy = bool_or(p, \"copy\", false);",
            "    (|| check_switches(p, &[\"copy\"], C))().ok();\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = |_: &str| check_switches(p, &[\"copy\"], C);\n    names.try_for_each(check).unwrap_or_default();\n    let copy = bool_or(p, \"copy\", false);",
            "    [\"copy\"].iter().try_for_each(|key| check(p, key)).ok();\n    let copy = bool_or(p, \"copy\", false);",
            "    let _ = [\"copy\"].iter().try_for_each(|key| check(p, key));\n    let copy = bool_or(p, \"copy\", false);",
            // A method whose error is dropped.
            "    self.switch_or(p, \"copy\", false, C).ok();\n    let copy = bool_or(p, \"copy\", false);",
            // A check of another object.
            "    check_switches(params, &[\"copy\"], C)?;\n    let copy = bool_or(p, \"copy\", false);",
            "    check_switches((params), &[\"copy\"], C)?;\n    let copy = bool_or((p), \"copy\", false);",
            "    let size = (p).get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    match str_param(p, \"axis\") { None if (params).get(\"axis\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    if let Some(v) = params.get(\"size\") {\n        size_of(v)?;\n    }\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    text_param(p, \"suffix\", C)?;\n    let suffix = str_param(row, \"suffix\").unwrap_or(\"\");",
            "    match str_param(p, \"axis\") { None if params.get(\"axis\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
        ] {
            assert_eq!(in_command(body), 1, "{body}");
        }
        // Neither read refuses the value for the other.
        assert_eq!(in_command("    if str_param(p, \"name\").is_none() {}\n    str_param(p, \"name\").unwrap_or(\"A\");"), 2);
        assert_eq!(in_command("    if bool_or(p, \"copy\", false) {}\n    bool_or(p, \"copy\", false);"), 2);
        assert_eq!(in_command("    let gap = f64_or(p, \"gap\", 0.0);\n    let gap_x = f64_or(p, \"gap\", gap);"), 2);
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
            // Parentheses around the conditions.
            "    match str_param(p, \"axis\") { None if (p.get(\"axis\").is_none() && a) => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if a && (b && (p.get(\"axis\").is_none())) => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            // A check whose value is not used, but whose error is returned.
            "    let _ = switch_or(p, \"copy\", false, C)?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let _ = switch_or(p, \"copy\", false, C).map_err(note)?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let first = switch_or(p, \"copy\", false, C).map(Ok).unwrap_or_else(Err)?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let size = given(p, \"size\").unwrap_or(&Value::Null);\n    size_of(size)?;\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            // A comment in the guard.
            "    match str_param(p, \"axis\") {\n        None if p.get(\"axis\").is_none() /* omitted */ => \"both\",\n        Some(axis) => axis,\n        _ => return Err(bad(C, \"axis\")),\n    }",
            "    match str_param(p, \"axis\") {\n        None if p.get(\"axis\") // omitted\n            .is_none() => \"both\",\n        Some(axis) => axis,\n        _ => return Err(bad(C, \"axis\")),\n    }",
            // A loop that reads each param or gives it to a check.
            "    for key in &[\"size\", \"x\"] {\n        if let Some(v) = p.get(key) {\n            size_of(v)?;\n        }\n    }\n    let size = p.get(\"size\").and_then(Value::as_f64).unwrap_or(12.0);",
            "    for key in [\"big\", \"copy\"].iter().skip(0).step_by(1).take(2) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"copy\"].iter().skip(0u8).step_by(0b1).take(1_0usize) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"].iter().take(0x1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            // An adapter that leaves out another key only.
            "    for key in [\"copy\", \"big\"].iter().take(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"copy\"].iter().skip(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\", \"big\"].iter().rev().skip(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"all\", \"copy\"].iter().step_by(2).skip(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"big\", \"copy\"].iter().nth(1) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            // A `map` that gives the key on, and one that checks it.
            "    for (key, at) in [\"copy\", \"big\"].into_iter().map(|key| (key, 1)) {\n        switch_or(p, key, at, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    for key in [\"copy\"].into_iter().map(|_key| _key) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    [\"copy\"].iter().map(|key| check(p, key)).map(|_| 1).sum::<usize>();\n    let copy = bool_or(p, \"copy\", false);",
            // A check in a block that always runs, or that runs when the param was given or with the read.
            "    { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for key in [\"axis\", \"mode\"] { if let None = str_param(p, key) { return Err(bad(C, key)); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for key in [\"axis\", \"mode\"].iter().skip(0) { if let None = str_param(p, key) { return Err(bad(C, key)); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for _ in [0] { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if p.get(\"axis\").is_some() { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if let Some(_) = p.get(\"axis\") { if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); } }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if strict {\n        if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); }\n        let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");\n    }",
            // The read leads to the error itself.
            "    for row in rows { match str_param(row, \"axis\") { Some(axis) => use_it(axis), _ => { if row.hidden { continue; } return Err(bad(C, \"axis\")) } } }",
            // A jump that stays in the block with the error, and one that leaves the pass with the read.
            "    if let None = str_param(p, \"axis\") {\n        for op in ops { if op.known { break; } }\n        return Err(bad(C, \"axis\"));\n    }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for row in rows {\n        if let None = str_param(row, \"axis\") { if row.hidden { continue; } return Err(bad(C, \"axis\")); }\n        let axis = str_param(row, \"axis\").unwrap_or(\"vertical\");\n    }",
            "    for key in [\"copy\"].iter().filter(|key| p.get(key).is_some()) {\n        switch_or(p, key, false, C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    [\"copy\"].iter().try_for_each(|key| check(p, key)).map(|()| rows.iter().take(1))?;\n    let copy = bool_or(p, \"copy\", false);",
            "    if let None = str_param(p, \"axis\") {\n        return Err(bad(C, \"axis\"));\n    }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    if let None | Some(\"\") = super::str_param(p, \"axis\") { note(); return Err(bad(C, \"axis\")); }\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    for (i, key) in [\"copy\", \"big\"].iter().enumerate() {\n        check_switches(p, &[key], C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    check_switches(p, [\"copy\"].as_slice(), C)?;\n    let copy = bool_or(p, \"copy\", false);",
            // A closure that is called, before the read or after it.
            "    let check = || check_switches(p, &[\"copy\"], C);\n    check()?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    let copy = bool_or(p, \"copy\", false);\n    check()?;",
            // The error of the closure is returned, also when another call drops it.
            "    let check = || {\n        if let None = str_param(p, \"axis\") { return Err(bad(C, \"axis\")); }\n        Ok(())\n    };\n    check()?;\n    let axis = str_param(p, \"axis\").unwrap_or(\"vertical\");",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    check().ok();\n    check()?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    let all = || { check()?; Ok(()) };\n    all()?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    if let Err(error) = check() { return Err(error); }\n    let copy = bool_or(p, \"copy\", false);",
            "    (|| check_switches(p, &[\"copy\"], C))()?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let checked = found.map(|_| check_switches(p, &[\"copy\"], C)).unwrap_or(Ok(()));\n    checked?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let checked = Option::map(found, |_| check_switches(p, &[\"copy\"], C)).unwrap_or(Ok(()));\n    checked?;\n    let copy = bool_or(p, \"copy\", false);",
            // A check of the same object under another name than `p`.
            "    text_param(&row, \"suffix\", C)?;\n    let suffix = str_param(&row, \"suffix\").unwrap_or(\"\");",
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
            // Parentheses around the object of the check or of the read.
            "    check_switches((p), &[\"copy\"], C)?;\n    let copy = bool_or(p, \"copy\", false);",
            "    check_switches(p, &[\"copy\"], C)?;\n    let copy = bool_or(&((p)), \"copy\", false);",
            "    match (p).get(\"axis\").and_then(Value::as_str) { None if (p).get(\"axis\").is_none() => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    match str_param(p, \"axis\") { None if a && ((p).get(\"axis\").is_none()) => Ok(y), Some(_) => Ok(x), _ => Err(bad(C, \"axis\")) }",
            "    let gap = number_or(p, \"gap\", 0.0, C)?;",
            "    check_numbers(p, &[\"gap\", \"margin\"], C)?;\n    let gap = f64_or(p, \"gap\", 0.0);",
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
