//! The `dropped-range` rule: a number field that changes what the user typed, or cannot read it, without a word.
//!
//! A number field holds a typed value within its range and gives the message for it in `out_of_range`. Text that is no
//! number sets `edit.unparsed`. Code that reads only the events of the field drops both.
//!
//! In code of the desktop app that ships, the rule reports
//!
//! - `NumberField::…(…).show(ui).edit.events`, and the same with the rows of `ParamRows` and their `.events`;
//! - a local that holds the field's output when its events are read, its `out_of_range` is unread, and the whole
//!   local is never passed on;
//! - a `Param::custom` row that shows a `NumberField` and reports its edit with `.gesture(…)`, but calls no
//!   `.unparsed(…)`, which keeps OK from taking the value from before the text.
//!
//! A `Param::custom` row that calls `.unparsed(…)` has none of these hits: it cannot pass the range message on.

use std::cell::OnceCell;

use super::flow::{Callable, Source, Span, binding, binds, callables, holder, path_start, place_end, plain_let, receiver};
use super::loops::shipped;
use super::unchecked_row::{custom_rows, drawn};
use super::unknown_command::{in_app, statement};
use super::{File, Hit, Rule, calls_at, contains, is_assignment, is_ident, matching, skip_ws, words};

/// The controls whose output has an `out_of_range`, with the fields that lead to the events of their edit.
const FIELDS: &[(&str, &[&str])] = &[("NumberField::", &["edit", "events"]), ("ParamRows::", &["events"])];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !in_app(file.path) || !FIELDS.iter().any(|(control, _)| contains(&file.m, control.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let functions = OnceCell::new();
    let all = || functions.get_or_init(|| callables(&file.m)).as_slice();
    let mut hits = vec![];
    // A custom row has no way to pass the message on to its dialog: `.unparsed(…)` is all that it can report.
    let mut reported: Vec<Span> = vec![];
    for at in custom_rows(m) {
        let code = drawn(file, all(), m, at);
        let calls: Vec<(usize, String, bool)> = code.iter().flat_map(|&(from, to)| calls_at(m, from, to)).collect();
        let calls_method = |wanted: &str| calls.iter().any(|(_, name, method)| *method && name == wanted);
        if calls_method("unparsed") {
            reported.extend(code);
            continue;
        }
        let number = calls.iter().any(|(at, ..)| m[path_start(m, *at)..*at].ends_with(b"NumberField::"));
        if number && calls_method("gesture") {
            hits.push(file.hit(at, Rule::DroppedRange, "", "this row edits a number and drops text that does not read as one".into()));
        }
    }
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !(method && name == "show") || reported.iter().any(|&(from, to)| from <= at && at < to) {
            continue;
        }
        let Some((control, events)) = field_of(m, &all, at) else { continue };
        let Some(end) = matching(m, skip_ws(m, at + name.len())).map(|close| close + 1) else { continue };
        if reads(m, end, events) || drops_in_local(m, all(), at, events) {
            let control = control.trim_end_matches(':');
            let note = format!("reads the events of a `{control}` and drops its `out_of_range` message");
            let mut hit = file.hit(at, Rule::DroppedRange, "", note);
            hit.first = file.lines.of(statement(m, at));
            hits.push(hit);
        }
    }
    hits
}

/// The control of [`FIELDS`] that the `show` at `at` shows, itself or in the local that holds it, and the way from its
/// output to its events.
fn field_of<'a>(m: &[u8], all: &dyn Fn() -> &'a [Callable], at: usize) -> Option<&'static (&'static str, &'static [&'static str])> {
    let (from, to) = receiver(m, at);
    let made = |(from, to): Span| {
        let head = m[from..to].split(|&c| c == b'(').next()?;
        FIELDS.iter().find(|(control, _)| contains(head, control.as_bytes()))
    };
    let local = || {
        let word = m[from..to].iter().take_while(|&&c| is_ident(c)).count();
        let name = std::str::from_utf8(&m[from..from + word]).ok().filter(|name| !name.is_empty())?;
        match binding(m, all(), name, from)?.1? {
            Source::Let(value) => made(value),
            Source::Param(..) => None,
        }
    };
    made((from, to)).or_else(local)
}

/// Whether `m` reads the fields `path` one after another from `at`: `.edit.events`.
fn reads(m: &[u8], mut at: usize, path: &[&str]) -> bool {
    path.iter().all(|field| {
        let dot = skip_ws(m, at);
        let name = skip_ws(m, dot + 1);
        at = name + field.len();
        m.get(dot) == Some(&b'.') && m[name..].starts_with(field.as_bytes()) && !m.get(at).is_some_and(|&c| is_ident(c))
    })
}

