//! The `param-in-edit` rule: a command param that can refuse the command after its edit has started.
//!
//! `Session::edit` ends typing in progress before it runs its closure. In
//! `s.edit("Grid", |d, _| { let rows = number_or(p, "rows", 1.0, C)?; … })` a `rows` of the wrong kind
//! refuses the command, but the typing has already become an undo step of its own. A param that is read
//! before the edit refuses the command while the typing goes on.
//!
//! In the code of the engine that ships, the rule reads the closures, written in place or in a local, that
//! are given to a method `edit` or `edit_…`, other than those in [`NO_EDIT`], or to a function in
//! [`EDITS`]. The params are a `&Value` parameter of the function around the closure, a local that borrows or
//! clones one, or a local called like one or `params` that a function makes from one. The local can be in the
//! closure or before it. A function whose name
//! ends in `_param` or `_or`, or starts with `parse` or `checked`, counts as giving a checked value. The rule
//! reports
//!
//! - a call that gets the params themselves as an argument, and
//! - a chain that starts at the params (`p.get("rows").and_then(Value::as_f64).ok_or(…)`),
//!
//! when a `?`, a `return` or the end of the closure gives its error on. An error in a closure inside the
//! edit has to leave that closure and the call that runs it. The rule does not follow a value that a local
//! or a pattern takes from the params, or params inside another argument (`parse(&with_stops(p))`).

use super::flow::{Callable, Source, Span, arguments, binding, callables, closure_around, path_start, plain_let, receiver, unborrowed};
use super::loops::shipped;
use super::{File, Hit, Rule, angle_end, calls_at, closure_body_start, closure_params_end, contains, enclosing_open, is_ident, matching};
use super::{name_at, norm, skip_turbofish, skip_ws, split_args, turbofish_head, words};

/// The functions that run their closure after typing has ended. Functions that check their closure
/// while typing, such as `edit_counted`, `edit_characters` and their callers, leave typing in progress
/// when the closure refuses.
const EDITS: [&str; 9] = [
    "edit_if_changed",
    "edit_if_nodes_changed",
    "edit_out",
    "edit_spine",
    "edit_variables",
    "join_edit",
    "join_step",
    "prepare_edit_if_changed",
    "with_mesh",
];

/// The methods `edit_…` that do not end typing before their closure: `edit_attrs` changes one node, and
/// `edit_effect` runs commands.
const NO_EDIT: [&str; 2] = ["edit_attrs", "edit_effect"];

/// The methods whose closure gives true or false, and no error.
const PREDICATES: [&str; 10] =
    [".all", ".any", ".filter", ".find", ".is_none_or", ".is_some_and", ".position", ".retain", ".skip_while", ".take_while"];

/// Whether the call of `name` runs its closure after typing has ended.
fn ends_typing(name: &str, method: bool) -> bool {
    if method {
        return name == "edit" || name.starts_with("edit_") && !NO_EDIT.contains(&name);
    }
    EDITS.contains(&name)
}

/// Finds the params that a command reads, and can refuse, inside its edit.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let reads = |name: &str| contains(&file.m, name.as_bytes());
    if !file.path.starts_with("crates/engine/src/") || !reads("Value") || !(reads("edit") || EDITS.iter().any(|name| reads(name))) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = callables(m);
    let mut found = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !ends_typing(&name, method) {
            continue;
        }
        let Some(params) = params_around(m, &all, at) else { continue };
        for argument in edit_arguments(m, at) {
            let Some(body) = closure(m, &all, argument, at) else { continue };
            found.extend(refusals(m, &all, &params, body));
        }
    }
    // An edit inside the closure of another one reads the same code.
    found.sort_unstable();
    found.dedup();
    let hit = |(from, to): Span| {
        let mut hit = file.hit(from, Rule::ParamInEdit, "", "a param can refuse the command after the edit has ended the typing".to_owned());
        hit.last = file.lines.of(to);
        hit
    };
    found.into_iter().map(hit).collect()
}

/// The call arguments, keeping closures with generic return types whole.
pub(super) fn edit_arguments(m: &[u8], at: usize) -> Vec<Span> {
    let parts = arguments(m, at);
    let Some(&(_, limit)) = parts.last() else { return parts };
    let mut parts = parts.into_iter().peekable();
    let mut args = vec![];
    while let Some((from, mut to)) = parts.next() {
        if let Some(pipe) = closure_pipe(m, (from, to))
            && let Some(list) = closure_params_end(m, pipe, to)
            && m.get(skip_ws(m, list + 1)..limit).is_some_and(|tail| tail.starts_with(b"->"))
        {
            let body = closure_body_start(m, list, limit);
            // The return type's commas can split this argument before the body.
            while let Some((_, end)) = parts.next_if(|&(from, _)| from <= body) {
                to = end;
            }
        }
        args.push((from, to));
    }
    args
}

