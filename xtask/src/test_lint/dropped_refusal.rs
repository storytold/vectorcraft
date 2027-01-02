//! The `dropped-refusal` rule: a click whose command fails without a word to the user.
//!
//! `app.run("ui.swatchOptions", params).ok();` opens a dialog, or does nothing: the status line shows
//! the error of a command of the engine, and `run` only returns the one of a command of the app.
//! `run_or_report(app, "ui.swatchOptions", params)` shows it.
//!
//! In code of the desktop app that ships, the rule reports a statement that drops the result
//! ([`drops_error`]) of
//!
//! - a `run` of a command that opens a dialog: a literal id that starts with `ui.`, or one in
//!   [`OPENERS`];
//! - a call of a function in [`LIVE_EDITS`], which returns the refusal of a live edit for its caller to
//!   show.
//!
//! It does not report the other commands of the app, such as `view.setZoom` and `tool.setOption`, whose
//! controls give only values that the command takes, or a run whose id is not a literal.

use std::cell::OnceCell;

use super::command_params::after;
use super::flow::{arguments, callables};
use super::loops::shipped;
use super::unknown_command::{drops_error, in_app, statement};
use super::{File, Hit, Rule, calls_at, contains, literals_in};

/// The commands of the app that open a dialog and whose ids do not start with `ui.`.
const OPENERS: &[&str] = &["edit.preferences", "effect.dialog", "file.documentSetup", "plugin.dialog", "tool.options", "tool.settings"];

/// The functions of the panels that return why a live edit is refused.
const LIVE_EDITS: &[&str] = &["edit_stop", "run_stop_edits", "try_edit_point", "try_live_run"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let reads = |name: &str| contains(&file.m, name.as_bytes());
    // Not `.run`: whitespace or a comment may stand between the dot and the name.
    if !in_app(file.path) || !(reads("run") || LIVE_EDITS.iter().any(|name| reads(name))) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let functions = OnceCell::new();
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        let note = if method && name == "run" {
            let Some(id) = opened(file, m, at) else { continue };
            format!("drops the error of `{id}`, which no status line shows")
        } else if !method && LIVE_EDITS.contains(&name.as_str()) {
            format!("drops the refusal that `{name}` returns")
        } else {
            continue;
        };
        if !drops_error(file, functions.get_or_init(|| callables(&file.m)), at) {
            continue;
        }
        let mut hit = file.hit(at, Rule::DroppedRefusal, "", note);
        hit.first = file.lines.of(statement(m, at));
        hit.last = after(m, at).map_or(hit.line, |end| file.lines.of(end));
        hits.push(hit);
    }
    hits
}

