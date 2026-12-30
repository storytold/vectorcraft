//! The `dropped-edit` rule: an engine command that drops the error of an edit.
//!
//! `Session::edit` undoes an edit whose document is nested too deep or reaches past the canvas, and
//! returns why. `let _ = expand_fills(s);` drops that error with the expected one for nothing to do, so
//! the command leaves the art as it was and gives no reason.
//!
//! In code of `crates/engine/src/cmd` that ships, the rule reports a statement that drops the result
//! ([`drops_error`]) of
//!
//! - a method `edit` or one whose name starts with `edit_` or `execute`;
//! - a function in [`EDITS`];
//! - a function that gets a `&mut Session` parameter or local, or `&mut *` of one, as an argument;
//! - a function or method that gets a closure whose last expression is the result of one of these;
//! - `.map(…)` of one of these.
//!
//! An untyped closure parameter counts as a session when the enclosing call gets a session and a
//! local with the same name holds a `&mut Session` at the start of the closure.
//!
//! It also reports a call that returns no error, such as a function that only reads the session. It
//! does not report a method that gets the session (`batch.activate(s)`), a function that gets it as
//! `self` or in a field, an error that a closure gives with an early `return` or a `?`, or one that an
//! `if let Ok(…)` or a `match` leaves out.

use super::command_params::after;
use super::flow::{Callable, Source, Span, binding, callables, path_start, receiver};
use super::loops::shipped;
use super::param_in_edit::edit_arguments;
use super::unknown_command::{drops_error, statement};
use super::{
    File, Hit, Rule, calls_at, closure_body_start, closure_params_end, enclosing_open, is_ident, matching, name_byte, skip_ws, split_args, words,
};

/// The functions that give the result of an edit without a `&mut Session` parameter as an argument.
const EDITS: &[&str] = &["run_raw", "with_dropped"];

/// Finds discarded edit results in shipping code under `crates/engine/src/cmd`.
/// `module_cfgs` holds inherited `cfg` predicates used to skip test-only modules.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/engine/src/cmd/") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = callables(&file.m);
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !drops_error(file, &all, at) {
            continue;
        }
        let Some(edit) = edited(m, &all, at, &name, method) else { continue };
        let mut hit = file.hit(at, Rule::DroppedEdit, "", format!("drops the error of `{edit}`"));
        hit.first = file.lines.of(statement(m, at));
        hit.last = after(m, at).map_or(hit.line, |end| {
            let end = if m.get(end) == Some(&b'}') { m[..end].trim_ascii_end().len() - 1 } else { end };
            file.lines.of(end)
        });
        hits.push(hit);
    }
    hits
}

/// The function or method whose edit gives the value of the call of `name` at `at`.
fn edited(m: &[u8], all: &[Callable], at: usize, name: &str, method: bool) -> Option<String> {
    let edits = if method { name == "edit" || name.starts_with("edit_") || name.starts_with("execute") } else { EDITS.contains(&name) };
    let arguments = edit_arguments(m, at);
    if edits || !method && arguments.iter().any(|&argument| is_session(m, all, argument, at)) {
        return Some(name.to_owned());
    }
    if method
        && name == "map"
        && let Some(edit) = edited_value(m, all, receiver(m, at))
    {
        return Some(edit);
    }
    arguments.into_iter().find_map(|argument| edited_value(m, all, closure_value(m, argument)?))
}

/// [`edited`] of the call that the expression or the block `span` ends with.
fn edited_value(m: &[u8], all: &[Callable], (from, to): Span) -> Option<String> {
    let end = skip_ws(m, to);
    let (at, name, method) = calls_at(m, from, to).into_iter().find(|&(at, ..)| after(m, at) == Some(end))?;
    edited(m, all, at, &name, method)
}

/// The body of the closure that the argument is, without the braces of a block.
fn closure_value(m: &[u8], (from, to): Span) -> Option<Span> {
    let from = skip_ws(m, from);
    let pipe = if m[from..to].starts_with(b"move") { skip_ws(m, from + "move".len()) } else { from };
    if m.get(pipe) != Some(&b'|') {
        return None;
    }
    let body = closure_body_start(m, closure_params_end(m, pipe, to)?, to);
    if m.get(body) == Some(&b'{') { Some((body + 1, matching(m, body)?)) } else { Some((body, to)) }
}

