//! The `unchecked-row` rule: a dialog row that the app draws itself and that keeps any value set from outside.
//!
//! `ui.dialog.set` sets the fields of a dialog. The dialog framework checks a number, a menu or a check box against its
//! range and its choices. It cannot check a `Param::custom` row, so it stores the value as it came. A wrong value then
//! fails when OK runs, or is replaced by another one without a word. `Param::on_set` gives such a row its check.
//!
//! In code of the desktop app that ships, the rule reports a `Param::custom` row without `.on_set(…)` that
//!
//! - has `.companions(…)`, the fields besides its own key that can be set, or
//! - draws one of [`CHOICES`], in its closure or in a function of the file that the closure calls.
//!
//! A row takes its `.on_set(…)` from its own chain, from a later one on the local that holds it, or from every call of
//! the function that returns it, without the calls in tests. A local that takes the row over, as in
//! `let row = row.full_width();`, holds it too.

use std::cell::OnceCell;

use super::command_params::after;
use super::flow::{Callable, Source, Span, arguments, binding, callables, called, calls_of, holder, path_start, plain_let, receiver, value_of};
use super::loops::shipped;
use super::unknown_command::{in_app, statement};
use super::{File, Hit, Rule, calls_at, contains, is_assignment, is_ident, name_byte, skip_ws};

/// The controls that offer a list of values: a type with a `new`, or a function.
const CHOICES: &[&str] = &["Select", "Segmented", "id_select"];

/// The methods that give a copy of a row, which leaves the row itself without what the copy gets.
const COPIES: &[&str] = &["clone", "to_owned"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !in_app(file.path) || !contains(&file.m, b"custom") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let functions = OnceCell::new();
    let mut hits = vec![];
    for at in custom_rows(m) {
        let all = functions.get_or_init(|| callables(&file.m));
        let chain = chained(m, at);
        let given = |name: &str| chain.iter().any(|method| method == name);
        let why = if given("companions") {
            "has fields that `ui.dialog.set` sets"
        } else if let Some(control) = drawn(file, all, m, at).into_iter().find_map(|span| choice_in(m, span)) {
            control
        } else {
            continue;
        };
        if given("on_set") || checked_later(m, all, at) || checked_by_callers(file, all, m, at) {
            continue;
        }
        let mut hit = file.hit(at, Rule::UncheckedRow, "", format!("this row {why} and keeps any value"));
        hit.first = file.lines.of(statement(m, at));
        hit.last = after(m, at).map_or(hit.line, |end| file.lines.of(end));
        hits.push(hit);
    }
    hits
}

/// Where the name `custom` of each `Param::custom(…)` starts.
pub(super) fn custom_rows(m: &[u8]) -> Vec<usize> {
    let custom = |(at, name, method): (usize, String, bool)| (!method && name == "custom" && m[..at].ends_with(b"Param::")).then_some(at);
    calls_at(m, 0, m.len()).into_iter().filter_map(custom).collect()
}

/// The names of the methods called one after another on the call at `at`: `companions` and `on_set` in
/// `Param::custom(…).companions(…).on_set(…)`.
fn chained(m: &[u8], at: usize) -> Vec<String> {
    methods_from(m, after(m, at))
}

/// The names of the methods called one after another from `next`, where the code after a value starts.
fn methods_from(m: &[u8], mut next: Option<usize>) -> Vec<String> {
    let mut names = vec![];
    while let Some(dot) = next.filter(|&dot| m.get(dot) == Some(&b'.')) {
        let name = skip_ws(m, dot + 1);
        next = after(m, name);
        if next.is_some() {
            let length = m[name..].iter().take_while(|&&c| is_ident(c)).count();
            names.push(String::from_utf8_lossy(&m[name..name + length]).into_owned());
        }
    }
    names
}

/// The code that draws the row at `at`: its arguments, and the body of each function of the file that they call or name.
pub(super) fn drawn(file: &File, all: &[Callable], m: &[u8], at: usize) -> Vec<Span> {
    let own: Vec<Span> = arguments(m, at);
    let calls = own.iter().flat_map(|&(from, to)| calls_at(m, from, to)).filter(|(.., method)| !method);
    let calls = calls.map(|(at, name, _)| (at, name));
    let named = own.iter().filter_map(|&span| function_name(m, span));
    let bodies = calls.chain(named).flat_map(|(at, name)| called(file, all, &name, at)).map(|callee| all[callee].body);
    let bodies: Vec<Span> = bodies.collect();
    own.into_iter().chain(bodies).collect()
}

