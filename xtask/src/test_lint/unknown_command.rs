//! The `unknown-command` rule: a test or the desktop app that runs a command by an id that no command has.
//!
//! `s.execute("document.close", &json!({})).unwrap()` fails, because the engine has `file.close`. With
//! `.ok();` or `let _ =` the test passes and goes on without the step it is about.
//!
//! The rule reads the runs that [`super::command_params`] finds in test code: the ones whose failure fails
//! the test, also through the functions of the file, and the ones whose error the code drops
//! ([`drops_refusal`]). The id has to be one that the engine declares ([`super::command_specs::ids`]). It
//! reports an id that a literal holds, or a local with one, and that has the form of a command's id.
//!
//! In the desktop app's tests it also reads `app.run("file.save", …)`. That id can be one of the
//! engine's or of the app's. The app's are the ones in `crates/mcp/src/ui_catalog.rs`, which
//! `cargo xtask ui-commands` writes from the app's table, with the ones in [`UNLISTED`].
//!
//! It does not report a run that the test expects to be refused, or one whose result it reads. A test can
//! also expect the refusal as the `None` of a function that has the run with an `.ok()?`: then an
//! assertion needs the `None` of every call of the function ([`expects_none`]). The rule leaves out the
//! ids of the plug-ins that tests install (`plugin.<plugin>.<command>`), and in `app.run` the ids that
//! panels put together from parts (`ui.<panel>.<command>`, less the ones in [`LISTED`]).
//!
//! In the desktop app's code that ships, it reads an id that comes before a `json!(…)`, a `&json!(…)` or a
//! `serde_json::json!(…)`, as the first argument of a call or the first part of a tuple ([`shipped`]). A
//! tuple can hold the command for a later `app.run(command, params)`, so the id counts wherever the two are
//! run. Names of settings have the same form (`("security.openPassword", json!(text))`), so the id has to be
//! in the family of a command, as `pdf.preset.rename` is in the one of `pdf.preset.save`.

use std::collections::HashSet;

use super::command_params::after;
use super::counted_rows::is_there;
use super::flow::{Callable, binding, holder, path_start, plain_let, receiver, std_drop, unnamed};
use super::loops::{left_by, loops};
use super::types::after_attributes;
use super::unheld_answer::needs_none;
use super::{
    File, Hit, Rule, block_close, command_specs, contains, dropped_frame, in_regions, is_ident, literals_in, mask, matching, skip_ws, words,
};
use crate::ui_commands::MIRROR;

/// The commands that the app runs and its list leaves out.
const UNLISTED: &[&str] = &["ui.dock", "window.panel.minimize"];

/// What the ids `ui.<name>.<command>` that the app's list holds start with. Panels put the other ones
/// together from parts.
const LISTED: &[&str] =
    &["ui.action.", "ui.actionSet.", "ui.charStyleOptions.", "ui.conceptVector.", "ui.paraStyleOptions.", "ui.pdfSummary.", "ui.quickActions."];

/// The functions of tests that give back the answer of the run that they get.
const GIVING_BACK: &[&str] = &["no_panic"];

/// The ids that a run can name.
#[derive(Default)]
pub(super) struct Ids {
    engine: HashSet<String>,
    /// The ids of the app's commands. Empty when their list was not read.
    app: HashSet<String>,
}

impl Ids {
    /// The ids that the code of `files` gives.
    pub(super) fn of(files: &[(String, String)]) -> Ids {
        let mut app = HashSet::new();
        for (_, src) in files.iter().filter(|(path, _)| path == MIRROR) {
            let m = mask(src);
            // Each entry is a tuple that starts with the id.
            for open in (0..m.len()).filter(|&i| m[i] == b'(' && m.get(skip_ws(&m, i + 1)) == Some(&b'"')) {
                let id = literals_in(src.as_bytes(), &m, open, matching(&m, open).unwrap_or(open)).into_iter().next();
                app.extend(id.and_then(|id| String::from_utf8(id).ok()).filter(|id| is_id(id)));
            }
        }
        if !app.is_empty() {
            app.extend(UNLISTED.iter().map(|&id| id.to_owned()));
        }
        Ids { engine: command_specs::ids(files), app }
    }

    pub(super) fn has_app(&self) -> bool {
        !self.app.is_empty()
    }

    /// Whether the engine has no command `id`.
    pub(super) fn lacks(&self, id: &str) -> bool {
        !self.engine.is_empty() && is_id(id) && !of_plugin(id) && !self.engine.contains(id)
    }

    /// Whether neither the engine nor the app has a command `id`.
    pub(super) fn app_lacks(&self, id: &str) -> bool {
        !self.app.is_empty() && self.lacks(id) && !of_panel(id) && !self.app.contains(id)
    }

    /// Whether a command of the engine or of the app has the same id as `id` up to the last `.`.
    fn has_family(&self, id: &str) -> bool {
        let Some((family, _)) = id.rsplit_once('.') else { return false };
        self.engine.iter().chain(&self.app).any(|known| known.rsplit_once('.').is_some_and(|(own, _)| own == family))
    }
}