/// Whether the expression, read where the code at `pos` is, is a local that holds a `&mut Session`, or
/// `&mut *` of one. For an untyped closure parameter, the enclosing call must get a session and the
/// expression must refer to a session at the start of the closure, before the parameter is in scope.
fn is_session(m: &[u8], all: &[Callable], (from, to): Span, pos: usize) -> bool {
    let place = m[from..to].trim_ascii();
    let reborrowed = place.strip_prefix(b"&mut").and_then(|place| place.trim_ascii_start().strip_prefix(b"*"));
    let name = reborrowed.unwrap_or(place).trim_ascii();
    if name.is_empty() || !name.iter().all(|&c| name_byte(c)) {
        return false;
    }
    let text = String::from_utf8_lossy(name);
    let Some((start, source)) = binding(m, all, &text, pos) else { return false };
    // The parameters or the `let` that bind the name, and whether they are those of a closure.
    let (start, end, closure) = match source {
        Some(Source::Param(own, _)) => (all[own].span.0, all[own].body.0, all[own].scope.is_some()),
        Some(Source::Let(value)) => (start, value.0, false),
        None if m[start] == b'|' => (start, closure_params_end(m, start, m.len()).unwrap_or(start), true),
        // A loop, a pattern or an assignment gives the name its value.
        None => return false,
    };
    if words(m, b"Session", start, end).into_iter().any(|at| session_name(m, at) == Some(name)) {
        return true;
    }
    let typed = words(m, name, start, end).into_iter().any(|at| m.get(skip_ws(m, at + name.len())) == Some(&b':'));
    if typed {
        return false;
    }
    if let Some(Source::Let(value)) = source {
        return is_session(m, all, value, start);
    }
    closure && gets_session(m, all, start) && is_session(m, all, (from, to), start)
}

/// Whether the call that gets the closure at `at` has a session receiver or an earlier session
/// argument, as in `s.run_nested(|s| …)` and `in_one_step(s, |s| …)`.
/// Closures passed to `edit` or `edit_…` methods get a `Document` and a `Selection`.
fn gets_session(m: &[u8], all: &[Callable], at: usize) -> bool {
    let Some(open) = enclosing_open(m, at).filter(|&open| m[open] == b'(') else { return false };
    let end = m[..open].trim_ascii_end().len();
    let name = path_start(m, end);
    if m[..name].trim_ascii_end().ends_with(b".") {
        let method = &m[name..end];
        if method == b"edit" || method.starts_with(b"edit_") {
            return false;
        }
        if is_session(m, all, receiver(m, name), at) {
            return true;
        }
    }
    let before = split_args(m, open + 1, at);
    before.into_iter().any(|argument| is_session(m, all, argument, at))
}