/// Whether the function reads events from the local holding this `show` output without reading its
/// `out_of_range` or passing the whole output on.
fn drops_in_local(m: &[u8], all: &[Callable], at: usize, events: &[&str]) -> bool {
    let start = statement(m, at);
    let Some((name, value @ (_, end))) = m[start..].starts_with(b"let ").then(|| plain_let(m, start)).flatten() else { return false };
    let Some(own) = holder(all, at) else { return false };
    let (_, close): Span = all[own].body;
    // The value is the output itself, not something read from it.
    if m[at..end].trim_ascii_end().last() != Some(&b')') {
        return false;
    }
    let mut read = false;
    for used in words(m, name.as_bytes(), end, close) {
        let head = m[..used].trim_ascii_end();
        if head.ends_with(b".") && !head.ends_with(b"..") || head.ends_with(b"::") || binds(m, used) {
            continue;
        }
        if !matches!(binding(m, all, &name, used), Some((own, Some(Source::Let(span)))) if own == start && span == value) {
            continue;
        }
        let after = used + name.len();
        if m.get(skip_ws(m, after)) != Some(&b'.') {
            return false;
        }
        if reads(m, after, &["out_of_range"]) && !is_assignment(m, skip_ws(m, place_end(m, after))) {
            return false;
        }
        read |= reads(m, after, events);
    }
    read
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file};

    const PANEL: &str = "crates/ui-egui/src/panels/stroke.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-range").collect()
    }

    fn in_panel(body: &str) -> usize {
        hits_in(PANEL, &format!("fn row(ui: &mut Ui, app: &mut App) {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_field_whose_message_is_dropped_is_reported() {
        for body in [
            "let events = NumberField::new(\"Width\", bind).range(0.0..=1.0).show(ui).edit.events;",
            "if let Some(v) = NumberField::length(\"Width\", bind, units)\n    .show(ui)\n    .edit\n    .events\n    .landed()\n{\n    set(app, v);\n}",
            "let out = NumberField::new(\"Width\", bind).show(ui);\nif let Some(v) = out.edit.events.landed() {\n    set(app, v);\n}",
            "let mut out = NumberField::new(\"Width\", bind).show(ui);\nout.out_of_range = None;\nset(app, out.edit.events);",
            "let typed = craft::ui::text::NumberField::new(\"Width\", bind).show(ui);\napply(app, typed.edit.events, typed.stepped);",
            "let out = ParamRows::new(&rows, bind).show(ui);\napply(app, out.events);",
            "let field = NumberField::new(\"Count\", bind).range(1.0..=9.0);\napply(app, field.show(ui).edit.events);",
            "let field = NumberField::new(\"Count\", bind);\nlet out = field.range(1.0..=9.0).show(ui);\napply(app, out.edit.events);",
        ] {
            assert_eq!(in_panel(body), 1, "{body}");
        }
    }

    #[test]
    fn a_field_whose_message_is_shown_or_passed_on_is_not_reported() {
        for body in [
            "let out = NumberField::new(\"Width\", bind).show(ui);\nif let Some(alert) = &out.out_of_range {\n    status(app, alert);\n}\nset(app, out.edit.events);",
            "let out = NumberField::new(\"Width\", bind).show(ui);\nnote(app, &out);\nset(app, out.edit.events);",
            "let out = NumberField::new(\"Width\", bind).show(ui);\nout.edit.response.widget_info(info);",
            "let events = TextField::new(\"Name\", bind).show(ui).edit.events;",
            "let out = TextField::new(\"Name\", bind).show(ui);\nset(app, out.edit.events);",
            "let field = TextField::new(\"Name\", bind);\nset(app, field.show(ui).edit.events);",
        ] {
            assert_eq!(in_panel(body), 0, "{body}");
        }
    }

    #[test]
    fn reading_one_fields_message_does_not_cover_another_field() {
        for second in ["height", "width"] {
            let body = format!(
                "let width = NumberField::new(\"Width\", bind).show(ui);\n\
                 set(app, width.edit.events);\n\
                 let {second} = NumberField::new(\"Height\", bind).show(ui);\n\
                 note(app, &{second}.out_of_range);\n\
                 set(app, {second}.edit.events);"
            );
            assert_eq!(in_panel(&body), 1, "{body}");
        }
    }

    #[test]
    fn a_custom_row_that_drops_unread_text_is_reported() {
        let row = "vec![Param::custom(\"to\", \"\", |ui, f, cx| {\n    let typed = NumberField::new(\"To\", bind).show(ui);\n    note(&typed);\n    cx.gesture(typed.edit.events.gesture());\n    typed.edit.response\n})]";
        assert_eq!(in_panel(row), 1);
        let held = row.replace("    note(", "    cx.unparsed(typed.edit.unparsed);\n    note(");
        assert_ne!(row, held);
        assert_eq!(in_panel(&held), 0);
        // Such a row cannot pass the range message on.
        let events = held.replace("    note(&typed);\n", "");
        assert_ne!(events, held);
        assert_eq!(in_panel(&events), 0);
        let text = row.replace("NumberField", "TextField");
        assert_eq!(in_panel(&text), 0);
    }

    #[test]
    fn only_the_desktop_app_is_read_and_an_allow_takes_a_reason() {
        let src = "fn row(ui: &mut Ui) {\n    apply(NumberField::new(\"Width\", bind).show(ui).edit.events);\n}\n";
        assert!(hits_in("crates/engine/src/doc.rs", src).is_empty());
        assert!(hits_in("crates/ui-egui/src/panels/stroke/tests.rs", src).is_empty());
        let failed = finish(&hits_in(PANEL, src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-range") && failed.contains("out_of_range"), "{failed}");
        let allowed = src.replace("    apply", "    // test-lint: allow dropped-range the field has no range\n    apply");
        assert_ne!(src, allowed);
        assert!(hits_in(PANEL, &allowed).is_empty());
    }
}
