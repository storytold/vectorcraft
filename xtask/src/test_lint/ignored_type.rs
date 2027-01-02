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
//! `filter`. It skips `if let`, an `ok_or_else` whose error the code does not drop, and an `if` that tests
//! `is_none()` and directly returns an error. It also skips a key that the same function gives to another call with the same params object,
//! such as `check_numbers(p, &["size"], C)`, also when a loop or an iterator over a list of keys makes the
//! call. These do not count as such a call: `p.get("size").is_some()`, a call in a function declared inside
//! that function or in a closure that is not called, a call whose error the code drops
//! (`let _ = switch_or(…);`), and another `bool_or`, `f64_or`, `str_param` or `and_then(Value::as_…)` read that does
//! not lead to an error.
//!
//! The interface ([`INTERFACE`]) reads the params of its commands beside the code that draws its panels. The rule
//! looks there at the functions that answer with a `Result` or a `Reply`, and reports in them each read that
//! takes another type for a param that was left out, also in an `if let`, in a `let` and as an argument, and
//! each call of a closure such as `let text = |key: &str| p.get(key).and_then(Value::as_str);` with a literal
//! key. It skips a read when the `else` of its `if let` ends with an error or a later use of the name that the
//! `let` binds does. It also skips the keys in [`FILES`] and a key that the constants of the file pair with each
//! command of the `match` arm (`("ui.brushOptions", "name")` in `UI_TEXT_PARAMS`): the interface checks the type of
//! both before the command runs.

use std::collections::BTreeSet;

use super::flow::{Callable, Span, arguments, binding, callables, called, can_run, plain_let, receiver, unborrowed};
use super::loops::shipped;
use super::short_limit::arms;
use super::{
    File, Hit, Rule, angle_end, arm_end, block_arm_end, calls_at, closure_params_end, enclosing_open, is_ident, match_arm_arrow, matching,
    skip_turbofish, skip_ws, split_args, statement_end, words,
};

/// Where the commands read their params.
const COMMANDS: [&str; 3] = ["crates/engine/src/cmd/", "crates/engine/src/cmd.rs", "crates/ui-egui/src/menus/"];

/// Where the interface reads the params of its commands and of the requests of the control channel.
const INTERFACE: [&str; 2] = ["crates/ui-dialogs/src/", "crates/ui-egui/src/"];

/// The keys that name a file or a folder, or give its content.
const FILES: [&str; 6] = ["dataBase64", "file", "files", "folder", "path", "paths"];

/// The methods that pass on a `None`.
const ADAPTERS: [&str; 6] = ["and_then", "cloned", "copied", "filter", "map", "zip"];

/// The methods that take a `None` for a param that was left out.
const FALLBACKS: [&str; 9] =
    ["is_none", "is_none_or", "is_some", "is_some_and", "map_or", "map_or_else", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];

/// A param that the code reads: the object it is in ([`object_name`]), and its key as written (a literal with
/// its quotes, or the name that a loop gives it).
struct Param {
    object: String,
    key: Span,
}

/// A param read by a literal key, and what becomes of a value of another type.
struct Read {
    at: usize,
    /// Where the expression starts: the `p` of `p.get("size")`.
    from: usize,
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
    /// The code after the read starts at the index.
    Dropped(usize),
}