/// The params of the command function around an edit.
struct Params {
    /// The index of the function in the callables.
    function: usize,
    /// Its `&Value` parameters.
    original: Vec<String>,
    /// Those, and the locals that can stand for them.
    names: Vec<String>,
}

/// The params of the edit call at `at`, with the names of the locals before the end of the call that can hold the
/// JSON: those that borrow or clone it, and `params`. Another local that a call makes from the params (`let ids = targets(s, p)?`) has another value.
fn params_around(m: &[u8], all: &[Callable], at: usize) -> Option<Params> {
    let (index, function) =
        all.iter().enumerate().filter(|(_, c)| c.scope.is_none() && c.body.0 < at && at < c.body.1).max_by_key(|(_, c)| c.body.0)?;
    let after = skip_ws(m, skip_ws(m, function.span.0 + "fn".len()) + function.name.len());
    // The bounds of a generic argument can hold a `(`.
    let open = if m.get(after) == Some(&b'<') { skip_ws(m, angle_end(m, after)) } else { after };
    let (from, to) = (open + 1, matching(m, open)?);
    let is_params = |(from, to): Span| {
        let text = String::from_utf8_lossy(&m[from..to]).into_owned();
        let (name, kind) = text.split_once(':')?;
        let kind = kind.trim().strip_prefix('&')?;
        let last = kind.split_whitespace().last()?.rsplit("::").next()?;
        // `flow::binding` knows a `mut p` by the name `p`.
        (last == "Value").then(|| name.trim().trim_start_matches("mut ").trim_start().to_owned())
    };
    let original: Vec<String> = split_args(m, from, to).into_iter().filter_map(is_params).collect();
    if original.is_empty() {
        return None;
    }
    let mut names = original.clone();
    names.push("params".to_owned());
    let end = arguments(m, at).last().map_or(at, |&(_, end)| end);
    for (name, value) in words(m, b"let", function.body.0, end).into_iter().filter_map(|at| plain_let(m, at)) {
        if held_name(m, value).is_some_and(|(from, to)| names.iter().any(|known| known.as_bytes() == &m[from..to])) {
            names.push(name);
        }
    }
    names.sort_unstable();
    names.dedup();
    Some(Params { function: index, original, names })
}

/// The names whose JSON an initializer can carry through to its result.
fn param_inputs(m: &[u8], value: Span) -> Vec<Span> {
    let (from, to) = unborrowed(m, value);
    let call = calls_at(m, from, to).into_iter().find(|(at, name, method)| !method && !name.ends_with('!') && path_start(m, *at) == from);
    if let Some((at, name, _)) = call {
        if name.ends_with("_param") || name.ends_with("_or") || name.starts_with("parse") || name.starts_with("checked") {
            return vec![];
        }
        return arguments(m, at).into_iter().map(|arg| unborrowed(m, arg)).collect();
    }
    held_name(m, value).into_iter().collect()
}

/// The name that `value` borrows or clones.
fn held_name(m: &[u8], value: Span) -> Option<Span> {
    let (from, to) = unborrowed(m, value);
    let (_, end) = name_at(m, from);
    (from < end && end <= to && (end == to || norm(&m[end..to]) == ".clone()")).then_some((from, end))
}

/// Where the parameter list of the inline closure starts.
fn closure_pipe(m: &[u8], argument: Span) -> Option<usize> {
    let (from, to) = unborrowed(m, argument);
    let moved = m[from..to].strip_prefix(b"move").is_some_and(|rest| !rest.first().is_some_and(|&c| is_ident(c)));
    let pipe = if moved { skip_ws(m, from + "move".len()) } else { from };
    (m.get(pipe) == Some(&b'|')).then_some(pipe)
}

/// The body of the closure that is `argument` of the call at `call`: one written there, or the one that a
/// local of that name holds.
fn closure(m: &[u8], all: &[Callable], argument: Span, call: usize) -> Option<Span> {
    if let Some(pipe) = closure_pipe(m, argument) {
        let to = argument.1;
        let close = closure_params_end(m, pipe, to)?;
        return Some((closure_body_start(m, close, to), to));
    }
    let (from, to) = unborrowed(m, argument);
    if from == to || name_at(m, from).1 != to {
        return None;
    }
    let name = std::str::from_utf8(&m[from..to]).ok()?;
    let (bound, Some(Source::Let(_))) = binding(m, all, name, call)? else { return None };
    let local = all.iter().find(|c| c.span.0 == bound && c.scope.is_some())?;
    let end = local.body.1 + 1;
    Some((closure_body_start(m, local.body.0, end), end))
}