/// The id that the `run` at `at` gets, when it is a literal and the command opens a dialog.
fn opened(file: &File, m: &[u8], at: usize) -> Option<String> {
    let (from, to) = *arguments(m, at).first()?;
    // Only a literal: `"ui.x"`, `r"ui.x"` or `r#"ui.x"#`.
    let argument = String::from_utf8_lossy(&m[from..to]);
    let argument = argument.trim();
    let quoted = argument.strip_prefix('r').unwrap_or(argument).trim_matches('#');
    if !(quoted.starts_with('"') && quoted.ends_with('"')) {
        return None;
    }
    let [id] = &literals_in(file.src, m, from, to)[..] else { return None };
    let id = String::from_utf8(id.clone()).ok()?;
    (id.starts_with("ui.") || OPENERS.contains(&id.as_str())).then_some(id)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, finish, lint_file, touches};

    const PANEL: &str = "crates/ui-egui/src/panels/swatches.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-refusal").collect()
    }

    fn in_panel(body: &str) -> Vec<String> {
        let src = format!("fn click(app: &mut VectorcraftApp, p: Value) {{\n{body}\n}}\n");
        hits_in(PANEL, &src).into_iter().map(|h| h.note).collect()
    }

    #[test]
    fn a_dialog_that_does_not_open_without_a_word_is_reported() {
        for (body, id) in [
            ("app.run(\"ui.swatchOptions\", p).ok();", "ui.swatchOptions"),
            ("let _ = app.run(\"ui.paramDialog\", json!({\"command\": \"object.offset\"}));", "ui.paramDialog"),
            ("_ = app.run(\"ui.newSwatch\", p);", "ui.newSwatch"),
            ("drop(app.run(\"ui.newSwatch\", p));", "ui.newSwatch"),
            ("if open {\n    app\n        .run(\"ui.colorGroupOptions\", p)\n        .ok();\n}", "ui.colorGroupOptions"),
            ("app.run(\"effect.dialog\", p).ok();", "effect.dialog"),
            ("app.run(r#\"ui.newSwatch\"#, p).ok();", "ui.newSwatch"),
            ("app. /* open options */ run(\"ui.swatchOptions\", p).ok();", "ui.swatchOptions"),
        ] {
            assert_eq!(in_panel(body), [format!("drops the error of `{id}`, which no status line shows")], "{body}");
        }
    }

    #[test]
    fn a_live_edit_whose_refusal_is_dropped_is_reported() {
        for (body, name) in [
            ("let _ = try_live_run(app, \"Angle\", \"gradient.set\", p, phase);", "try_live_run"),
            ("let _ = super::gradient::edit_stop(app, 0, p, true, None, phase);", "edit_stop"),
            ("try_edit_point(app, \"Color\", p, phase).ok();", "try_edit_point"),
        ] {
            assert_eq!(in_panel(body), [format!("drops the refusal that `{name}` returns")], "{body}");
        }
    }

    #[test]
    fn a_result_that_is_used_and_another_command_are_not_reported() {
        for body in [
            "run_or_report(app, \"ui.swatchOptions\", p);",
            "if let Err(e) = app.run(\"ui.swatchOptions\", p) {\n    app.status(e);\n}",
            "let opened = app.run(\"ui.swatchOptions\", p).is_ok();",
            "let shown = app.run(\"ui.swatchOptions\", p).ok();",
            "return app.run(\"ui.swatchOptions\", p);",
            "app.run(\"swatch.duplicate\", p).ok();",
            "app.run(\"view.setZoom\", p).ok();",
            "app.run(command, json!({\"next\": \"ui.swatchOptions\"})).ok();",
            "app.run(\"ui.file.close\".trim_start_matches(\"ui.\"), p).ok();",
            "app.run(\"ui.file.close\".split_at(3).1, p).ok();",
            "let _ = preview.run(app, on, \"ui.swatchOptions\", CMD, &p);",
            "if let Err(e) = try_live_run(app, \"Angle\", \"gradient.set\", p, phase) {\n    app.status(e);\n}",
        ] {
            assert!(in_panel(body).is_empty(), "{body}");
        }
    }

    #[test]
    fn only_code_of_the_desktop_app_that_ships_is_read() {
        let click = "fn click(app: &mut VectorcraftApp) {\n    app.run(\"ui.newSwatch\", json!({})).ok();\n}\n";
        assert_eq!(hits_in(PANEL, click).len(), 1);
        for path in ["crates/ui-egui/src/panels/swatches/tests.rs", "crates/engine/src/cmd/swatch.rs"] {
            assert!(hits_in(path, click).is_empty(), "{path}");
        }
        let module = format!("#[cfg(test)]\nmod tests {{\n{click}}}\n");
        assert!(hits_in(PANEL, &module).is_empty(), "a test module");
    }

    #[test]
    fn the_hit_covers_the_statement_and_takes_a_reason() {
        let src = "fn click(app: &mut VectorcraftApp, p: Value) {\n    let _ =\n        app.run(\n            \"ui.newSwatch\",\n            p,\n        );\n}\n";
        let found = hits_in(PANEL, src);
        assert_eq!(found.iter().map(|h| (h.line, h.first, h.last)).collect::<Vec<_>>(), [(3, 2, 6)]);
        assert!(touches(&found[0], Some(&[4].into())), "the id");
        assert!(!touches(&found[0], Some(&[1].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-refusal") && failed.contains("run_or_report"), "{failed}");
        let allowed = src.replace("    let _ =", "    // test-lint: allow dropped-refusal the dialog says why itself\n    let _ =");
        assert_ne!(src, allowed);
        assert!(hits_in(PANEL, &allowed).is_empty());
    }
}