/// Whether the file is in a desktop app crate where `app.run(…)` runs a command.
pub(super) fn in_app(path: &str) -> bool {
    path.starts_with("crates/ui-egui/") || path.starts_with("crates/ui-dialogs/")
}

/// Whether the file can have an `app.run(…)`, or an id for one with its parameters.
pub(super) fn concerns(path: &str, src: &[u8]) -> bool {
    in_app(path) && (contains(src, b"run") || contains(src, b"json!"))
}

/// The ids with parameters in the app's code that ships which no command has: `("document.close", json!({…}))`.
pub(super) fn shipped(file: &File, ids: &Ids) -> Vec<Hit> {
    if !in_app(file.path) {
        return vec![];
    }
    let opens = (0..file.m.len()).filter(|&at| file.m[at] == b'(' && !in_regions(&file.regions, at));
    let named = opens.filter_map(|open| before_json(file, open)).filter(|(_, id)| ids.app_lacks(id) && ids.has_family(id));
    named.map(|(at, id)| file.hit(at, Rule::UnknownCommand, "", note(&id, false))).collect()
}

/// The string literal right after the `(` at `open`, with its place, when a `json!` is the next value, also one with a
/// `&` or a `serde_json::` before it.
fn before_json(file: &File, open: usize) -> Option<(usize, String)> {
    let m = &file.m;
    let at = |from: usize, byte: u8| Some(skip_ws(m, from)).filter(|&at| m.get(at) == Some(&byte));
    let start = at(open + 1, b'"')?;
    let end = start + 1 + m[start + 1..].iter().position(|&c| c == b'"')?;
    let next = at(end + 1, b',')? + 1;
    let next = skip_ws(m, at(next, b'&').map_or(next, |borrow| borrow + 1));
    let value = m[next..].strip_prefix(b"serde_json::").unwrap_or(&m[next..]);
    let text = value.starts_with(b"json!").then(|| file.src[start + 1..end].to_vec())?;
    Some((start, String::from_utf8(text).ok()?))
}

/// Whether the id has the form of an installed plug-in's command, `plugin.<plugin>.<command>`.
fn of_plugin(id: &str) -> bool {
    id.strip_prefix("plugin.").is_some_and(|rest| rest.contains('.'))
}

/// Whether the id can be one that a panel puts together, `ui.<panel>.<command>`.
fn of_panel(id: &str) -> bool {
    id.strip_prefix("ui.").is_some_and(|rest| rest.contains('.')) && !LISTED.iter().any(|head| id.starts_with(head))
}

/// Whether the text has the form of a command's id: names with a `.` between them.
fn is_id(text: &str) -> bool {
    text.contains('.') && text.split('.').all(|part| !part.is_empty() && part.bytes().all(is_ident))
}

pub(super) fn note(id: &str, drops: bool) -> String {
    if drops { format!("no command has the id `{id}`, and the refusal is dropped") } else { format!("no command has the id `{id}`") }
}

/// Whether the code drops an error of the run at `at`: its statement does ([`drops_error`]), or the caller
/// gets `None` in its place ([`gives_none`]). The answer can go through a function in [`GIVING_BACK`] first.
pub(super) fn drops_refusal(file: &File, all: &[Callable], at: usize) -> bool {
    gives_none(&file.m, at) || drops_error(file, all, answer_at(&file.m, at))
}

/// Whether an `.ok()?` after the run at `at` gives the caller of the function `None` in place of an error.
pub(super) fn gives_none(m: &[u8], at: usize) -> bool {
    let next = after(m, answer_at(m, at)).and_then(|next| after_ok(m, next));
    next.is_some_and(|next| m.get(next) == Some(&b'?'))
}

/// Whether an assertion needs the call at `at` to give `None` ([`needs_none`]), directly or through a local. The
/// assertion on a local has to run whenever the call does ([`runs_with`]). Only the first use of a mutable local can
/// show what the call gave it.
pub(super) fn expects_none(file: &File, all: &[Callable], at: usize) -> bool {
    let m = &file.m;
    let Some(next) = after(m, at) else { return false };
    let (value, start) = ((receiver(m, at).0, next), after_attributes(m, statement(m, at), at));
    let local = m[start..].starts_with(b"let ").then(|| plain_let(m, start)).flatten().filter(|&(_, given)| given == value);
    needs_none(m, value)
        || local.is_some_and(|(name, _)| {
            let mutable = m[skip_ws(m, start + "let".len())..].starts_with(b"mut ");
            let mut uses = words(m, name.as_bytes(), next, block_close(m, start)).into_iter().filter_map(|at| {
                let (of, source) = binding(m, all, &name, at)?;
                (of == start).then_some((at, source.is_some()))
            });
            let needs_it = |(at, has_source): (usize, bool)| has_source && runs_with(file, all, next, at) && needs_none(m, (at, at + name.len()));
            if mutable { uses.next().is_some_and(needs_it) } else { uses.any(needs_it) }
        })
}

