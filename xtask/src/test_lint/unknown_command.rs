//! The `unknown-command` rule: a test that runs a command by an id that no command has.
//!
//! `s.execute("document.close", &json!({})).unwrap()` fails, because the engine has `file.close`. With
//! `.ok();` or `let _ =` the test passes and goes on without the step it is about.
//!
//! The rule reads the runs that [`super::command_params`] finds in test code, whose failure fails the
//! test, also through the functions of the file. To these it adds the ones whose error the code drops
//! ([`drops_error`]). The id has to be one that the engine declares ([`super::command_specs::ids`]). It
//! reports an id that a literal holds, or a local with one, and that has the form of a command's id.
//!
//! In the desktop app's tests it also reads `app.run("file.save", …)`. That id can be one of the
//! engine's or of the app's. The app's are the ones in `crates/mcp/src/ui_catalog.rs`, which
//! `cargo xtask ui-commands` writes from the app's table, and the ones of the panels' commands in
//! `crates/ui-egui/src/menus/panel_commands.rs`. Of the commands for the user libraries and the saved
//! perspective grid presets, such as `window.userBrushLibrary1`, these files have the first ones, and the rule
//! accepts the higher numbers too.
//!
//! It does not report a run that the test expects to be refused, or one whose result it reads. It leaves
//! out the ids of the plug-ins that tests install (`plugin.<plugin>.<command>`).

use std::collections::HashSet;

use super::command_params::after;
use super::flow::{Callable, Span, path_start, receiver, std_drop};
use super::removed_message::literals;
use super::{
    File, command_specs, contains, dropped_frame, enclosing_open, find, is_ident, mask, matching, skip_ws, split_args, statement_end, words,
};
use crate::ui_commands::{MIRROR, PANELS};

/// The code of the app's control channel. The patterns of its `match method` expressions name the methods.
const CONTROL: &str = "crates/ui-egui/src/control.rs";

/// Whether the file names the app's commands or the methods of its control channel.
pub(super) fn names_app_ids(path: &str) -> bool {
    [MIRROR, PANELS, CONTROL].contains(&path)
}

/// A row of a table of the app's commands.
pub(super) struct Row {
    /// Where the whole row is in the file, without the space around it.
    pub(super) span: Span,
    /// Where the id starts, which can be on a line below the start of the tuple. The start of a row that is no tuple.
    pub(super) id_at: usize,
    /// What each field of its tuple gives, the id first; `None` for a field that [`command_specs::text_of`] cannot
    /// read. Empty for a row that is no tuple.
    pub(super) fields: Vec<Option<String>>,
}

/// The rows of the table of the app's commands in the file `path` with the text `src`, whose masked text is `m`; `None` when
/// the file has no such table or it cannot be read.
pub(super) fn rows(path: &str, src: &str, m: &[u8]) -> Option<Vec<Row>> {
    let name: &[u8] = match path {
        MIRROR => b"UI_COMMANDS",
        PANELS => b"PANEL_COMMANDS",
        _ => return None,
    };
    let colon = words(m, b"const", 0, m.len()).into_iter().find_map(|at| {
        let start = skip_ws(m, at + b"const".len());
        let rest = m[start..].strip_prefix(name)?;
        let colon = skip_ws(m, m.len() - rest.len());
        (m.get(colon) == Some(&b':')).then_some(colon)
    })?;
    let eq = find(&m[..statement_end(m, colon + 1)], b"=", colon + 1)?;
    let borrow = skip_ws(m, eq + 1);
    let open = skip_ws(m, borrow + 1);
    if m.get(borrow) != Some(&b'&') || m.get(open) != Some(&b'[') {
        return None;
    }
    let close = matching(m, open)?;
    let consts = command_specs::constants(src, m);
    let row = |(from, to): Span| {
        let from = to - m[from..to].trim_ascii_start().len();
        let to = from + m[from..to].trim_ascii_end().len();
        let tuple = m[from..to].starts_with(b"(") && matching(m, from) == Some(to - 1);
        let inside = if tuple { split_args(m, from + 1, to - 1) } else { vec![] };
        let id_at = inside.first().map_or(from, |id| skip_ws(m, id.0));
        let fields = inside.into_iter().map(|field| command_specs::text_of(src, m, field, &consts, 0)).collect();
        Row { span: (from, to), id_at, fields }
    };
    Some(split_args(m, open + 1, close).into_iter().map(row).collect())
}