/// The name that has the type `&mut Session`, whose `Session` is at `at`.
fn session_name(m: &[u8], at: usize) -> Option<&[u8]> {
    let mutable = m[..path_start(m, at)].trim_ascii_end().strip_suffix(b"mut")?.trim_ascii_end();
    let borrow = match mutable.strip_suffix(b"&") {
        Some(before) => before,
        // `&'a mut Session`
        None => mutable[..mutable.iter().rposition(|&c| !is_ident(c))?].trim_ascii_end().strip_suffix(b"&")?,
    };
    let before = borrow.trim_ascii_end().strip_suffix(b":")?.trim_ascii_end();
    let start = before.iter().rposition(|&c| !name_byte(c)).map_or(0, |end| end + 1);
    Some(&before[start..])
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file, touches};

    const COMMAND: &str = "crates/engine/src/cmd/expand.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-edit").collect()
    }

    fn in_command(body: &str) -> Vec<String> {
        let src = format!("fn expand(s: &mut Session, p: &Value) -> Result<Value> {{\n{body}\n    Ok(json!({{}}))\n}}\n");
        hits_in(COMMAND, &src).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn an_edit_whose_error_is_dropped_is_reported() {
        for (body, name) in [
            ("let _ = s.edit(\"Expand\", |d, sel| fills(d, sel));", "edit"),
            ("s.edit_if_changed(\"Expand\", |d, _| fills(d)).ok();", "edit_if_changed"),
            ("_ = s.execute(\"object.expand\", p);", "execute"),
            ("_ = s.execute_step(step);", "execute_step"),
            ("drop(run_raw(s, \"object.expand\", p));", "run_raw"),
            ("let _ = with_dropped(expand_all);", "with_dropped"),
            ("let _ = expand_fills(s, p);", "expand_fills"),
            ("super::paint::expand_fills(&mut *s, p).ok();", "expand_fills"),
            ("if fill {\n    expand_fills(\n        s,\n        p,\n    )\n    .ok();\n}", "expand_fills"),
            ("expand_fills(s, p).map(drop).ok();", "expand_fills"),
        ] {
            assert_eq!(in_command(body), [format!("drops the error of `{name}`")], "{body}");
        }
    }

    #[test]
    fn an_edit_in_a_closure_whose_result_is_dropped_is_reported() {
        for (body, name) in [
            ("let _ = confine(roots, || expand_fills(s, p));", "expand_fills"),
            ("let _ = confine(roots, move || s.edit(\"Expand\", |d, _| fills(d)));", "edit"),
            ("confine(roots, || {\n    let to = target(p);\n    expand_fills(s, to)\n}).ok();", "expand_fills"),
            ("confine(roots, || -> Result<(), EngineError> { expand_fills(s, p) }).ok();", "expand_fills"),
            ("let _ = ids.first().map(|id| expand_one(s, *id));", "expand_one"),
            ("ids.iter().try_for_each(|id| -> Result<()> { expand_one(s, *id) }).ok();", "expand_one"),
        ] {
            assert_eq!(in_command(body), [format!("drops the error of `{name}`")], "{body}");
        }
    }

    #[test]
    fn the_session_is_known_by_the_type_of_its_parameter() {
        for param in ["session: &mut Session", "session: &'a mut Session", "p: &Value, session: &mut crate::Session"] {
            let src = format!("fn expand<'a>({param}) {{\n    let _ = expand_fills(session);\n}}\n");
            assert_eq!(hits_in(COMMAND, &src).len(), 1, "{param}");
        }
        for param in ["session: &Session", "session: &mut Document", "other: &mut Session, session: u8"] {
            let src = format!("fn expand<'a>({param}) {{\n    let _ = expand_fills(session);\n}}\n");
            assert_eq!(hits_in(COMMAND, &src), [], "{param}");
        }
        let before = "fn other(session: &mut Session) {}\nfn expand(session: u8) {\n    let _ = expand_fills(session);\n}\n";
        assert_eq!(hits_in(COMMAND, before), [], "a parameter of another function");
    }

    #[test]
    fn a_name_counts_as_the_session_where_it_holds_it() {
        for body in [
            "in_one_step(s, |s| {\n    let _ = expand_fills(s, p);\n    Ok(())\n})?;",
            "s.run_nested(move |s| {\n    let _ = expand_fills(s, p);\n    Ok(())\n})?;",
            "let again = |s: &mut Session| {\n    let _ = expand_fills(s, p);\n};",
            "let session = &mut *s;\nlet _ = expand_fills(session, p);",
        ] {
            assert_eq!(in_command(body).len(), 1, "{body}");
        }
        for body in [
            "for s in 0..3 {\n    let _ = helper(s);\n}",
            "let s = 3;\nlet _ = helper(s);",
            "let shared: &Session = s;\nlet _ = read_snapshot(shared);",
            "if let Some(s) = name {\n    let _ = helper(s);\n}",
            "let first = |s: usize| {\n    let _ = helper(s);\n};",
            "names.iter().for_each(|s: &String| {\n    let _ = helper(s);\n});",
            "names.iter().for_each(|s| {\n    let _ = helper(s);\n});",
            "s.edit(\"Expand\", |d, _| {\n    let _ = std::mem::replace(d, x);\n    Ok(())\n})?;",
            "s.edit(\"Expand\", |d, s| { let _ = std::mem::take(s); Ok(()) })?;",
        ] {
            assert!(in_command(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn a_result_that_is_used_and_another_call_are_not_reported() {
        for body in [
            "expand_fills(s, p)?;",
            "let _ = expand_fills(s, p)?;",
            "let done = expand_fills(s, p).is_ok();",
            "let left = expand_fills(s, p).ok();",
            "if let Err(e) = s.edit(\"Expand\", |d, _| fills(d)) {\n    undone.note(e)?;\n}",
            "let _ = tx.send(expand_fills(s, p));",
            "let _ = d.remove_edit_layer(layer);",
            "let _ = read_all(&s.docs);",
            "let _ = batch.activate(s);",
            "std::fs::remove_file(path).ok();",
        ] {
            assert!(in_command(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn only_code_of_the_commands_that_ships_is_read() {
        let command = "fn expand(s: &mut Session) {\n    let _ = expand_fills(s);\n}\n";
        assert_eq!(hits_in(COMMAND, command).len(), 1);
        for path in ["crates/engine/src/cmd/expand/tests.rs", "crates/engine/src/session/edit.rs", "crates/ui-egui/src/panels/swatches.rs"] {
            assert_eq!(hits_in(path, command), [], "{path}");
        }
        assert_eq!(hits_in(COMMAND, &format!("#[cfg(test)]\nmod tests {{\n{command}}}\n")), [], "a test module");
    }

    #[test]
    fn the_hit_ends_at_the_call_in_a_block_tail() {
        let src = "fn expand(s: &mut Session) {\n    _ = expand_fills(\n        s,\n    )\n}\n";
        let found = hits_in(COMMAND, src);
        assert_eq!(found.iter().map(|h| h.last).collect::<Vec<_>>(), [4]);
    }

    #[test]
    fn the_hit_covers_the_statement_and_takes_a_reason() {
        let src = "fn expand(s: &mut Session, p: &Value) {\n    let _ =\n        expand_fills(\n            s,\n            p,\n        );\n}\n";
        let found = hits_in(COMMAND, src);
        assert_eq!(found.iter().map(|h| (h.line, h.first, h.last)).collect::<Vec<_>>(), [(3, 2, 6)]);
        assert!(touches(&found[0], Some(&[4].into())), "an argument");
        assert!(!touches(&found[0], Some(&[1].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-edit") && failed.contains("nothing to do"), "{failed}");
        let allowed = src.replace("    let _ =", "    // test-lint: allow dropped-edit the next save says why\n    let _ =");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(COMMAND, &allowed), []);
    }
}