/// The expressions in the closure `body` that read the params and whose error leaves the closure.
fn refusals(m: &[u8], all: &[Callable], params: &Params, body: Span) -> Vec<Span> {
    let mut found = vec![];
    for name in &params.names {
        for at in words(m, name.as_bytes(), body.0, body.1) {
            let Some(read) = read(m, at, at + name.len()) else { continue };
            if is_given(m, all, params, name, (at, at), false)
                && let Some(end) = refuses(m, all, read, body)
            {
                found.push((read.0, end));
            }
        }
    }
    found
}

/// Whether `name` at `at` is the params: a parameter of the command, or a local made from the params. Each
/// reference in an initializer uses the binding in scope there, which has to start before `before`, so the
/// search ends. A function makes the params only for a local called like one, `params` or the local that it
/// gets, and with `made` for the locals that lead to it. Any other local has to borrow or clone them.
fn is_given(m: &[u8], all: &[Callable], params: &Params, name: &str, (at, before): (usize, usize), made: bool) -> bool {
    let original = params.original.iter().any(|param| param == name);
    match binding(m, all, name, at).filter(|&(from, _)| from < before) {
        Some((_, Some(Source::Param(own, _)))) => own == params.function && original,
        Some((bound, Some(Source::Let(value)))) => {
            let mut inputs = param_inputs(m, value);
            // `let given = with_defaults(&given);` keeps what `given` stands for.
            let made = made || original || name == "params" || inputs.iter().any(|&(from, to)| &m[from..to] == name.as_bytes());
            if !made {
                inputs = held_name(m, value).into_iter().collect();
            }
            inputs.into_iter().any(|(from, to)| {
                name_at(m, from).1 == to && std::str::from_utf8(&m[from..to]).is_ok_and(|name| is_given(m, all, params, name, (from, bound), made))
            })
        }
        _ => false,
    }
}

/// The call that gets the params at `at..end` as an argument, or the params themselves when a method is
/// called on them.
fn read(m: &[u8], at: usize, end: usize) -> Option<Span> {
    let before = m[..at].trim_ascii_end();
    if matches!(before.last(), Some(b'.')) || before.ends_with(b"::") {
        return None;
    }
    if matches!(m.get(skip_ws(m, end)), Some(b'.' | b'[')) {
        return Some((at, end));
    }
    call_with(m, (at, end))
}

/// The call that has exactly `argument`, or a reference to it, as one of its arguments.
fn call_with(m: &[u8], argument: Span) -> Option<Span> {
    let open = enclosing_open(m, argument.0).filter(|&open| m[open] == b'(')?;
    let close = matching(m, open)?;
    let whole = split_args(m, open + 1, close).into_iter().any(|of| unborrowed(m, of) == argument);
    let head = turbofish_head(m[..open].trim_ascii_end());
    // Not a macro (`json!(p)`), a tuple or a constructor (`Some(p)`), which refuse nothing.
    let called = head.last().is_some_and(|&c| is_ident(c));
    let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
    let constructor = head.get(name).is_some_and(u8::is_ascii_uppercase);
    let method = m[..name].trim_ascii_end().ends_with(b".");
    let from = if method { skip_ws(m, receiver(m, name).0) } else { path_start(m, name) };
    (whole && called && !constructor).then_some((from, close + 1))
}

/// The end of the expression, with the methods called on it, when its error leaves the closure `body`: also
/// through the closures inside `body` that hold it, each with the call that runs it.
fn refuses(m: &[u8], all: &[Callable], expression: Span, body: Span) -> Option<usize> {
    let Some((span, own)) = closure_around(m, all, expression.0).filter(|(span, _)| span.0 >= body.0) else {
        return leaves(m, expression, body);
    };
    let runs = |call: Option<Span>| call.is_some_and(|call| refuses(m, all, call, body).is_some());
    // The call that gets the closure `argument`, unless it only asks it.
    let runner = |argument: Span| {
        let head = m[..enclosing_open(m, argument.0)?].trim_ascii_end();
        call_with(m, argument).filter(|_| !PREDICATES.iter().any(|name| head.ends_with(name.as_bytes())))
    };
    let Some(own) = own else {
        let end = leaves(m, expression, closure(m, all, span, span.0)?)?;
        return runs(runner(span)).then_some(end);
    };
    let Callable { name, body: (list, close), scope, .. } = &all[own];
    let end = leaves(m, expression, (closure_body_start(m, *list, close + 1), close + 1))?;
    let (from, to) = (*scope)?;
    let is_run = |at: usize| {
        let head = m[..at].trim_ascii_end();
        if head.ends_with(b"::")
            || head.ends_with(b".") && !head.ends_with(b"..")
            || !matches!(binding(m, all, name, at), Some((bound, Some(Source::Let(_)))) if bound == span.0)
        {
            return false;
        }
        let after = at + name.len();
        let open = skip_turbofish(m, skip_ws(m, after));
        runs(if m.get(open) == Some(&b'(') { matching(m, open).map(|close| (at, close + 1)) } else { runner((at, after)) })
    };
    words(m, name.as_bytes(), from, to.min(body.1)).into_iter().any(is_run).then_some(end)
}