/// Whether the code at `at` runs whenever the call that ends at `from` before it does: both are in the same block and the
/// same closure, no `cfg` covers only the code at `at`, and nothing between them skips it. A `return` or `?` of an inner
/// function or closure does not skip it, and neither does a `break` or `continue` of an inner loop.
fn runs_with(file: &File, all: &[Callable], from: usize, at: usize) -> bool {
    let m = &file.m;
    // The function and the closure that a `return` at `at` can leave.
    let place = |at: usize| (holder(all, at), unnamed(m, all, at));
    let own = place(from);
    let mut returns = (from..at).filter(|&i| m[i] == b'?').chain(words(m, b"return", from, at));
    let breaks = [words(m, b"break", from, at), words(m, b"continue", from, at)].concat();
    let loops = if breaks.is_empty() { vec![] } else { loops(m) };
    block_close(m, from) == block_close(m, at)
        && place(at) == own
        && is_there(file, at, from)
        && returns.all(|at| place(at) != own)
        && breaks.into_iter().all(|at| left_by(m, at, &loops).is_some_and(|left| left.start > from))
}

/// Where the code has the answer of the run at `at`: that call, or the outermost call of a function in
/// [`GIVING_BACK`] around it.
pub(super) fn answer_at(m: &[u8], mut at: usize) -> usize {
    while let Some(outer) = giving_back(m, at) {
        at = outer;
    }
    at
}

/// The call of a function in [`GIVING_BACK`] whose argument is the call at `at`.
fn giving_back(m: &[u8], at: usize) -> Option<usize> {
    let next = past_comma(m, after(m, at)?);
    let head = m[..receiver(m, at).0].trim_ascii_end().strip_suffix(b"(")?.trim_ascii_end();
    let name = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
    (m.get(next) == Some(&b')') && GIVING_BACK.iter().any(|known| known.as_bytes() == &head[name..])).then_some(name)
}

/// Where the code after the `.ok()` or the `.unwrap_or_default()` at `at` starts.
fn after_ok(m: &[u8], at: usize) -> Option<usize> {
    let name = skip_ws(m, at + 1);
    let word = m.get(name..)?.split(|&c| !is_ident(c)).next();
    if m.get(at) == Some(&b'.') && matches!(word, Some(b"ok" | b"unwrap_or_default")) { after(m, name) } else { None }
}

/// `at`, or where the `)` is when only a `,` at `at` comes before it.
fn past_comma(m: &[u8], at: usize) -> usize {
    let next = skip_ws(m, at + 1);
    if m.get(at) == Some(&b',') && m.get(next) == Some(&b')') { next } else { at }
}

/// Whether the statement of the call at `at` drops an error of it: `let _ = call;`, `_ = call;`,
/// `drop(call);`, and each with an `.ok()` or an `.unwrap_or_default()` after the call, or `call.ok();`
/// and `call.unwrap_or_default();` alone.
pub(super) fn drops_error(file: &File, all: &[Callable], at: usize) -> bool {
    let m = &file.m;
    let Some(next) = after(m, at) else { return false };
    let ok = after_ok(m, next);
    let next = past_comma(m, ok.unwrap_or(next));
    let before = m[..receiver(m, at).0].trim_ascii_end();
    // A `]` ends an attribute of the statement.
    let starts = |code: &[u8]| matches!(code.trim_ascii_end().last(), Some(b';' | b'{' | b'}' | b']'));
    let unnamed = |code: &[u8]| code.strip_suffix(b"=").and_then(|code| code.trim_ascii_end().strip_suffix(b"_")).is_some_and(starts);
    match m.get(next) {
        Some(b';') => ok.is_some() && starts(before) || unnamed(before) || !before.ends_with(b"(") && dropped_frame::thrown_away(before).is_some(),
        // The last expression of a block.
        Some(b'}') => unnamed(before),
        Some(b')') => before.strip_suffix(b"(").is_some_and(|head| {
            let end = head.trim_ascii_end().len();
            std_drop(file, all, (path_start(m, end), end))
        }),
        _ => false,
    }
}

/// Where the statement of the call at `at` starts.
pub(super) fn statement(m: &[u8], at: usize) -> usize {
    let before = &m[..receiver(m, at).0];
    skip_ws(m, before.iter().rposition(|c| b";{}".contains(c)).map_or(0, |end| end + 1))
}

#[cfg(test)]
mod tests {
    use super::super::command_params::Known;
    use super::super::{Ctx, Hit, finish, lint_file, touches};
    use super::{MIRROR, is_id};

    /// Commands as the engine declares them.
    const COMMANDS: &str = r#"
pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!("file.close", "Close", ["File"], None, "{index?}", ok, run),
        cmd!("select.all", "All", ["Select"], None, "{}", ok, run),
        cmd!("file.open", "Open", ["File"], None, text(), ok, run),
    ]
}
"#;

    /// The list of the app's commands.
    const CATALOG: &str = r#"