/// The last name of an argument that is only a path, as `rows::draw`, and where that name starts.
fn function_name(m: &[u8], (from, to): Span) -> Option<(usize, String)> {
    let from = skip_ws(m, from);
    let path = m.get(from..to)?.trim_ascii_end();
    let last = path.iter().rposition(|&c| !is_ident(c)).map_or(0, |at| at + 1);
    (last < path.len() && path_start(m, from + last) == from).then(|| (from + last, String::from_utf8_lossy(&path[last..]).into_owned()))
}

/// What the code in `span` shows of [`CHOICES`].
fn choice_in(m: &[u8], (from, to): Span) -> Option<&'static str> {
    let found = calls_at(m, from, to).into_iter().any(|(at, name, method)| {
        let path = &m[path_start(m, at)..at];
        !method && (CHOICES.contains(&name.as_str()) || name == "new" && CHOICES.iter().any(|kind| path.ends_with(format!("{kind}::").as_bytes())))
    });
    found.then_some("offers a list of values")
}

/// Whether the local that holds the row at `at` gets an `.on_set(…)` in the function around it.
fn checked_later(m: &[u8], all: &[Callable], at: usize) -> bool {
    let start = statement(m, at);
    if !m[start..].starts_with(b"let ") || plain_let(m, start).is_none() {
        return false;
    }
    let end = holder(all, at).map_or(m.len(), |own| all[own].body.1);
    calls_at(m, at, end).into_iter().any(|(set, method, _)| method == "on_set" && holds_row(m, all, receiver(m, set).0, start))
}

/// Whether the local named at `at` holds the row that the `let` at `row` binds: that local itself, or a later one that
/// takes the row over and is no copy of it. A local that got another value before does not hold the row.
fn holds_row(m: &[u8], all: &[Callable], mut at: usize, row: usize) -> bool {
    let name_end = |at: usize| at + m[at..].iter().take_while(|&&c| name_byte(c)).count();
    loop {
        let end = name_end(at);
        // The methods up to the check, or all of them in the value of a later local.
        let methods = methods_from(m, Some(skip_ws(m, end)));
        if methods.iter().take_while(|method| *method != "on_set").any(|method| COPIES.contains(&method.as_str())) {
            return false;
        }
        // In `row = row.on_set(…);` the second `row` still has the value from before the statement.
        let start = statement(m, at);
        let target = name_end(start);
        let assigns = m[start..target] == m[at..end] && is_assignment(m, skip_ws(m, target));
        match binding(m, all, &String::from_utf8_lossy(&m[at..end]), if assigns { start } else { at }) {
            Some((own, Some(Source::Let(_)))) if own == row => return true,
            Some((_, Some(Source::Let((from, _))))) if from < at => at = from,
            _ => return false,
        }
    }
}