/// Finds command params that take a default when given a value of the wrong type.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let within = |places: &[&str]| places.iter().any(|start| file.path.starts_with(start));
    let (commands, interface) = (within(&COMMANDS), within(&INTERFACE));
    if !commands && !interface {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let reads: Vec<Read> = calls_at(m, 0, m.len()).into_iter().filter_map(|(at, name, method)| read(file, m, at, &name, method)).collect();
    let all = callables(m);
    let by_closure = if interface { closure_reads(file, m, &all) } else { vec![] };
    let mut hits = vec![];
    for (read, direct) in reads.iter().map(|read| (read, true)).chain(by_closure.iter().map(|read| (read, false))) {
        let end = match read.outcome {
            Outcome::Default(end) if commands && direct => end,
            Outcome::Default(end) | Outcome::Dropped(end) if interface && ignored_by_handler(file, m, &all, read) => end,
            _ => continue,
        };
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
            return Some(Read { at, from: at, param, outcome: Outcome::Default(end) });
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
    let outcome = outcome(file, m, (from, end), &param, typed);
    Some(Read { at, from, param, outcome })
}

/// The calls with a literal key of each closure that reads the param its own first parameter names, and takes
/// another type for a param that was left out: `text("format")` after
/// `let text = |key: &str| p.get(key).and_then(Value::as_str);`.
fn closure_reads(file: &File, m: &[u8], all: &[Callable]) -> Vec<Read> {
    let mut reads = vec![];
    for (own, closure) in all.iter().enumerate() {
        let Some((from, to)) = closure.scope else { continue };
        let Some((object, given)) = closure_read(file, m, closure) else { continue };
        // Another local of the name can hide the closure in a part of its scope.
        let runs_it = |at: usize| called(file, all, &closure.name, at) == [own];
        for (at, ..) in calls_at(m, from, to).into_iter().filter(|(at, name, method)| !method && *name == closure.name && runs_it(*at)) {
            let key = arguments(m, at).first().and_then(|&key| literal(m, key));
            let (Some(key), Some(close)) = (key, matching(m, skip_ws(m, at + closure.name.len()))) else { continue };
            let param = Param { object: object.clone(), key };
            let outcome = match given {
                Outcome::Default(_) => Outcome::Default(close),
                _ => outcome(file, m, (at, close + 1), &param, true),
            };
            reads.push(Read { at, from: at, param, outcome });
        }
    }
    reads
}

/// The object that the closure reads a param of by its own first parameter, and what it does with a value of
/// another type. `None` when it does not, or keeps such a value or refuses it.
fn closure_read(file: &File, m: &[u8], closure: &Callable) -> Option<(String, Outcome)> {
    let (from, to) = closure.body;
    calls_at(m, from, to).into_iter().find_map(|(at, name, method)| {
        let object = receiver(m, at);
        let key = *arguments(m, at).first().filter(|_| method && name == "get" && is_params(m, object))?;
        if m[key.0..key.1].trim_ascii() != closure.params.first()?.as_bytes() {
            return None;
        }
        let param = Param { object: object_name(file, m, object), key };
        let end = matching(m, skip_ws(m, at + name.len()))? + 1;
        let given = outcome(file, m, (skip_ws(m, object.0), end), &param, false);
        (given != Outcome::Kept).then_some((param.object, given))
    })
}

/// The function around `at`, without the closures in it.
pub(super) fn function_at(all: &[Callable], at: usize) -> Option<&Callable> {
    all.iter().filter(|c| c.scope.is_none() && c.span.0 <= at && at < c.span.1).min_by_key(|c| c.span.1 - c.span.0)
}

/// Whether the read is in a function of the interface that answers a request, and nothing there or before it
/// refuses a value of another type.
fn ignored_by_handler(file: &File, m: &[u8], all: &[Callable], read: &Read) -> bool {
    let key = &file.src[read.param.key.0 + 1..read.param.key.1 - 1];
    !FILES.iter().any(|name| name.as_bytes() == key)
        && function_at(all, read.at).is_some_and(|function| answers(m, function) && !refused_below(file, m, all, function, read))
        && !in_table(file, m, read)
}

/// Whether the function gives its caller a `Result` or a `Reply` of the control channel.
fn answers(m: &[u8], function: &Callable) -> bool {
    let after = skip_ws(m, skip_ws(m, function.span.0 + "fn".len()) + function.name.len());
    let list = if m[after] == b'<' { skip_ws(m, angle_end(m, after)) } else { after };
    let Some(close) = matching(m, list) else { return false };
    let to = words(m, b"where", close, function.body.0).first().copied().unwrap_or(function.body.0);
    [&b"Reply"[..], b"Result"].iter().any(|answer| !words(m, answer, close, to).is_empty())
}

/// Whether the code after the read refuses a `None`: the `else` of the `if let` on it ends with an error, or a
/// later use of the name that a `let` gives the result leads to one.
fn refused_below(file: &File, m: &[u8], all: &[Callable], function: &Callable, read: &Read) -> bool {
    let Outcome::Dropped(end) = read.outcome else { return false };
    if m.get(end) == Some(&b'{') {
        return matching(m, end).is_some_and(|close| else_returns_err(m, skip_ws(m, close + 1)));
    }
    let (from, to) = function.body;
    let Some(&bound) = words(m, b"let", from, read.from).last() else { return false };
    let Some((name, _)) = plain_let(m, bound).filter(|&(_, value)| value == (read.from, end)) else { return false };
    let refuses = |at: usize| {
        outcome(file, m, (at, at + name.len()), &read.param, true) == Outcome::Kept
            && binding(m, all, &name, at).is_some_and(|(original, _)| original == bound)
            && runs_in(m, all, function, read.at, at)
    };
    words(m, name.as_bytes(), end, to).into_iter().any(refuses)
}

/// Whether the constants of the file pair each command of a `match` arm around the read with the key of the read:
/// `("ui.brushOptions", "name")`.
fn in_table(file: &File, m: &[u8], read: &Read) -> bool {
    let key = &file.src[read.param.key.0..read.param.key.1];
    let is_paired = |id: &[u8]| {
        let row = [&b"("[..], id, b", ", key, b")"].concat();
        let constants = [&b"const"[..], b"static"].into_iter().flat_map(|keyword| words(m, keyword, 0, m.len()));
        // The same text in a comment is no row.
        constants
            .map(|at| (at, statement_end(m, at)))
            .any(|(from, to)| file.src[from..to].windows(row.len()).enumerate().any(|(at, code)| code == row && m[from + at] == b'('))
    };
    let mut open = enclosing_open(m, read.at);
    while let Some(from) = open {
        let arm = arms(m, from).into_iter().find(|&(_, body)| body.0 <= read.at && read.at <= body.1);
        if arm.is_some_and(|(pattern, _)| ids(file, m, pattern).is_some_and(|ids| ids.into_iter().all(is_paired))) {
            return true;
        }
        open = enclosing_open(m, from);
    }
    false
}

/// The commands that the pattern of a `match` arm names, with their quotes, or `None` when a part of it is no text.
fn ids<'a>(file: &'a File, m: &[u8], (from, arrow): Span) -> Option<Vec<&'a [u8]>> {
    let to = guard(m, (from, arrow)).map_or(arrow, |condition| condition - "if".len());
    // The comma after the block of the arm before.
    let mut start = from + m[from..to].iter().take_while(|&&c| c == b',' || c.is_ascii_whitespace()).count();
    let parts = m[start..to].split(|&c| c == b'|').map(|part| {
        let text = file.src[start..start + part.len()].trim_ascii();
        start += part.len() + 1;
        part.trim_ascii().starts_with(b"\"").then_some(text)
    });
    parts.collect()
}