/// The literals that are patterns of a `match method { … }` in `src`: the ones of its own arms before a `=>`, a `|` or a
/// guard. A literal in a guard is none.
fn patterns(src: &str, m: &[u8]) -> HashSet<String> {
    let dispatches: Vec<usize> = words(m, b"match", 0, m.len())
        .into_iter()
        .filter_map(|at| {
            let start = skip_ws(m, at + b"match".len());
            let rest = m[start..].strip_prefix(b"method")?;
            let open = skip_ws(m, m.len() - rest.len());
            (m.get(open) == Some(&b'{')).then_some(open)
        })
        .collect();
    let is_pattern = |open: usize, close: usize| {
        let next = &m[skip_ws(m, close + 1).min(m.len())..];
        let arm = next.starts_with(b"=>") || next.starts_with(b"if ") || next.starts_with(b"|") && !next.starts_with(b"||");
        // A pattern comes after the brace of the `match`, another arm, an attribute, a `|` or the `@` of a binding.
        let before = m[..open].trim_ascii_end();
        let begins = matches!(before.last(), Some(b'{' | b'}' | b',' | b']' | b'@')) || before.ends_with(b"|") && !before.ends_with(b"||");
        arm && begins && enclosing_open(m, open).is_some_and(|at| dispatches.contains(&at))
    };
    literals(src, m).into_iter().filter(|&(open, close, _)| is_pattern(open, close)).map(|(.., text)| text).collect()
}

/// The ids that a run can name.
#[derive(Default)]
pub(super) struct Ids {
    engine: HashSet<String>,
    /// The ids of the app's commands. Empty when their lists were not read.
    app: HashSet<String>,
    /// The files of the app's command tables that gave ids.
    app_tables: HashSet<&'static str>,
    /// The methods of the app's control channel, whose names have the form of an id.
    methods: HashSet<String>,
}

impl Ids {
    /// The ids that the code of `files` gives.
    pub(super) fn of(files: &[(String, String)]) -> Ids {
        let mut ids = Ids { engine: command_specs::ids(files), ..Ids::default() };
        for (path, src) in files.iter().filter(|(path, _)| names_app_ids(path)) {
            let m = mask(src);
            if path == CONTROL {
                ids.methods = patterns(src, &m);
                continue;
            }
            let Some(table) = [MIRROR, PANELS].into_iter().find(|&table| table == path.as_str()) else { continue };
            let Some(rows) = rows(path, src, &m) else { continue };
            let mut listed = rows.into_iter().filter_map(|row| row.fields.into_iter().next().flatten()).filter(|id| is_id(id)).peekable();
            if listed.peek().is_some() {
                ids.app_tables.insert(table);
                ids.app.extend(listed);
            }
        }
        ids
    }

    /// The ids of the commands of the engine and the app, and the methods of the control channel.
    pub(super) fn all(&self) -> impl Iterator<Item = &str> {
        self.engine.iter().chain(&self.app).chain(&self.methods).map(String::as_str)
    }

    /// The first file of the app's command tables that gave no ids.
    pub(super) fn missing_app_table(&self) -> Option<&'static str> {
        [MIRROR, PANELS].into_iter().find(|table| !self.app_tables.contains(table))
    }

    /// Whether the engine has no command `id`.
    pub(super) fn lacks(&self, id: &str) -> bool {
        !self.engine.is_empty() && is_id(id) && !of_plugin(id) && !self.engine.contains(id)
    }

    /// Whether neither the engine nor the app has a command `id`.
    pub(super) fn app_lacks(&self, id: &str) -> bool {
        let numbered = || first_slot(id).is_some_and(|first| self.app.contains(&first));
        !self.app.is_empty() && self.lacks(id) && !self.app.contains(id) && !numbered()
    }

    /// Whether `id` has the form of a command of the app and no list has it: it is no method of the control channel, and no
    /// listed id is `id` with a number after it.
    pub(super) fn undescribed(&self, id: &str) -> bool {
        let goes_on = |listed: &String| listed.strip_prefix(id).is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit()));
        self.app_lacks(id) && !self.methods.contains(id) && !self.app.iter().any(goes_on)
    }
}

/// What the ids of the commands for the user libraries and the saved perspective grid presets start with. The app runs higher
/// numbers of them than its table lists.
const NUMBERED_PREFIXES: [&str; 5] =
    ["ui.perspectiveUserPreset", "window.userBrushLibrary", "window.userGraphicStyleLibrary", "window.userSwatchLibrary", "window.userSymbolLibrary"];