/// Whether the row at `at` is the value of a function of the file whose every call in the code that ships adds an
/// `.on_set(…)`. `m` has spaces for the other code.
fn checked_by_callers(file: &File, all: &[Callable], m: &[u8], at: usize) -> bool {
    let Some(own) = holder(all, at) else { return false };
    // Only space stands between the start of the function's value and the row.
    let row = path_start(m, at);
    if value_of(m, &all[own]).is_none_or(|(from, _)| m.get(from..row).is_none_or(|before| !before.trim_ascii().is_empty())) {
        return false;
    }
    let mut calls = calls_of(file, all, own);
    calls.retain(|&(call, _)| m[call] != b' ');
    !calls.is_empty() && calls.into_iter().all(|(call, _)| chained(m, call).iter().any(|method| method == "on_set"))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file};

    const DIALOG: &str = "crates/ui-dialogs/src/duotone.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unchecked-row").collect()
    }

    fn in_params(body: &str) -> usize {
        hits_in(DIALOG, &format!("fn params() -> Vec<Param> {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_row_whose_fields_take_any_value_is_reported() {
        for body in [
            "vec![Param::custom(\"tones\", \"\", |ui, f, _| tones(ui, f)).companions([\"a\", \"b\"])]",
            "vec![Param::custom(\"tones\", \"\", draw).full_width().companions(KEYS).visible_when(\"on\", true)]",
            "vec![Param::custom(\"preset\", tl!(\"Preset\"), |ui, f, _| Select::new(\"\", Bind::given(1), &all).show(ui).response)]",
            "rows.push(Param::custom(\"side\", \"\", |ui, f, _| {\n    craft::ui::choice::Segmented::new(\"\", bind).show(ui)\n}));\nrows",
            "vec![Param::custom(\"style\", \"\", |ui, f, _| id_select(ui, f, \"style\", STYLES))]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nvec![row, other.on_set(set)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet first = row;\nlet row = made(\"b\");\nvec![first, row.on_set(set)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet other = row.clone();\nvec![row, other.on_set(set)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet other = row.to_owned();\nvec![row, other.on_set(set)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nvec![row.clone().on_set(set), row]",
            "let mut row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet first = row;\nrow = made(\"b\");\nlet other = row;\nvec![first, other.on_set(set)]",
        ] {
            assert_eq!(in_params(body), 1, "{body}");
        }
    }

    #[test]
    fn a_list_that_a_function_of_the_file_shows_is_reported() {
        let src = "fn params() -> Vec<Param> {\n    vec![Param::custom(\"preset\", \"\", |ui, f, _| menu(ui, f))]\n}\nfn menu(ui: &mut Ui, f: &mut DialogFields) -> Response {\n    Select::new(\"\", bind, &all).show(ui).response\n}\n";
        assert_eq!(hits_in(DIALOG, src).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
        let given = src.replace("|ui, f, _| menu(ui, f)", "menu");
        assert_ne!(src, given);
        assert_eq!(hits_in(DIALOG, &given).iter().map(|h| h.line).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_checked_row_and_a_row_without_other_fields_are_not_reported() {
        for body in [
            "vec![Param::custom(\"tones\", \"\", draw).companions(KEYS).on_set(set_tones)]",
            "vec![Param::custom(\"tones\", \"\", draw).on_set(set_tones).companions(KEYS)]",
            "vec![Param::custom(\"preset\", \"\", |ui, f, _| Select::new(\"\", bind, &all).show(ui).response).on_set(set_preset)]",
            "vec![Param::custom(\"preview\", \"\", |ui, f, _| Picture::new(\"\").show(ui))]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nvec![row.on_set(set_tones)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet row = row.full_width();\nvec![row.on_set(set_tones)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet row = row.visible_when(\"mode\", mode.clone());\nvec![row.on_set(set_tones)]",
            "let rangée = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nvec![rangée.on_set(set_tones)]",
            "let row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nlet first = row;\nvec![first.on_set(set_tones)]",
            "let mut row = Param::custom(\"tones\", \"\", draw).companions(KEYS);\nrow = row.on_set(set_tones);\nvec![row]",
            "vec![Row::custom(\"tones\", \"\", draw).companions(KEYS)]",
        ] {
            assert_eq!(in_params(body), 0, "{body}");
        }
    }

    #[test]
    fn a_row_that_every_caller_checks_is_not_reported() {
        let row = "fn tones(key: &str) -> Param {\n    Param::custom(key, \"\", draw).companions(KEYS)\n}\n";
        let both = "fn params() -> Vec<Param> {\n    vec![tones(\"a\").on_set(set_a), tones(\"b\").full_width().on_set(set_b)]\n}\n";
        assert!(hits_in(DIALOG, &format!("{row}{both}")).is_empty());
        let one = both.replace(".full_width().on_set(set_b)", "");
        assert_ne!(one, both);
        assert_eq!(hits_in(DIALOG, &format!("{row}{one}")).len(), 1);
        assert_eq!(hits_in(DIALOG, row).len(), 1, "a row that another file uses");
        let test = "#[cfg(test)]\nfn raw() -> Param {\n    tones(\"c\")\n}\n";
        assert!(hits_in(DIALOG, &format!("{row}{both}{test}")).is_empty(), "a test takes the row without a check");
        let checked_in_test = test.replace("tones(\"c\")", "tones(\"c\").on_set(set_c)");
        assert_ne!(test, checked_in_test);
        assert_eq!(hits_in(DIALOG, &format!("{row}{checked_in_test}")).len(), 1, "only a test checks the row");
    }

    #[test]
    fn only_the_desktop_app_is_read_and_an_allow_takes_a_reason() {
        let src = "fn params() -> Vec<Param> {\n    vec![Param::custom(\"tones\", \"\", draw).companions(KEYS)]\n}\n";
        assert!(hits_in("crates/engine/src/cmd/tones.rs", src).is_empty());
        assert!(hits_in("crates/ui-dialogs/src/duotone/tests.rs", src).is_empty());
        let failed = finish(&hits_in(DIALOG, src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("unchecked-row") && failed.contains(".on_set("), "{failed}");
        let allowed = src.replace("    vec!", "    // test-lint: allow unchecked-row OK refuses a wrong list\n    vec!");
        assert_ne!(src, allowed);
        assert!(hits_in(DIALOG, &allowed).is_empty());
    }
}