/// The string literals in the span, with their quotes.
pub(super) fn literals(m: &[u8], (from, to): Span) -> Vec<Span> {
    let quotes: Vec<usize> = (from..to).filter(|&at| m[at] == b'"').collect();
    quotes.as_chunks::<2>().0.iter().map(|&[open, close]| (open, close + 1)).collect()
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
/// arm that takes it. `None` when the read is not matched on, or no pattern has a `None` or a `_`.
fn matched(file: &File, m: &[u8], (start, end): Span, param: &Param) -> Option<Outcome> {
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

/// Checks for a bare `Err` call or a `return Err` with an optional semicolon. The `Some(Err(…))` of a function that
/// answers only its own commands and the `err(…)` of the control channel count as one.
pub(super) fn returns_err(statement: &[u8]) -> bool {
    /// What the call of `name` that is the whole expression gets.
    fn argument<'m>(call: &'m [u8], name: &[u8]) -> Option<&'m [u8]> {
        let args = call.strip_prefix(name)?.trim_ascii_start();
        (args.starts_with(b"(") && matching(args, 0) == args.len().checked_sub(1)).then(|| args[1..args.len() - 1].trim_ascii())
    }
    let call = match statement.strip_prefix(b"return").filter(|rest| rest.first().is_some_and(u8::is_ascii_whitespace)) {
        Some(rest) => rest.strip_suffix(b";").unwrap_or(rest).trim_ascii(),
        None => statement,
    };
    let call = argument(call, b"Some").unwrap_or(call);
    argument(call, b"Err").or_else(|| argument(call, b"err")).is_some()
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
/// that pass on a `None`. `typed`: the read already gives a `None` for such a value.
fn outcome(file: &File, m: &[u8], (start, end): Span, param: &Param, mut typed: bool) -> Outcome {
    let mut at = end;
    loop {
        at = skip_ws(m, at);
        // What the read gives when nothing below knows the code after it.
        let unknown = if typed { Outcome::Dropped(at) } else { Outcome::Kept };
        if typed && [&b"=="[..], b"!="].iter().any(|equals| m[at..].starts_with(equals)) {
            return Outcome::Default(at + 1);
        }
        // The read is the argument of a `zip`, which gives a `None` for a `None` in it.
        if m.get(at) == Some(&b')') && enclosing_open(m, at).is_some_and(|open| m[..open].ends_with(b".zip")) {
            at += 1;
            continue;
        }
        if m.get(at) != Some(&b'.') {
            return match matched(file, m, (start, at), param) {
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
            return if drops_error(m, start, at - 1) { Outcome::Default(close) } else { Outcome::Kept };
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

/// Whether the key at `at` goes to a call that can refuse the value ([`refuses`]), as in
/// `check_numbers(p, &["size"], C)`, or is in a list that a loop or an iterator goes through with such a call.
/// `runs` tells whether the code at an index runs.
fn refusing(file: &File, m: &[u8], at: usize, object: &str, runs: &dyn Fn(usize) -> bool) -> bool {
    let mut open = enclosing_open(m, at);
    while let Some(from) = open.filter(|&from| m[from] == b'[') {
        let Some(close) = matching(m, from) else { return false };
        if let Some(checked) = each_checked(file, m, (from, close), object, runs) {
            return checked;
        }
        open = enclosing_open(m, from);
    }
    let Some(open) = open.filter(|&open| m[open] == b'(') else { return false };
    let name = m[..open].trim_ascii_end().iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    let key = m[at + 1..].iter().position(|&c| c == b'"').map_or(at, |i| at + i + 2);
    let param = Param { object: object.to_owned(), key: (at, key) };
    refuses(file, m, name, &param)
}

/// Whether the call whose name starts at `at` gets the object and the key of `param` and can refuse a value of
/// another type. A call that only tells whether the param was given (`given(p, "size").is_some()`) cannot, except
/// a `str_param` whose `is_none()` leads straight to an error. Neither can a read that takes such a value for a
/// param that was left out, or a call whose error is dropped ([`drops_error`]).
fn refuses(file: &File, m: &[u8], at: usize, param: &Param) -> bool {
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
        b"str_param" => outcome(file, m, (at, close + 1), param, true) == Outcome::Kept,
        _ if after.starts_with(b".is_some()") || after.starts_with(b".is_none()") => false,
        b"get" if from_object => outcome(file, m, (skip_ws(m, receiver(m, at).0), close + 1), param, false) == Outcome::Kept,
        // `given(p, "size")` gives the value itself, which the code after a fallback can still refuse.
        b"given" if arguments(m, at).len() == 2 => true,
        _ => !drops_error(m, at, close),
    }
}

/// Whether the code drops an error of the call whose name starts at `at` and whose `)` is at `close`:
/// `let _ = switch_or(…);`, `switch_or(…).ok()` or `switch_or(…).unwrap_or(false)`. A `?` before that keeps it,
/// and so does an `ok_or` or an `ok_or_else` right after the `ok()`.
fn drops_error(m: &[u8], at: usize, close: usize) -> bool {
    let path = m[..at].iter().rposition(|&c| !is_ident(c) && c != b':').map_or(0, |i| i + 1);
    let before = m[..path].trim_ascii_end();
    let mut next = skip_ws(m, close + 1);
    while m.get(next) == Some(&b'.') {
        let name = skip_ws(m, next + 1);
        let to = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, to));
        let Some(end) = matching(m, open).filter(|_| m[open] == b'(') else { return false };
        next = skip_ws(m, end + 1);
        match &m[name..to] {
            b"unwrap_or" | b"unwrap_or_default" | b"unwrap_or_else" if m.get(next) != Some(&b'?') => return true,
            b"ok" => {
                let following = m[next..].strip_prefix(b".").unwrap_or_default().trim_ascii_start();
                let len = following.iter().take_while(|&&c| is_ident(c)).count();
                if !matches!(&following[..len], b"ok_or" | b"ok_or_else") {
                    return true;
                }
            }
            _ => {}
        }
    }
    let unnamed = before.strip_suffix(b"=").and_then(|before| before.trim_ascii_end().strip_suffix(b"_"));
    m.get(next) == Some(&b';') && unnamed.is_some_and(|before| follows_keyword(before, before.len(), b"let"))
}

/// Whether the loop or the iterator that goes through the list at `list` gives each key to a call that
/// [`refuses`]. `None` when no loop goes through the list and no iterator does that, so that the call around the
/// list decides (`check_switches(p, ["copy"].as_slice(), C)`).
fn each_checked(file: &File, m: &[u8], (from, close): Span, object: &str, runs: &dyn Fn(usize) -> bool) -> Option<bool> {
    let (end, arguments) = chain(m, close + 1);
    let before = m[..from].trim_ascii_end();
    let before = before.strip_suffix(b"&").unwrap_or(before).trim_ascii_end();
    if let Some(head) = before.strip_suffix(b"in").filter(|head| head.last().is_some_and(u8::is_ascii_whitespace)) {
        let pattern = words(head, b"for", 0, head.len()).last().map_or(head.len(), |&at| at + "for".len());
        let body = matching(m, end).filter(|_| m[end] == b'{').map(|to| (end, to));
        return Some(body.is_some_and(|body| key_checked(file, m, body, &head[pattern..], object, runs)));
    }
    let checked = arguments.into_iter().any(|(from, to)| {
        let from = skip_ws(m, from);
        let pipe = if m[from..to].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
        let list = closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|');
        list.is_some_and(|list| key_checked(file, m, (list + 1, to), &m[pipe + 1..list], object, runs))
    });
    checked.then_some(true)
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
fn key_checked(file: &File, m: &[u8], body: Span, pattern: &[u8], object: &str, runs: &dyn Fn(usize) -> bool) -> bool {
    let names: Vec<&[u8]> = pattern.split(|&c| !is_ident(c)).filter(|name| !name.is_empty()).collect();
    let is_key = |&(from, to): &Span| m[from..to].split(|&c| !is_ident(c)).any(|word| names.contains(&word));
    calls_at(m, body.0, body.1).into_iter().any(|(at, ..)| {
        let Some(key) = arguments(m, at).into_iter().find(is_key) else { return false };
        refuses(file, m, at, &Param { object: object.to_owned(), key }) && runs(at)
    })
}

/// Whether the expression is `p` or `params`, borrowed or not.
fn is_params(m: &[u8], span: Span) -> bool {
    let (from, to) = ungrouped(m, span);
    matches!(&m[from..to], b"p" | b"params")
}

/// Whether the check at `at` can run in `function`. A closure can run at the read or later in the function.
/// Code in a function declared inside `function` does not count.
fn runs_in(m: &[u8], all: &[Callable], function: &Callable, read: usize, at: usize) -> bool {
    let (start, end) = function.span;
    !all.iter().any(|c| c.scope.is_none() && start < c.span.0 && c.span.0 <= at && at < c.span.1 && c.span.1 <= end)
        && [read, end].into_iter().any(|pos| can_run(m, all, at, pos, &mut BTreeSet::new()))
}

/// Whether the function around `read` gives the same object and key to a call that can refuse the value.
fn checked(file: &File, m: &[u8], all: &[Callable], read: &Read) -> bool {
    let Some(function) = function_at(all, read.at) else { return false };
    let Param { object, key } = &read.param;
    let key = &file.src[key.0..key.1];
    let (start, end) = function.span;
    let runs = |at| runs_in(m, all, function, read.at, at);
    (start..end).any(|at| m[at] == b'"' && file.src[at..].starts_with(key) && refusing(file, m, at, object, &runs) && runs(at))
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
            "    let name = str_param(p, \"name\").ok_or(\"missing `name`\").unwrap_or(\"A\");",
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
            "    for (i, key) in [\"copy\", \"big\"].iter().enumerate() {\n        check_switches(p, &[key], C)?;\n    }\n    let copy = bool_or(p, \"copy\", false);",
            "    check_switches(p, [\"copy\"].as_slice(), C)?;\n    let copy = bool_or(p, \"copy\", false);",
            // A closure that is called, before the read or after it.
            "    let check = || check_switches(p, &[\"copy\"], C);\n    check()?;\n    let copy = bool_or(p, \"copy\", false);",
            "    let check = || check_switches(p, &[\"copy\"], C);\n    let copy = bool_or(p, \"copy\", false);\n    check()?;",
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

    /// The hits in `body` as the body of a command of the interface.
    fn in_handler(body: &str) -> usize {
        let src = format!("fn options(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {{\n{body}\n}}\n");
        hits_in("crates/ui-egui/src/print.rs", &src).len()
    }

    #[test]
    fn a_command_of_the_interface_that_ignores_another_type_is_reported() {
        for body in [
            "    let on = p.get(\"on\").and_then(Value::as_bool).unwrap_or(false);",
            "    if let Some(k) = p.get(\"index\").and_then(Value::as_u64) {\n        edit(app, k);\n    }",
            "    if let Some(k) = p.get(\"index\").and_then(Value::as_u64) { edit(app, k); } else { add(app); }",
            "    act(app, Act::GoTo, p.get(\"id\").and_then(Value::as_u64));",
            "    let url = match p.get(\"url\").and_then(Value::as_str) {\n        Some(url) => url,\n        None => own_url(app)?,\n    };",
            // A later use of the name that gives no error, and an error for another name.
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let Some(name) = name.or_else(|| default_printer(app)) else { return Ok(Value::Null) };",
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let names = other.ok_or(\"missing\")?;",
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let name = other(name.is_some());\n    let name = name.ok_or(\"missing\")?;",
            // An error that no caller gets.
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let _ = name.ok_or(\"missing name\");",
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let check = || name.ok_or(\"missing name\");\n    run(app, name.unwrap_or(\"A\"))",
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let named = name.ok_or(\"missing name\").unwrap_or(\"A\");",
            "    let _ = p.get(\"name\").and_then(Value::as_str).ok_or_else(|| missing(\"name\"));",
            "    let name = p.get(\"name\").and_then(Value::as_str).ok_or(\"bad name\").ok();\n    let name = name.unwrap_or(\"A\");",
            "    let (a, b) = (p.get(\"a\").and_then(Value::as_u64), 2);",
            "    let first = p.get(\"set\").and_then(Value::as_u64).zip(p.get(\"action\")).is_some();",
            // A closure that reads the param its caller names.
            "    let s = |k: &str| p.get(k).and_then(Value::as_str);\n    export(app, s(\"format\"), p)",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).map(str::to_string);\n    let name = s(\"name\").unwrap_or_default();",
            "    let flag = |k: &str, kept: bool| p.get(k).and_then(Value::as_bool).unwrap_or(kept);\n    let cmd = flag(\"cmd\", true);",
            // Another closure of the name hides it in a block, from a line on, or for every call.
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"A\");\n    {\n        let s = |k: &str| opt_text(p, k);\n        s(\"name\")?;\n    }\n    export(app, s(\"format\"), p)",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"A\");\n    let format = s(\"format\");\n    let s = |k: &str| opt_text(p, k);\n    export(app, format, s(\"name\")?)",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"A\");\n    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"B\");\n    export(app, s(\"format\"), p)",
            // The table has another command, or one of two, or the pair stands in a comment and in a call.
            "    const TEXTS: [(&str, &str); 1] = [(\"ui.other\", \"name\")];\n    match id {\n        \"ui.open\" => open(app, p.get(\"name\").and_then(Value::as_str)),\n        _ => Err(TEXTS.join()),\n    }",
            "    const TEXTS: [(&str, &str); 1] = [(\"ui.show\", \"name\")];\n    match id {\n        \"ui.open\" | \"ui.show\" => open(app, p.get(\"name\").and_then(Value::as_str)),\n        _ => Err(TEXTS.join()),\n    }",
            "    const TEXTS: [(&str, &str); 1] = [\n        // (\"ui.open\", \"name\"),\n        (\"ui.other\", \"name\"),\n    ];\n    match id {\n        \"ui.open\" => open(app, p.get(\"name\").and_then(Value::as_str)),\n        _ => ask((\"ui.open\", \"name\")),\n    }",
        ] {
            assert_eq!(in_handler(body), 1, "{body}");
        }
    }

    #[test]
    fn a_command_of_the_interface_that_refuses_another_type_is_not_reported() {
        for body in [
            "    let name = opt_text(p, \"name\")?;",
            "    let name = p.get(\"name\").and_then(Value::as_str).ok_or(\"missing `name`\")?;",
            "    let name = p.get(\"name\").and_then(Value::as_str).ok_or(\"bad name\").ok().ok_or_else(|| missing(\"name\"))?;",
            "    let Some(name) = p.get(\"name\").and_then(Value::as_str) else { return Err(\"missing `name`\".into()) };",
            "    let Some(name) = p.get(\"name\").and_then(Value::as_str) else { return Some(Err(\"missing `name`\".into())) };",
            "    let Some(name) = p.get(\"name\").and_then(Value::as_str) else { return err(\"missing `name`\") };",
            "    if let Some(k) = p.get(\"index\").and_then(Value::as_u64) { edit(app, k); } else { return Err(NO_INDEX.into()); }",
            "    let script = p.get(\"script\").and_then(Value::as_str).and_then(named);\n    let script = script.ok_or(\"`script` must be all or roman\")?;",
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    let check = || name.ok_or(\"missing name\");\n    run(app, check()?)",
            "    let name = p.get(\"name\").and_then(Value::as_str);\n    note(name.is_some());\n    match name {\n        Some(name) => run(app, name),\n        None => Err(NO_NAME.into()),\n    }",
            "    let index = |k: &str| p.get(k).and_then(Value::as_u64);\n    let (set, at) = index(\"set\").zip(index(\"action\")).ok_or(\"no such action\")?;",
            // A closure that refuses another type, and one that gives the value itself.
            "    let text = |k: &str| p.get(k).and_then(Value::as_str).ok_or_else(|| format!(\"`{k}` must be text\"));\n    let name = text(\"name\")?;",
            "    let given = |k: &str| p.get(k).is_some_and(|v| !v.is_null());\n    let several = given(\"index\");",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str);\n    each(KEYS.iter().filter_map(|k| s(k)));",
            // Another closure or a parameter hides the closure that gives a default.
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"A\");\n    {\n        let s = |k: &str| opt_text(p, k);\n        s(\"name\")?;\n    }",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"A\");\n    let s = |k: &str| opt_text(p, k);\n    let name = s(\"name\")?;",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str).unwrap_or(\"A\");\n    with_texts(p, |s| s(\"name\"))",
            // The keys whose types the interface checks for every command.
            "    let path = p.get(\"path\").and_then(Value::as_str).map(str::to_string);",
            "    let s = |k: &str| p.get(k).and_then(Value::as_str);\n    write(app, s(\"folder\"), s(\"dataBase64\"))",
            // A table that pairs each command of the arm with the key.
            "    const TEXTS: [(&str, &str); 2] = [(\"ui.open\", \"name\"), (\"ui.show\", \"name\")];\n    match id {\n        \"ui.first\" => {}\n        \"ui.open\" | \"ui.show\" if app.is_ready() => open(app, p.get(\"name\").and_then(Value::as_str)),\n        _ => Err(TEXTS.join()),\n    }",
        ] {
            assert_eq!(in_handler(body), 0, "{body}");
        }
    }

    /// The code that draws reads the params of a menu row, and a row of another type is only not checked.
    #[test]
    fn only_the_functions_of_the_interface_that_answer_are_read() {
        let body = "{\n    if let Some(k) = p.get(\"index\").and_then(Value::as_u64) {\n        edit(k);\n    }\n}\n";
        for (head, hits) in [
            ("fn edit_at(p: &Value) -> Result<(), String> ", 1),
            ("fn edit_at(app: &mut App, p: &Value) -> Option<Result<Value, String>> ", 1),
            ("fn edit_at<F: Fn(usize)>(edit: F, p: &Value) -> Reply ", 1),
            ("fn edit_at(p: &Value) ", 0),
            ("fn is_edited(p: &Value) -> bool ", 0),
            ("fn edit_at<F>(edit: F, p: &Value) where F: Fn(u64) -> Result<(), String> ", 0),
        ] {
            let src = format!("{head}{body}");
            assert_eq!(hits_in("crates/ui-egui/src/print.rs", &src).len(), hits, "{head}");
            assert_eq!(hits_in("crates/ui-dialogs/src/panels/layers/controls.rs", &src).len(), hits, "{head}");
            assert_eq!(hits_in(COMMAND, &src), [], "{head}");
            assert_eq!(hits_in("crates/ui-egui/src/tests/print.rs", &src), [], "{head}");
        }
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