/// The first command of the user libraries or the saved perspective grid presets that `id` is one of, such as
/// `window.userBrushLibrary1` for `window.userBrushLibrary11`. The app takes no number with a leading zero and none that a
/// `usize` cannot hold.
fn first_slot(id: &str) -> Option<String> {
    let name = id.trim_end_matches(|c: char| c.is_ascii_digit());
    let number = &id[name.len()..];
    let numbered = NUMBERED_PREFIXES.iter().any(|&prefix| id.starts_with(prefix));
    let is_slot = numbered && !number.starts_with('0') && number.parse::<usize>().is_ok();
    is_slot.then(|| format!("{name}1"))
}

/// Whether the file is in a desktop app crate where `app.run(…)` runs a command.
pub(super) fn in_app(path: &str) -> bool {
    path.starts_with("crates/ui-egui/") || path.starts_with("crates/ui-dialogs/")
}

/// Whether the file can have an `app.run(…)`.
pub(super) fn concerns(path: &str, src: &[u8]) -> bool {
    in_app(path) && contains(src, b"run")
}

/// Whether the id has the form of an installed plug-in's command, `plugin.<plugin>.<command>`.
fn of_plugin(id: &str) -> bool {
    id.strip_prefix("plugin.").is_some_and(|rest| rest.contains('.'))
}

/// Whether the text has the form of a command's id: names with a `.` between them.
pub(super) fn is_id(text: &str) -> bool {
    text.contains('.') && text.split('.').all(|part| !part.is_empty() && part.bytes().all(is_ident))
}

pub(super) fn note(id: &str, drops: bool) -> String {
    if drops { format!("no command has the id `{id}`, and the refusal is dropped") } else { format!("no command has the id `{id}`") }
}