/// Commands such as `window.last`.
pub const UI_COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("window.next", "Next", "", "{} the next window; the same as window.cycle {back: false}. Off with one window"),
];
"#;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        hits_beside(path, src, "")
    }

    /// The hits in a file that can include `tests/support.rs`, which holds `support`.
    fn hits_beside(path: &str, src: &str, support: &str) -> Vec<Hit> {
        let own = |(path, src): (&str, &str)| (path.to_owned(), src.to_owned());
        let declaring = [("crates/engine/src/cmd/file.rs", COMMANDS), (MIRROR, CATALOG)].map(own);
        let known = Known::of(&declaring, &[own((path, src))], &|path| path.ends_with("/support.rs").then(|| support.to_owned()));
        let ctx = Ctx { params: known, ..Ctx::default() };
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "unknown-command").collect()
    }

    fn hits(src: &str) -> Vec<Hit> {
        hits_in("crates/x/src/tests.rs", src)
    }

    fn in_test(body: &str) -> String {
        format!("#[test]\nfn t() {{\n{body}\n}}\n")
    }

    fn notes(body: &str) -> Vec<String> {
        hits(&in_test(body)).into_iter().map(|h| h.note).collect()
    }

    fn app_notes(body: &str) -> Vec<String> {
        hits_in("crates/ui-egui/src/x_tests.rs", &in_test(body)).into_iter().map(|h| h.note).collect()
    }

    const UNKNOWN: &str = "no command has the id `document.close`";
    const DROPPED: &str = "no command has the id `document.close`, and the refusal is dropped";

    #[test]
    fn a_run_that_has_to_succeed_with_an_unknown_id_is_reported() {
        for body in [
            "s.execute(\"document.close\", &json!({\"force\": true})).unwrap();",
            "s.preview(\"document.close\", &Value::Null).expect(\"closes\");",
            "s.execute(\"document.close\", &made(1)).unwrap();",
            "let mut p = json!({});\np[\"force\"] = json!(true);\ns.execute(\"document.close\", &p).unwrap();",
            "let id = \"document.close\";\ns.execute(id, &json!({})).unwrap();",
            "let run = |s: &mut Session, id: &str, p: Value| s.execute(id, &p).unwrap();\nrun(&mut s, \"document.close\", json!({}));",
            "let run = |s: &mut Session, id: &str| s.execute(id, &made(1)).unwrap();\nrun(&mut s, \"document.close\");",
            "let run = |s: &mut Session, id: &str| s.execute(id, &json!({}));\nrun(&mut s, \"document.close\").unwrap();",
        ] {
            assert_eq!(notes(body), [UNKNOWN], "{body}");
        }
    }

    #[test]
    fn a_run_with_an_unknown_id_whose_refusal_is_dropped_is_reported() {
        for body in [
            "s.execute(\"document.close\", &json!({\"force\": true})).ok();",
            "if open {\n    s.execute(\"document.close\", &json!({}))\n        .ok();\n}",
            "let _ = s.execute(\"document.close\", &json!({}));",
            "let _ = s.execute(\"document.close\", &json!({})).ok();",
            "s.execute(\"document.close\", &json!({})).unwrap_or_default();",
            "#[cfg(windows)]\ns.execute(\"document.close\", &json!({})).ok();",
            "_ = s.execute(\"document.close\", &json!({}));",
            "if open {\n    _ = s.execute(\"document.close\", &json!({}))\n}",
            "drop(s.execute(\"document.close\", &json!({})));",
            "let run = |s: &mut Session, id: &str| {\n    s.execute(id, &json!({})).ok();\n};\nrun(&mut s, \"document.close\");",
            "let run = |s: &mut Session, id: &str| s.execute(id, &json!({}));\nrun(&mut s, \"document.close\").ok();",
            "let close = |s: &mut Session| s.execute(\"document.close\", &json!({}));\nclose(&mut s).ok();",
            "std::mem::drop(s.execute(\"document.close\", &json!({})));",
            "drop(\n    s.execute(\"document.close\", &json!({})),\n);",
            "let _ = no_panic(s.execute(\"document.close\", &json!({})));",
            "no_panic(s.execute(\"document.close\", &json!({}))).ok();",
            // Only the other call expects the `None`.
            "let close = |s: &mut Session, id: &str| s.execute(id, &json!({})).ok()?[\"id\"].as_u64();\n\
                assert!(close(&mut s, \"document.close\").is_none());\nlet _ = close(&mut s, \"document.close\");",
        ] {
            assert_eq!(notes(body), [DROPPED], "{body}");
        }
        let through = "fn close(s: &mut Session) -> Result<Value, EngineError> {\n    s.execute(\"document.close\", &json!({}))\n}\n#[test]\nfn t() {\n    assert!(close(&mut s).is_err());\n}\n#[test]\nfn u() {\n    let _ = close(&mut s);\n}\n";
        let found = hits(through);
        assert_eq!(found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>(), [(2, DROPPED)]);
        let touched: Vec<usize> = (1..=11).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [2, 10], "the run, and the call that drops the refusal");
        assert!(hits(&through.replace("let _ = close(&mut s);", "close(&mut s).unwrap_err();")).is_empty());
        let both = through.replace("assert!(close(&mut s).is_err());", "close(&mut s).unwrap();");
        let touched: Vec<usize> = (1..=11).filter(|&line| touches(&hits(&both)[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [2, 6, 10], "the call that fails, and the one that drops the refusal");
        let split = "#[test]\nfn t() {\n    let _ =\n        s.execute(\"document.close\", &json!({}));\n}\n";
        assert!(touches(&hits(split)[0], Some(&[3].into())), "the line that drops the refusal");
    }

    #[test]
    fn a_none_in_place_of_a_refusal_is_reported_unless_the_test_expects_it() {
        let close = "let close = |s: &mut Session| s.execute(\"document.close\", &json!({})).ok()?[\"id\"].as_u64();\n\
                     let next = |s: &mut Session| Some(close(s)? + 1);\n";
        for dropped in [
            "close(&mut s);",
            "next(&mut s);",
            "assert!(close(&mut s).is_some());",
            "let id = close(&mut s);\nassert_eq!(id, Some(3));",
            "if let Some(id) = close(&mut s) {\n    check(id);\n}",
            "if close(&mut s).is_none() {\n    return;\n}",
            "let id = close(&mut s);\nlet none = id.is_none();",
            "assert_ne!(close(&mut s), None);",
            "assert!(!close(&mut s).is_none());",
            "assert!(open || close(&mut s).is_none());",
            "assert!(close(&mut s).is_none());\nlet _ = close(&mut s);",
            "let id = close(&mut s);\nlet id = id.or(other);\nassert!(id.is_none());",
            "let mut id = close(&mut s);\nid = None;\nassert!(id.is_none());",
            "let mut id = close(&mut s);\nid.take();\nassert!(id.is_none());",
            // The assertion can be left out.
            "let id = close(&mut s);\nif id.is_none() {\n    assert!(id.is_none());\n}",
            "let id = close(&mut s);\nif id.is_some() {\n    return;\n}\nassert!(id.is_none());",
            "let id = close(&mut s);\nlet check = || assert!(id.is_none());",
            "let id = close(&mut s);\nother(&mut s)?;\nassert!(id.is_none());",
            "let id = close(&mut s);\n#[cfg(unix)]\nassert!(id.is_none());",
            "#[cfg(unix)]\nlet id = close(&mut s);\n#[cfg(windows)]\nlet id = None::<u64>;\n#[cfg(windows)]\nassert!(id.is_none());",
            "let mut id = close(&mut s);\nif open {\n    assert!(id.is_none());\n}\nid = Some(3);",
            "for row in rows {\n    let id = close(&mut s);\n    if row.open {\n        continue;\n    }\n    assert!(id.is_none());\n}",
            "'all: for row in rows {\n    let id = close(&mut s);\n    for cell in row {\n        if cell.open {\n            break 'all;\n        }\n    }\n    \
                assert!(id.is_none());\n}",
        ] {
            assert_eq!(notes(&format!("{close}{dropped}")), [DROPPED], "{dropped}");
        }
        for expected in [
            "assert!(close(&mut s).is_none());",
            "assert!(open && close(&mut s).is_none(), \"closes nothing\");",
            "assert!(next(&mut s).is_none());",
            "assert!(matches!(close(&mut s), None));",
            "assert_eq!(close(&mut s), None);",
            "assert_eq!(None, close(&mut s));",
            "assert_eq!(None, close(&mut s), \"closes nothing\");",
            "let id = close(&mut s);\nassert!(id.is_none());",
            "let id = close(&mut s);\nassert_eq!(None, id);",
            "let id = close(session()?);\nassert!(id.is_none());",
            "let mut id = close(&mut s);\nassert!(id.is_none());\nid = Some(3);",
            "let id = close(&mut s);\nif open {\n    check(&s);\n}\nassert!(id.is_none());",
            "if open {\n    let id = close(&mut s);\n    assert!(id.is_none());\n}",
            "#[cfg(unix)]\nlet id = close(&mut s);\n#[cfg(unix)]\nassert!(id.is_none());",
            // What leaves an inner loop or closure goes on at the assertion.
            "let id = close(&mut s);\nfor row in &rows {\n    if row.open {\n        continue;\n    }\n    check(row);\n    break;\n}\nassert!(id.is_none());",
            "let id = close(&mut s);\n'all: for row in &rows {\n    for cell in row {\n        break 'all;\n    }\n}\nassert!(id.is_none());",
            "let id = close(&mut s);\nlet first = || {\n    if rows.is_empty() {\n        return None;\n    }\n    rows.first()?.cell()\n};\n\
                assert!(id.is_none());",
        ] {
            assert_eq!(notes(&format!("{close}{expected}")), [""; 0], "{expected}");
        }

        let note = "no command has the id `no.such`, and the refusal is dropped";
        let made = "let made = |s: &mut Session, id: &str| {\n    let _ = s.execute(id, &json!({}));\n    None::<u64>\n};\n";
        assert_eq!(notes(&format!("{made}assert!(made(&mut s, \"no.such\").is_none());")), [note]);
        let made = "let made = |s: &mut Session, id: &str| s.execute(id, &json!({})).ok()?[\"id\"].as_u64();\n";
        assert_eq!(notes(&format!("{made}assert!(made(&mut s, \"no.such\").is_none());")), [""; 0]);
        let next = "let next = |s: &mut Session, id: &str| Some(made(s, id)?);\n";
        assert_eq!(notes(&format!("{made}{next}assert!(next(&mut s, \"no.such\").is_none());")), [""; 0]);
        let next = "let next = |s: &mut Session, id: &str| {\n    let _ = made(s, id);\n    None::<u64>\n};\n";
        assert_eq!(notes(&format!("{made}{next}assert!(next(&mut s, \"no.such\").is_none());")), [note]);
    }

    #[test]
    fn an_id_given_to_a_function_of_an_included_file_is_reported() {
        let call = "include!(\"tests/support.rs\");\n#[test]\nfn t() {\n    go(&mut s, \"document.close\", json!({}));\n}\n";
        let known = call.replace("document.close", "file.close");
        let one = call.replace(", json!({})", "");
        let expecting = call.replace("    go(", "    assert!(go(").replace(");\n}", ").is_none());\n}");
        for (support, src, note) in [
            ("fn go(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).unwrap();\n}\n", call, Some(UNKNOWN)),
            ("fn go(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).ok();\n}\n", call, Some(DROPPED)),
            ("fn go(s: &mut Session, id: &str) {\n    let _ = s.execute(id, &json!({}));\n}\n", &one, Some(DROPPED)),
            ("fn go(s: &mut Session, id: &str) {\n    s.execute(id, &json!({})).unwrap();\n}\n", &one, Some(UNKNOWN)),
            (
                "fn go(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).ok();\n    s.execute(\"select.all\", &p).unwrap();\n}\n",
                call,
                Some(DROPPED),
            ),
            ("fn go(s: &mut Session, id: &str, p: Value) {\n    _ = s.execute(id, &p)\n}\n", call, Some(DROPPED)),
            ("fn go(s: &mut Session, id: &str, p: Value) -> R {\n    s.execute(id, &p)\n}\n", &call.replace("go(", "let _ = go("), Some(DROPPED)),
            (
                "fn go(s: &mut Session, id: &str, p: Value) -> R {\n    s.execute(id, &p)\n}\n",
                &call.replace(");\n}", ").unwrap();\n}"),
                Some(UNKNOWN),
            ),
            ("fn go(s: &mut Session, id: &str, p: Value) -> R {\n    s.execute(id, &p)\n}\n", &call.replace(");\n}", ").unwrap_err();\n}"), None),
            ("fn go(s: &mut Session, id: &str, p: Value) -> Option<Value> {\n    Some(s.execute(id, &p).ok()?)\n}\n", call, Some(DROPPED)),
            ("fn go(s: &mut Session, id: &str, p: Value) -> Option<Value> {\n    Some(s.execute(id, &p).ok()?)\n}\n", &expecting, None),
            (
                "fn go(s: &mut Session, id: &str, p: Value) -> Option<Value> {\n    let _ = s.execute(id, &p);\n    None\n}\n",
                &expecting,
                Some(DROPPED),
            ),
            ("fn go(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).unwrap_err();\n}\n", call, None),
            ("fn go(s: &mut Session, id: &str, p: Value) {\n    s.execute(id, &p).ok();\n}\n", &known, None),
        ] {
            let found = hits_beside("crates/x/src/tests.rs", src, support);
            let shown: Vec<(usize, &str)> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
            assert_eq!(shown, note.map(|note| (4, note)).into_iter().collect::<Vec<_>>(), "{support}{src}");
        }
        let two = "fn go(s: &mut Session, id: &str, p: Value) {\n    s.execute(\"document.close\", &p).unwrap();\n    s.execute(\"document.open\", &p).unwrap();\n}\n";
        assert_eq!(hits_beside("crates/x/src/tests.rs", call, two).len(), 2, "two ids of one call");
    }

    #[test]
    fn a_known_id_a_refusal_and_a_result_that_is_read_are_not_reported() {
        for body in [
            "s.execute(\"file.close\", &json!({})).unwrap();",
            "s.execute(\"select.all\", &json!({})).ok();",
            "s.execute(\"file.open\", &json!({\"any\": 1})).unwrap();",
            "assert!(s.execute(\"document.close\", &json!({})).is_err());",
            "let e = s.execute(\"document.close\", &json!({})).unwrap_err();",
            "assert!(matches!(s.execute(\"document.close\", &json!({})), Err(EngineError::UnknownCommand(_))));",
            "let r = s.execute(\"document.close\", &json!({})).ok();\nassert!(r.is_none());",
            "assert_eq!(s.execute(\"document.close\", &json!({})).ok(), None);",
            "let _ = shown(s.execute(\"document.close\", &json!({})));",
            "assert!(no_panic(s.execute(\"document.close\", &json!({}))).is_err());",
            "let drop = |r: Result<Value, EngineError>| assert!(r.is_err());\ndrop(s.execute(\"document.close\", &json!({})));",
            "let _ = s.execute(\"document.close\", &json!({})).unwrap_err();",
            "let refused = |s: &mut Session, id: &str| s.execute(id, &json!({})).unwrap_err();\nrefused(&mut s, \"document.close\");",
            "s.execute(\"plugin.test.grow\", &json!({})).unwrap();",
            "s.execute(\"INSERT INTO t VALUES (1.5)\", &json!({})).unwrap();",
            "s.execute(&format!(\"document.{name}\"), &json!({})).unwrap();",
            "s.replay(\"document.close\", &json!({})).unwrap();",
            "app.run(\"document.close\", json!({})).unwrap();",
        ] {
            assert_eq!(notes(body), [""; 0], "{body}");
        }
        assert_eq!(notes("s.execute(\"plugin.rnu\", &json!({})).unwrap();").len(), 1, "a plug-in's command is `plugin.<plugin>.<command>`");
        let given = "fn run(s: &mut Session, mut id: &str, all: bool) {\n    match all {\n        true => id = \"select.all\",\n        false => {}\n    }\n    s.execute(id, &json!({})).unwrap();\n}\n#[test]\nfn t() {\n    run(&mut s, \"document.close\", true);\n}\n";
        assert_eq!(hits(given).len(), 0, "a `match` arm gives the parameter another id");
        assert_eq!(hits(&given.replace("true => id = \"select.all\",", "true => {}")).len(), 1, "the id that the call gives");
        let shadowed =
            given.replace("match all {", "match Some(\"other\") {").replace("true => id", "Some(mut id) => id").replace("false =>", "None =>");
        assert_eq!(hits(&shadowed).len(), 1, "the arm gives its own local another id");
        let shipped = "pub fn close(s: &mut Session) {\n    s.execute(\"document.close\", &json!({})).unwrap();\n}\n";
        assert_eq!(hits(shipped).len(), 1, "a helper in a test file");
        assert_eq!(hits_in("crates/x/src/close.rs", shipped).len(), 0, "code that ships");
        assert!(is_id("a.b.c1") && !is_id("a") && !is_id("a.") && !is_id("a..b") && !is_id("a.b c"));
    }

    #[test]
    fn a_run_of_the_app_can_name_a_command_of_the_engine_or_of_the_app() {
        assert_eq!(app_notes("app.run(\"document.close\", json!({})).unwrap();"), [UNKNOWN]);
        assert_eq!(app_notes("let _ = panel.app().run(\"document.close\", Value::Null);"), [DROPPED]);
        assert_eq!(app_notes("app.run(\"window.last\", json!({})).unwrap();").len(), 1, "only a comment names it");
        assert_eq!(app_notes("app.run(\"window.cycle\", json!({})).unwrap();").len(), 1, "only a text names it");
        assert_eq!(app_notes("let id = \"document.close\";\napp.run(id, json!({})).unwrap();"), [UNKNOWN]);
        assert_eq!(app_notes("let close = |app: &mut App| app.run(\"document.close\", json!({}));\nclose(&mut app).ok();"), [DROPPED]);
        assert_eq!(app_notes("app.run(\"ui.sampleColour\", json!({})).unwrap();").len(), 1, "not the id of a panel's row");
        assert_eq!(app_notes("app.run(\"ui.quickActions.ad\", json!({})).ok();").len(), 1, "a panel whose ids the list has");
        assert_eq!(app_notes("app.run /* set up */ (\"document.close\", json!({})).unwrap();"), [UNKNOWN]);
        let through = "let run = |app: &mut App, id: &str, p: Value| app.run(id, p).unwrap();\nrun(&mut app, \"document.close\", json!({}));";
        assert_eq!(app_notes(through), [UNKNOWN]);
        assert_eq!(app_notes(&through.replace("document.close", "window.next")), [""; 0]);
        assert_eq!(app_notes("app.session.execute(\"window.next\", &json!({})).unwrap();").len(), 1, "the session does not run the app's commands");
        for body in [
            "app.run(\"file.close\", json!({})).unwrap();",
            "app.run(\"window.next\", json!({})).unwrap();",
            "app.run(\"window.panel.minimize\", json!({})).unwrap();",
            "app.run(\"ui.swatches.menu\", json!({})).unwrap();",
            "app.run(\"plugin.test.grow\", json!({})).unwrap();",
            "assert!(app.run(\"document.close\", json!({})).is_err());",
            "ctx.run(input, |ctx| show(ctx));",
            "js.run(\"document.close\").unwrap();",
        ] {
            assert_eq!(app_notes(body), [""; 0], "{body}");
        }
    }

    #[test]
    fn an_unknown_id_with_its_parameters_in_code_of_the_app_that_ships_is_reported() {
        let shipped = |code: &str| format!("fn go(app: &mut App, event: Event) -> Result<(), String> {{\n{code}\n}}\n");
        let notes_in = |path: &str, src: &str| hits_in(path, src).into_iter().map(|hit| hit.note).collect::<Vec<_>>();
        let notes = |code: &str| notes_in("crates/ui-egui/src/dialogs/x.rs", &shipped(code));
        let chosen = "let (command, params) = match event {\n    Event::Shut => (\"file.shut\", json!({\"force\": true})),\n    _ => return Ok(()),\n};\napp.run(command, params).map(|_| ())";
        for code in [
            chosen,
            "app.run(\"file.shut\", json!({}))?;",
            "if let Err(e) = app.run(\"file.shut\", json!({})) {\n    app.status(e);\n}",
            "let step = (\n    \"file.shut\",\n    // No parameters.\n    json!({}),\n);",
            "app.session.execute(\"file.shut\", &json!({}))?;",
            "app.run(\"file.shut\", serde_json::json!({}))?;",
            "app.session.execute(\n    \"file.shut\",\n    &serde_json::json!({}),\n)?;",
        ] {
            assert_eq!(notes(code), ["no command has the id `file.shut`"], "{code}");
        }
        assert_eq!(notes("app.run(\"window.panel.hide\", json!({}))?;").len(), 1, "the family of a command of the app");
        assert_eq!(hits_in("crates/ui-dialogs/src/x.rs", &shipped(chosen)).iter().map(|hit| hit.line).collect::<Vec<_>>(), [3]);
        for code in [
            "app.run(\"file.close\", json!({}))?;",
            "app.run(\"window.next\", json!({}))?;",
            "app.run(\"window.panel.minimize\", json!({}))?;",
            "app.session.execute(\"file.close\", &json!({}))?;",
            "app.run(\"file.close\", serde_json::json!({}))?;",
            "row(\"ui.swatches.menu\", json!({}));",
            "app.run(id, json!({}))?;",
            "let field = (\"name\", json!(name));",
            "settings.insert(\"security.openPassword\", json!(password));",
            "let fields = [(\"window.panel.dock.side\", json!(side)), (\"fileName.text\", json!(name))];",
            "host.set_json_field(ctx, id, \"file.shut\", json!(true))?;",
            "let text = (\"file.shut\", label);",
            "let text = \"(\\\"file.shut\\\", json!({}))\"; // (\"file.shut\", json!({}))",
            "// test-lint: allow unknown-command the id is made up\napp.run(\"file.shut\", json!({}))?;",
        ] {
            assert_eq!(notes(code), [""; 0], "{code}");
        }
        let refused = in_test("assert!(app.run(\"file.shut\", json!({})).is_err());");
        assert_eq!(notes(&format!("}}\n#[cfg(test)]\nmod tests {{\n{refused}")), [""; 0], "a test that expects the refusal");
        assert_eq!(notes_in("crates/mcp/src/x.rs", &shipped(chosen)), [""; 0], "another crate's ids are not commands of the app");
    }

    #[test]
    fn app_runs_in_ui_dialogs_are_checked() {
        let path = "crates/ui-dialogs/src/variables.rs";
        let body = in_test(r#"app.run("document.close", json!({})).unwrap();"#);
        assert_eq!(hits_in(path, &body).into_iter().map(|hit| hit.note).collect::<Vec<_>>(), [UNKNOWN]);
        let body = in_test(r#"app.run("document.close", json!({})).ok();"#);
        assert_eq!(hits_in(path, &body).into_iter().map(|hit| hit.note).collect::<Vec<_>>(), [DROPPED]);
    }

    #[test]
    fn the_hit_is_at_the_id_and_a_change_of_a_call_on_the_way_counts() {
        let src = "fn run(s: &mut Session, id: &str) {\n    s.execute(id, &made())\n        .unwrap();\n}\n#[test]\nfn t() {\n    run(\n        &mut s,\n        \"document.close\",\n    );\n}\n#[test]\nfn u() {\n    run(&mut s, \"file.close\");\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(9, "t")]);
        let touched: Vec<usize> = (1..=15).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [2, 3, 7, 8, 9], "the run in the function, and the call up to the id");
        let fixed = "fn close(s: &mut Session, p: Value) {\n    s.execute(\"document.close\", &p).unwrap();\n}\n#[test]\nfn t() {\n    close(&mut s, json!({}));\n    close(&mut s, json!({\"a\": 1}));\n}\n";
        assert_eq!(hits(fixed).iter().map(|h| h.line).collect::<Vec<_>>(), [2], "one id, one hit");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unknown-command") && failed.contains(UNKNOWN), "{failed}");
        let allowed =
            src.replace("        \"document.close\"", "        // test-lint: allow unknown-command the id is made up\n        \"document.close\"");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