/// The end of the expression, with the methods called on it, when a `?`, a `return` or the end of the closure
/// `body` right around it gives its error on.
fn leaves(m: &[u8], (from, end): Span, body: Span) -> Option<usize> {
    let (end, failure) = postfix(m, end, Failure::Error)?;
    let next = skip_ws(m, end);
    if m.get(next) == Some(&b'?') {
        return (failure == Failure::Error).then_some(next);
    }
    let head = m[..from].trim_ascii_end();
    let returned = head.strip_suffix(b"return").is_some_and(|head| !head.last().is_some_and(|&c| is_ident(c)));
    // A tail expression starts after a statement, a block boundary or a match arm arrow.
    let starts = from == body.0 || head.ends_with(b"=>") || matches!(head.last(), Some(b'{' | b'}' | b';'));
    if returned {
        (failure == Failure::Error).then_some(end - 1)
    } else if starts {
        is_last(m, end, failure, body)
    } else {
        None
    }
}

/// What an expression has in place of its value when a param is wrong.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// An error, or a missing value that a call gives.
    Error,
    /// A missing value, which refuses nothing before `ok_or`.
    Missing,
    /// An optional result, whose error can leave through `transpose`.
    OptionalError,
    /// The outcome of a fallback, which an `ok_or` after it shows to be an optional value.
    Fallback,
}

/// Skips indexes and methods while a failure can still reach the next `?` or the tail expression.
fn postfix(m: &[u8], mut end: usize, mut failure: Failure) -> Option<(usize, Failure)> {
    loop {
        let at = skip_ws(m, end);
        match m.get(at) {
            Some(b'[') => end = matching(m, at)? + 1,
            Some(b'.') => {
                let (name, to) = name_at(m, at + 1);
                let open = skip_turbofish(m, skip_ws(m, to));
                end = matching(m, open).filter(|_| m[open] == b'(')? + 1;
                failure = method_failure(&m[name..to], failure)?;
            }
            _ => return Some((end, failure)),
        }
    }
}

/// How a method carries a failure from its receiver.
fn method_failure(name: &[u8], failure: Failure) -> Option<Failure> {
    match name {
        b"get" | b"get_mut" | b"as_array" | b"as_array_mut" | b"as_bool" | b"as_f64" | b"as_i64" | b"as_null" | b"as_number" | b"as_object"
        | b"as_object_mut" | b"as_str" | b"as_u64" | b"pointer" | b"pointer_mut" => Some(Failure::Missing),
        b"map" | b"and_then" if failure == Failure::Missing => Some(Failure::OptionalError),
        b"transpose" if failure == Failure::OptionalError => Some(Failure::Error),
        b"transpose" if failure == Failure::Error => Some(Failure::OptionalError),
        b"ok" => (failure != Failure::Fallback).then_some(Failure::Missing),
        b"ok_or" | b"ok_or_else" => Some(Failure::Error),
        // An Option fallback can still leave the value missing. A Result fallback replaces the error.
        b"or" | b"or_else" if failure == Failure::Error => Some(Failure::Fallback),
        b"err" | b"expect" | b"expect_err" | b"into_err" | b"into_ok" | b"is_err" | b"is_err_and" | b"is_none" | b"is_none_or" | b"is_ok"
        | b"is_ok_and" | b"is_some" | b"is_some_and" | b"map_or" | b"map_or_else" | b"map_or_default" | b"unwrap" | b"unwrap_err" | b"unwrap_or"
        | b"unwrap_or_default" | b"unwrap_or_else" | b"unwrap_unchecked" => None,
        _ => Some(failure),
    }
}

/// Where the closure receives the tail value, including through a block or a branch of an `if` or `match`.
fn is_last(m: &[u8], mut end: usize, mut failure: Failure, body: Span) -> Option<usize> {
    let mut last = end - 1;
    loop {
        let at = skip_ws(m, end);
        if m.get(at) == Some(&b'?') {
            return (failure == Failure::Error).then_some(at);
        }
        if at >= body.1 {
            return (failure == Failure::Error).then_some(last);
        }
        let open = enclosing_open(m, at).filter(|&open| open >= body.0 && m[open] == b'{')?;
        let close = matching(m, open)?;
        let outer = match m[at] {
            // The last expression of a block.
            b'}' if open == body.0 && skip_ws(m, close + 1) >= body.1 => return (failure == Failure::Error).then_some(last),
            b'}' => close + 1,
            // The next arm of a `match`: a comma ends the last one, unless that has a block.
            _ if m[at] == b',' || ends_arm(m, end) => close + 1,
            _ if m[at..].starts_with(b"else") && m[..end].ends_with(b"}") => block_after(m, at, close)? + 1,
            _ => return None,
        };
        (end, failure) = postfix(m, outer, failure)?;
        if end != outer {
            last = end - 1;
        }
        if m.get(skip_ws(m, end)) == Some(&b';') && returned_block(m, body.0, outer - 1) {
            return (failure == Failure::Error).then_some(last);
        }
    }
}