/// Whether the statement of the call at `at` drops an error of it: `let _ = call;`, `_ = call;`,
/// `drop(call);`, and each with an `.ok()` or an `.unwrap_or_default()` after the call, or `call.ok();`
/// and `call.unwrap_or_default();` alone.
pub(super) fn drops_error(file: &File, all: &[Callable], at: usize) -> bool {
    let m = &file.m;
    let Some(mut next) = after(m, at) else { return false };
    let name = skip_ws(m, next + 1);
    let word = m[name.min(m.len())..].split(|&c| !is_ident(c)).next();
    let ok = m.get(next) == Some(&b'.') && matches!(word, Some(b"ok" | b"unwrap_or_default"));
    if ok {
        let Some(end) = after(m, name) else { return false };
        next = end;
    }
    if m.get(next) == Some(&b',') && m.get(skip_ws(m, next + 1)) == Some(&b')') {
        next = skip_ws(m, next + 1);
    }
    let before = m[..receiver(m, at).0].trim_ascii_end();
    // A `]` ends an attribute of the statement.
    let starts = |code: &[u8]| matches!(code.trim_ascii_end().last(), Some(b';' | b'{' | b'}' | b']'));
    let unnamed = |code: &[u8]| code.strip_suffix(b"=").and_then(|code| code.trim_ascii_end().strip_suffix(b"_")).is_some_and(starts);
    match m.get(next) {
        Some(b';') => ok && starts(before) || unnamed(before) || !before.ends_with(b"(") && dropped_frame::thrown_away(before).is_some(),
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
    use super::{Ids, MIRROR, PANELS, is_id, mask, patterns, rows};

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
const EXAMPLES: &[(&str, &str, &str, &str)] = &[("window.example", "Example", "", "{}")];
/// Commands such as `window.last`.
pub const UI_COMMANDS: &[(&str, &str, &str, &str)] = &[
    ("window.next", "Next", "", "{} the next window; the same as window.cycle {back: false}. Off with one window"),
    ("window.userBrushLibrary1", "Library 1", "", "{}"),
    ("file.openRecent1", "Recent File 1", "", "{}"),
];
"#;

    /// The list of the commands of the app's panels.
    const PANEL_TABLE: &str = r#"
const EXAMPLES: &[(&str, &str)] = &[("ui.swatches.example", "{}")];
const MENU: &str = "ui.swatches.menu";
const PANEL_COMMANDS: &[(&str, &str)] = /* schema */ &[
    ("window.panel.minimize", "{panel, minimized?: bool}"),
    (MENU, concat!("{popup?: bool}", " of a pop-up")),
    (
        // A rule of the wheel.
        "wheel.rule.triad",
        "{}",
    ),
];

fn first() -> Option<&str> {
    params("ui.swatches.first")
}
"#;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        hits_beside(path, src, "")
    }

    /// The hits in a file that can include `tests/support.rs`, which holds `support`.
    fn hits_beside(path: &str, src: &str, support: &str) -> Vec<Hit> {
        let own = |(path, src): (&str, &str)| (path.to_owned(), src.to_owned());
        let declaring = [("crates/engine/src/cmd/file.rs", COMMANDS), (MIRROR, CATALOG), (PANELS, PANEL_TABLE)].map(own);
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

    /// Each pattern of an arm is a method of the control channel: alone, beside others, with a guard, a binding or an
    /// attribute, and after a block. A literal that a guard compares with is none, wherever it stands in the guard.
    #[test]
    fn a_literal_in_a_guard_is_no_pattern_of_the_control_channel() {
        let src = r#"
fn dispatch(method: &str) -> Reply {
    match method {
        "ui.first" | "ui.second" => point(),
        "ui.guarded" if mode == "ui.compared" => text(),
        "ui.negated" if on() && mode != "ui.refused" => { text() }
        // Runs a menu.
        "ui.afterBlock" if "ui.before" == mode || mode == "ui.last" => text(),
        bound @ "ui.bound" => named(bound),
        #[cfg(feature = "x")]
        "ui.withAttribute" => text(),
        _ => run(),
    }
}
"#;
        let mut found: Vec<String> = patterns(src, &mask(src)).into_iter().collect();
        found.sort_unstable();
        assert_eq!(found, ["ui.afterBlock", "ui.bound", "ui.first", "ui.guarded", "ui.negated", "ui.second", "ui.withAttribute"]);
    }

    #[test]
    fn each_app_table_must_give_command_ids() {
        let mut files = vec![(MIRROR.to_owned(), CATALOG.to_owned())];
        assert_eq!(Ids::of(&files).missing_app_table(), Some(PANELS));
        files.push((PANELS.to_owned(), PANEL_TABLE.to_owned()));
        assert_eq!(Ids::of(&files).missing_app_table(), None);

        let empty = "const PANEL_COMMANDS: &[(&str, &str)] = &[];";
        assert_eq!(rows(PANELS, empty, &mask(empty)).unwrap().len(), 0);
        let unreadable = "const PANEL_COMMANDS: &[(&str, &str)] = make_table();";
        assert!(rows(PANELS, unreadable, &mask(unreadable)).is_none());
    }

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
    fn an_id_given_to_a_function_of_an_included_file_is_reported() {
        let call = "include!(\"tests/support.rs\");\n#[test]\nfn t() {\n    go(&mut s, \"document.close\", json!({}));\n}\n";
        let known = call.replace("document.close", "file.close");
        let one = call.replace(", json!({})", "");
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
    fn only_the_named_tables_declare_app_command_ids() {
        assert_eq!(app_notes("app.run(\"window.next\", json!({})).unwrap();\napp.run(\"ui.swatches.menu\", json!({})).unwrap();"), [""; 0]);
        assert_eq!(
            app_notes("app.run(\"window.example\", json!({})).ok();\napp.run(\"ui.swatches.example\", json!({})).ok();"),
            [
                "no command has the id `window.example`, and the refusal is dropped",
                "no command has the id `ui.swatches.example`, and the refusal is dropped",
            ]
        );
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
        assert_eq!(app_notes("app.run(\"ui.swatches.men\", json!({})).unwrap();").len(), 1, "a part of a panel's id");
        assert_eq!(app_notes("app.run(\"ui.swatches.first\", json!({})).unwrap();").len(), 1, "only the code after the table names it");
        assert_eq!(app_notes("app.run(\"wheel.rule.traid\", json!({})).ok();").len(), 1, "a misspelled id of a panel");
        assert_eq!(app_notes("app.run(\"window.userBrushLibrary02\", json!({})).unwrap();").len(), 1, "a leading zero");
        assert_eq!(
            app_notes("app.run(\"window.userBrushLibrary99999999999999999999\", json!({})).ok();"),
            ["no command has the id `window.userBrushLibrary99999999999999999999`, and the refusal is dropped"]
        );
        assert_eq!(
            app_notes("app.run(\"file.openRecent31\", json!({})).ok();"),
            ["no command has the id `file.openRecent31`, and the refusal is dropped"]
        );
        assert_eq!(app_notes("app.run(\"window.next2\", json!({})).unwrap();").len(), 1, "a number after an id without one");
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
            "app.run(\"wheel.rule.triad\", json!({})).unwrap();",
            "app.run(\"window.userBrushLibrary12\", json!({})).unwrap();",
            "app.run(\"plugin.test.grow\", json!({})).unwrap();",
            "assert!(app.run(\"document.close\", json!({})).is_err());",
            "ctx.run(input, |ctx| show(ctx));",
            "js.run(\"document.close\").unwrap();",
        ] {
            assert_eq!(app_notes(body), [""; 0], "{body}");
        }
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