/// Whether the brace at `close` ends a returned block, `if` or `match`.
fn returned_block(m: &[u8], from: usize, close: usize) -> bool {
    words(m, b"return", from, close).into_iter().any(|at| {
        let start = skip_ws(m, at + "return".len());
        if m[start] != b'{' && ![b"if".as_slice(), b"match".as_slice()].iter().any(|kw| starts_word(m, start, kw)) {
            return false;
        }
        let Some(first) = block_after(m, start, close) else { return false };
        let mut end = first;
        while end < close && starts_word(m, skip_ws(m, end + 1), b"else") {
            let Some(next) = block_after(m, end + 1, close) else { return false };
            end = next;
        }
        end == close
    })
}

fn starts_word(m: &[u8], at: usize, word: &[u8]) -> bool {
    m[at..].strip_prefix(word).is_some_and(|rest| !rest.first().is_some_and(|&c| is_ident(c)))
}

/// Whether a block that is the body of an arm of a `match` ends right before `end`.
fn ends_arm(m: &[u8], end: usize) -> bool {
    m[..end].ends_with(b"}") && enclosing_open(m, end - 1).is_some_and(|open| m[..open].trim_ascii_end().ends_with(b"=>"))
}

/// The end of the first block after `at`, before `to`: the one of an `else` or an `else if`.
fn block_after(m: &[u8], mut at: usize, to: usize) -> Option<usize> {
    while at < to {
        match m[at] {
            b'{' => return matching(m, at),
            b'(' | b'[' => at = matching(m, at)? + 1,
            _ => at += 1,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file, touches};

    const COMMAND: &str = "crates/engine/src/cmd/grid.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "param-in-edit").collect()
    }

    /// The lines of the hits in a command with this body, whose first line is 1.
    fn in_command(body: &str) -> Vec<usize> {
        let src = format!("fn grid(s: &mut Session, p: &Value) -> Result<Value> {{\n{body}\n}}\n");
        hits_in(COMMAND, &src).into_iter().map(|h| h.line - 1).collect()
    }

    #[test]
    fn a_param_that_can_refuse_inside_an_edit_is_reported() {
        for body in [
            "s.edit(\"Grid\", |d, _| {\nlet rows = number_or(p, \"rows\", 1.0, C)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\ngrid_count(p, \"rows\", C).map_err(|e| bad(C, e))?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nsuper::point_fields(d, &p, C)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = p.get(\"rows\").and_then(Value::as_u64).ok_or_else(|| bad(C, \"rows\"))?;\nOk(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = p.get(\"rows\").map(parse_rows).transpose()?;\nOk(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = p.get(\"rows\").and_then(optional_rows).transpose()?;\nOk(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn set_rows(d, p);\n})?;",
            "s.edit(\"Grid\", |d, _| {\nset_rows(d, p)\n})?;",
            "s.edit(\"Grid\", |d, _| -> std::result::Result<(), EngineError> {\nset_rows(d, p)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nd.grid.set_rows(p)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nd.rows = p[\"rows\"].as_u64().ok_or(MISSING)?;\nOk(())\n})?;",
            "s.edit(\"Grid\",\n|d, _| set_rows(d, p))?;",
            "s.edit(\"Grid\",\n|d, _| grid::set_rows::<Vec<u8>>(d, p))?;",
            "s.edit(\"Grid\",\nmove |d, _| set_rows(d, p))?;",
            "s.edit_with_mesh_transforms(\"Grid\", |d, _, _| {\nset_rows(d, p)?;\nOk(())\n})?;",
            "join_step(s, \"Join\", &ids, |d, _| {\nset_rows(d, p)?;\nOk(())\n})?;",
            // A closure in a local, and params that a local holds.
            "let rows = |d: &mut Document, _: &mut Selection| {\nset_rows(d, p)?;\nOk(())\n};\ns.edit(\"Grid\", rows)?;",
            "let params = without_nulls(p); s.edit(\"Grid\", |d, _| {\nset_rows(d, &params)?;\nOk(())\n})?;",
            "let params = row_params(s, p, C)?; s.edit(\"Grid\", |d, _| {\nset_rows(d, &params)?;\nOk(())\n})?;",
            "let given = p.clone(); s.edit(\"Grid\", |d, _| {\nset_rows(d, &given)?;\nOk(())\n})?;",
            "let p = &with_frame(p)?; s.edit(\"Grid\", |d, _| {\nset_rows(d, p)?;\nOk(())\n})?;",
            "let q = p.clone(); let p = &q; s.edit(\"Grid\", |d, _| {\nset_rows(d, p)?;\nOk(())\n})?;",
            "let linked = link_stops(&s.doc()?.doc, p).map_err(|e| bad(C, e))?; let linked = link_stop_edit(d, linked)?; let p = &linked; s.edit(\"Grid\", |d, _| {\nset_rows(d, p)?;\nOk(())\n})?;",
            "let given = p.clone(); let given = with_defaults(&given); s.edit(\"Grid\", |d, _| {\nset_rows(d, &given)?;\nOk(())\n})?;",
            // Params that a local inside the edit holds.
            "s.edit(\"Grid\", |d, _| { let given = p.clone();\nset_rows(d, &given)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| { let given = &p; let mut rows = given.clone();\nset_rows(d, &rows)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| { let params = without_nulls(p);\nset_rows(d, &params)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| { ids.iter().try_for_each(|id| { let given = p;\nset_rows(d, id, given) }) })?;",
            // A missing value becomes an error again.
            "s.edit(\"Grid\", |d, _| {\nlet rows = p.get(\"rows\").and_then(Value::as_u64).or(p.get(\"count\").and_then(Value::as_u64)).ok_or_else(|| bad(C, \"rows\"))?;\nd.set(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = p.get(\"rows\").or_else(|| p.get(\"count\")).ok_or(MISSING)?;\nd.set(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = optional_count(p).or_else(fallback).ok_or(MISSING)?;\nd.set(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = number(p).ok().ok_or(MISSING)?;\nd.set(rows)\n})?;",
            // The last expression of a branch.
            "s.edit(\"Grid\", |d, _| { if all {\nset_rows(d, p)\n} else if one { Ok(()) } else { Err(NONE) }\n})?;",
            "s.edit(\"Grid\", |d, _| { if one { Ok(()) } else {\nset_rows(d, p)\n} })?;",
            "s.edit(\"Grid\", |d, _| match kind {\nKind::Rows => set_rows(d, p),\nKind::Other => Ok(()),\n})?;",
            "s.edit(\"Grid\", |d, _| match kind {\nKind::Rows => { set_rows(d, p) }\nKind::Other => Ok(()),\n})?;",
            "s.edit(\"Grid\", |d, _| { let result = match kind {\nKind::Rows => set_rows(d, p),\nKind::Other => Ok(()),\n}.map_err(|e| bad(C, e))?; Ok(result) })?;",
            "s.edit(\"Grid\", |d, _| { let result = if all {\nset_rows(d, p)\n} else { Ok(()) }.map_err(|e| bad(C, e))?; Ok(result) })?;",
            "s.edit(\"Grid\", |d, _| { let result = {\nset_rows(d, p)\n}.map_err(|e| bad(C, e))?; Ok(result) })?;",
            "s.edit(\"Grid\", |d, _| { return if all {\nset_rows(d, p)\n} else { Ok(()) }; })?;",
            "s.edit(\"Grid\", |d, _| { return if one { Ok(()) } else {\nset_rows(d, p)\n}; })?;",
            "s.edit(\"Grid\", |d, _| { return match kind {\nKind::Rows => set_rows(d, p),\nKind::Other => Ok(()),\n}; })?;",
            "s.edit(\"Grid\", |d, _| { return {\nset_rows(d, p)\n}; })?;",
            // In a closure inside the one of the edit.
            "s.edit(\"Grid\", |d, _| {\nids.iter().try_for_each(|id| { set_rows(d, id, p)?; Ok(()) })\n})?;",
            "s.edit(\"Grid\", |d, _| {\nids.iter().try_for_each(|id| -> Result<(), EngineError> { set_rows(d, id, p)?; Ok(()) })\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = ids.iter().map(|id| rows_of(id, p)).collect::<Result<Vec<_>>>()?;\nOk(rows)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet row = |id| rows_of(id, p);\nrow(first)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet row = |id| rows_of(id, p);\nids.iter().try_for_each(row)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet check = || validate(p);\n{ let check = || Ok(()); check()?; }\ncheck()?; Ok(())\n})?;",
        ] {
            assert_eq!(in_command(body), [2], "{body}");
        }
    }

    #[test]
    fn a_param_that_refuses_before_the_edit_or_never_is_not_reported() {
        for body in [
            "let rows = number_or(p, \"rows\", 1.0, C)?;\ns.edit(\"Grid\", |d, _| set_rows(d, rows))?;",
            "s.edit(label(p)?, |d, _| Ok(()))?;",
            "s.edit(label(p)?, |d, _| -> std::result::Result<(), EngineError> { set_rows(d, rows) })?;",
            "s.edit(\"Grid\", |d, _| {\nreturn p.get(\"rows\").map(Value::as_u64);\n})?;",
            "s.edit(\"Grid\", |d, _| {\nif let Some(v) = p.get(\"on\").and_then(Value::as_bool) {\nd.on = v;\n}\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\napply_options(d, p);\nlet on = str_param(p, \"on\").is_some();\nlast(d, on)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nd.params = json!(p);\nOk(Some(p))\n})?;",
            "s.edit(\"Grid\", |d, _| {\nset_rows(d, &with_stops(p, d))?;\nOk(())\n})?;",
            // Another value of that name.
            "s.edit(\"Grid\", |d, _| {\nfor (p, rule) in parts {\nclipped(p, rule)?;\n}\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet p = d.parent(id);\nd.remove(p)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nids.iter().try_for_each(|p| d.remove(p))?;\nd.p.remove(self.p)?;\nOk(())\n})?;",
            "let ids = super::targets(s, p)?;\ns.edit(\"Grid\", |d, _| {\nd.wrap(&ids)?;\nOk(())\n})?;",
            "let params = effect.params.clone();\ns.edit(\"Grid\", |d, _| {\nd.add(&params)?;\nOk(())\n})?;",
            "let params = &effect.params;\ns.edit(\"Grid\", |d, _| {\nd.add(params)?;\nOk(())\n})?;",
            "let p = &effect.params; let params = &p;\ns.edit(\"Grid\", |d, _| {\nd.add(params)?;\nOk(())\n})?;",
            "let params = checked_ids_param(s, p, \"ids\", C)?;\ns.edit(\"Grid\", |d, _| set_rows(d, &params))?;",
            "let params = row_param(p)?;\ns.edit(\"Grid\", |d, _| set_rows(d, &params))?;",
            "let params = number_or(p, \"rows\", 1, C)?;\ns.edit(\"Grid\", |d, _| set_rows(d, &params))?;",
            "let params = parse_rows(p)?;\ns.edit(\"Grid\", |d, _| set_rows(d, &params))?;",
            "let params = checked_rows(p)?;\ns.edit(\"Grid\", |d, _| set_rows(d, &params))?;",
            "s.edit(\"Grid\", |d, _| {\nlet params = checked_rows(p).unwrap_or_default();\nset_rows(d, &params)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet rows = p[\"rows\"].clone();\nset_rows(d, &rows)?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet given = p.clone();\nlet given = d.rows();\nd.set(given)?;\nOk(())\n})?;",
            "let ids = super::targets(s, p)?;\ns.edit(\"Grid\", |d, _| {\nd.wrap(&ids)?;\nlet ids = p.clone();\nd.keep(ids);\nOk(())\n})?;",
            "let given = rows;\ns.edit(\"Grid\", |d, _| {\nd.set(given)?;\nlet given = p.clone();\nd.keep(given);\nOk(())\n})?;",
            // An error that stays inside the edit, and a branch whose value is not the one of the closure.
            "s.edit(\"Grid\", |d, _| {\nlet row = || -> Result<u64> { Ok(count(p)?) };\nd.rows = row().unwrap_or(1);\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet row = || -> Result<u64, EngineError> {\nlet n = count(p)?;\nOk(n)\n};\nd.rows = row().unwrap_or(1);\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nd.rows = Some(1).map(|n| -> Result<u64, EngineError> { let n = count(p, n)?; Ok(n) }).and_then(Result::ok).unwrap_or(1);\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nd.rows = Some(1).map(|n| count(p, n)).and_then(Result::ok).unwrap_or(1);\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nids.iter().filter(|id| names(p, id)).try_for_each(|id| d.remove(id))\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet keep = |id| names(p, id);\nids.iter().filter(keep).try_for_each(|id| d.remove(id))\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet check = || validate(p);\nlet check = || Ok(());\ncheck()?; Ok(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nlet check = |id| validate(p, id);\nlet check = |id| Ok(());\nids.iter().try_for_each(check)\n})?;",
            "let change = |d, _| set_rows(d, p);\nlet change = other;\ns.edit(\"Grid\", change)?;",
            "s.edit(\"Grid\", |d, _| {\nlet on = if all { is_on(p) } else { true };\nd.set(on)\n})?;",
            "s.edit(\"Grid\", |d, _| {\nd.set(match kind { Kind::Rows => is_on(p), Kind::Other => false })\n})?;",
            "s.edit(\"Grid\", |d, _| {\nset_rows(d, p).or(Ok(()))\n})?;",
            "s.edit(\"Grid\", |d, _| {\nset_rows(d, p).or_else(|_| fallback(d))?;\nOk(())\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn number(p).or_else(|_| fallback()).ok().ok_or(MISSING);\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn number(p).ok();\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn number(p).err().ok_or(MISSING);\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn count(p).unwrap_or(1);\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn count(p).unwrap_or_else(|_| 1);\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn count(p).unwrap_or_default();\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn number(p).is_ok();\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn number(p).is_err();\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn p.get(\"rows\").is_some();\n})?;",
            "s.edit(\"Grid\", |d, _| {\nreturn p.get(\"rows\").is_none();\n})?;",
            "s.edit(\"Grid\", |d, _| { let result = match kind {\nKind::Rows => set_rows(d, p),\nKind::Other => Ok(()),\n}.or(Ok(()))?; Ok(result) })?;",
            "s.edit(\"Grid\", |d, _| { let result = if all {\nset_rows(d, p)\n} else { Ok(()) }.or(Ok(()))?; Ok(result) })?;",
            "s.edit(\"Grid\", |d, _| { let result = {\nset_rows(d, p)\n}.or(Ok(()))?; Ok(result) })?;",
            "s.edit(\"Grid\", |d, _| { return {\nset_rows(d, p)\n}.or(Ok(())); })?;",
            // Closures that run before the typing ends, or that run commands.
            "super::appearance::edit_items(s, &ids, C, |n, _| {\nset_rows(n, p)?;\nOk(())\n})?;",
            "super::typepath::edit(s, &ids, \"Grid\", |ap, _, _| {\nset_rows(ap, p)?;\nOk(())\n})?;",
            "edit(s, p, C, |f, sp| {\npoint_fields(p, f, sp)?;\nOk(())\n})?;",
            "super::gradient::edit_characters(s, stroke, weigh, |paint, b, xf, record| {\nset_rows(paint, p)?;\nOk(true)\n})?;",
            "s.keeping_new_art_paints(\"Grid\", |d| {\nset_rows(d, p)?;\nOk(1)\n})?;",
            "s.edit_effect(id, |s| add_effect(s, p))?;",
            "edit_counted(s, \"Grid\", |d| {\nset_rows(d, p)?;\nOk(1)\n})?;",
            "edits_as_one(s, |s| set_rows(s, p))?;",
        ] {
            assert_eq!(in_command(body), [0usize; 0], "{body}");
        }
    }

    #[test]
    fn only_params_and_code_of_the_engine_that_ships_are_read() {
        let command =
            |params: &str| format!("fn grid(s: &mut Session, {params}) -> Result<()> {{\n    s.edit(\"Grid\", |d, _| set_rows(d, p))\n}}\n");
        for params in ["p: &Value", "mut p: &Value", "p: &'a serde_json::Value", "ids: &[NodeId], p: &Value"] {
            assert_eq!(hits_in(COMMAND, &command(params)).len(), 1, "{params}");
        }
        let generic = command("p: &Value").replace("grid(", "grid<F: Fn(u8) -> u8>(");
        assert_eq!(hits_in(COMMAND, &generic).len(), 1, "{generic}");
        for params in ["p: Point", "p: &PathData, v: &Value", "p: &[Value]"] {
            assert!(hits_in(COMMAND, &command(params)).is_empty(), "{params}");
        }
        let src = command("p: &Value");
        assert!(hits_in("crates/tools/src/grid.rs", &src).is_empty(), "another crate");
        assert!(hits_in("crates/engine/src/cmd/grid/tests.rs", &src).is_empty(), "a test file");
        assert!(hits_in(COMMAND, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")).is_empty(), "a test module");
    }

    #[test]
    fn the_hit_covers_the_expression_and_takes_a_reason() {
        let src = "fn grid(s: &mut Session, p: &Value) -> Result<()> {\n    s.edit(\"Grid\", |d, _| {\n        let rows = p\n            .get(\"rows\")\n            .ok_or(MISSING)?;\n        d.set(rows)\n    })\n}\n";
        let found = hits_in(COMMAND, src);
        assert_eq!(found.iter().map(|h| (h.line, h.first, h.last)).collect::<Vec<_>>(), [(3, 3, 5)]);
        assert!(touches(&found[0], Some(&[4].into())), "the key");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[param-in-edit]") && failed.contains("before the edit"), "{failed}");
        let allowed =
            src.replace("        let rows", "        // test-lint: allow param-in-edit the command is refused while typing\n        let rows");
        assert_ne!(src, allowed);
        assert!(hits_in(COMMAND, &allowed).is_empty());
    }
}
