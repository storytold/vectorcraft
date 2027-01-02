//! The `unseen-panel` rule: code that can leave the panel it opens out of view, or take a hidden panel for one that
//! shows.
//!
//! A panel can be docked behind a tab, in a column collapsed to icons, floating or closed, and Tab and Shift+Tab hide
//! the panels. `panel_docking::reveal_panel` of `crates/ui-egui` brings a panel into view wherever it is, and
//! `panel_docking::show_command` is the command of a row or a button that does so.
//! `panel_docking::chrome` tells what is hidden, also to a command that a bar or a panel runs while the window draws.
//!
//! The rule reads the code of `crates/ui-egui/src` that ships, except `panel_docking.rs`, which holds these functions. It
//! reports:
//!
//! - a field `open_panel` that gets `Some(…)`, which opens the flyout of a column collapsed to icons and shows nothing for a
//!   panel that is elsewhere. `workspaces.rs`, which gives the built-in workspaces their flyouts, is not read for this;
//! - a call of `chrome_state`, which reads nothing as hidden while the shell of the window draws;
//! - the command `"window.panel"` with a `json!` object whose only key is `panel`. It hides a panel that floats or whose
//!   flyout is open. With `"toggle": false` the command never hides the panel, and with `"toggle": true` it shows and hides
//!   it wherever it is. `keymap.rs`, which gives the panels their shortcuts, is not read for this.
//!
//! It does not find a flyout that another expression opens, as in `ui.open_panel = front;`, or a command whose parameters
//! are not written beside its id.

use super::command_params::object;
use super::loops::shipped;
use super::{File, Hit, Rule, contains, find, is_ident, matching, skip_ws, words};

/// The app whose panels the rule is about.
const APP: &str = "crates/ui-egui/src/";

/// The file that shows the panels and reads what is hidden.
const DOCK: &str = "crates/ui-egui/src/panel_docking.rs";

/// The file with the built-in workspaces.
const WORKSPACES: &str = "crates/ui-egui/src/workspaces.rs";

/// The file with the command of each panel's shortcut, which shows and hides the panel.
const KEYS: &str = "crates/ui-egui/src/keymap.rs";

/// The command that shows a panel, as the code writes its id.
const SHOW: &[u8] = b"\"window.panel\"";

/// The field that names the open flyout.
const FLYOUT: &[u8] = b"open_panel";

/// The function that reads what the last pass of a window's shell left hidden.
const STATE: &[u8] = b"chrome_state";

/// The variant that holds the panel of an open flyout.
const SOME: &[u8] = b"Some";

/// Whether the name [`FLYOUT`] at `at` is a field that gets `Some(…)`.
fn opens_flyout(m: &[u8], at: usize) -> bool {
    let equals = skip_ws(m, at + FLYOUT.len());
    let value = skip_ws(m, equals + 1);
    m[..at].trim_ascii_end().ends_with(b".")
        && m.get(equals) == Some(&b'=')
        && m.get(value..).is_some_and(|value| value.starts_with(SOME))
        && m.get(skip_ws(m, value + SOME.len())) == Some(&b'(')
}

/// Whether the name [`STATE`] at `at` is a function call.
fn calls_chrome_state(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    let word_start = before.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1);
    m.get(skip_ws(m, at + STATE.len())) == Some(&b'(') && !before.ends_with(b".") && &before[word_start..] != b"fn"
}

/// Whether the `json!` at `at` holds an object whose only key is `panel`. `m` is the masked code of `src`.
fn only_names_a_panel(src: &[u8], m: &[u8], at: usize) -> bool {
    let end = find(m, b"(", at).and_then(|open| matching(m, open));
    let params = end.and_then(|end| object(src, m, (at, end + 1), false));
    params.is_some_and(|params| params.unread.is_none() && matches!(&params.fields[..], [key] if key.name == "panel"))
}

/// Where the masked code `m` of `src` runs [`SHOW`] without saying whether it hides the panel. A comment, a longer string
/// and a test have no quote at the id's place in `m`.
fn bare_shows(src: &[u8], m: &[u8]) -> Vec<usize> {
    let mut found = vec![];
    let mut from = 0;
    while let Some(at) = find(src, SHOW, from) {
        from = at + SHOW.len();
        let comma = skip_ws(m, from);
        if m[at] == b'"' && m.get(comma) == Some(&b',') && only_names_a_panel(src, m, skip_ws(m, comma + 1)) {
            found.push(at);
        }
    }
    found
}

/// The hits of the rule in the code of `file` that ships. `module_cfgs` holds the `cfg`s that its modules have in other files.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let named = contains(&file.m, FLYOUT) || contains(&file.m, STATE) || contains(file.src, SHOW);
    if !named || !file.path.starts_with(APP) || file.path == DOCK {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let flyouts = words(&m, FLYOUT, 0, m.len())
        .into_iter()
        .filter(|&at| file.path != WORKSPACES && opens_flyout(&m, at))
        .map(|at| (at, "the panel shows only when it is in a column collapsed to icons"));
    let states = words(&m, STATE, 0, m.len())
        .into_iter()
        .filter(|&at| calls_chrome_state(&m, at))
        .map(|at| (at, "nothing reads as hidden while the shell of the window draws"));
    let shows = bare_shows(file.src, &m)
        .into_iter()
        .filter(|_| file.path != KEYS)
        .map(|at| (at, "the command hides a panel that floats or whose flyout is open"));
    flyouts.chain(states).chain(shows).map(|(at, note)| file.hit(at, Rule::UnseenPanel, "", note.to_owned())).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{DOCK, Hit, KEYS, WORKSPACES};

    const FILE: &str = "crates/ui-egui/src/panels/preview.rs";

    /// A command that opens the flyout of its panel.
    const FLYOUT: &str = "fn show(app: &mut App) {\n    app.ui.open_panel = Some(ID.into());\n}\n";

    /// A command that reads whether its panel is hidden.
    const STATE: &str = "fn hidden(ctx: &Context) -> bool {\n    chrome_state(ctx, ViewportId::ROOT).panels_hidden\n}\n";

    /// A menu whose row runs the command that shows its panel.
    const ROW: &str = "fn menu() -> Vec<Node> {\n    vec![cp(\"Preview\", \"window.panel\", json!({ \"panel\": ID }))]\n}\n";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unseen-panel").collect()
    }

    fn lines(path: &str, src: &str) -> Vec<usize> {
        hits_in(path, src).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_flyout_opened_by_its_field_and_a_read_of_the_shell_are_reported() {
        for path in [FILE, "crates/ui-egui/src/menus/run.rs", "crates/ui-egui/src/panel_docking/peek.rs"] {
            assert_eq!(lines(path, FLYOUT), [2], "{path}");
            assert_eq!(lines(path, STATE), [2], "{path}");
        }
        for (from, to) in [("app.ui.open_panel = Some", "ui.open_panel\n        = Some"), ("ID.into()", "\"color\".to_owned()"), ("Some(", "Some (")]
        {
            let src = FLYOUT.replace(from, to);
            assert_ne!(src, FLYOUT);
            assert_eq!(lines(FILE, &src), [2], "{to}");
        }
        let path = STATE.replace("chrome_state(", "craft::ui::shell::chrome_state(");
        assert_ne!(path, STATE);
        assert_eq!(lines(FILE, &path), [2]);
    }

    #[test]
    fn closing_or_reading_a_flyout_and_an_import_are_not_reported() {
        for line in [
            "app.ui.open_panel = None;",
            "let open = app.ui.open_panel == Some(ID.into());",
            "let open_panel = Some(ID);",
            "panel_docking::reveal_panel(app, ID);",
            "// app.ui.open_panel = Some(ID.into());",
            "app.chrome_state();",
            "fn chrome_state() {}",
        ] {
            let src = FLYOUT.replace("app.ui.open_panel = Some(ID.into());", line);
            assert_ne!(src, FLYOUT);
            assert_eq!(hits_in(FILE, &src), [], "{line}");
        }
        assert_eq!(hits_in(FILE, "use craft::ui::shell::{ChromeState, chrome_state};\n"), []);
    }

    #[test]
    fn a_panel_command_that_does_not_say_whether_it_hides_the_panel_is_reported() {
        assert_eq!(lines(FILE, ROW), [2]);
        for (from, to) in [
            ("cp(\"Preview\", ", "CommandRef::with_params("),
            ("json!(", "serde_json::json!("),
            ("ID }", "\"color\", }"),
            (", json!", ",\n        json!"),
        ] {
            let src = ROW.replace(from, to);
            assert_ne!(src, ROW);
            assert_eq!(lines(FILE, &src), [2], "{to}");
        }
    }

    #[test]
    fn a_panel_command_that_says_so_is_not_reported() {
        for (from, to) in [
            ("ID }", "ID, \"toggle\": true }"),
            ("ID }", "ID, \"toggle\": false }"),
            ("ID }", "ID, SETTING: key }"),
            ("\"window.panel\"", "\"window.panel.activate\""),
            ("json!({ \"panel\": ID })", "params"),
            ("    vec!", "    // vec!"),
        ] {
            let src = ROW.replace(from, to);
            assert_ne!(src, ROW);
            assert_eq!(hits_in(FILE, &src), [], "{to}");
        }
        assert_eq!(hits_in(KEYS, ROW), [], "the shortcut of a panel shows and hides it");
    }

    #[test]
    fn the_dock_the_workspaces_and_tests_are_not_read() {
        for path in [DOCK, "crates/ui-egui/src/panels/preview/tests.rs", "crates/ui-egui-tests-panels/src/preview.rs", "crates/engine/src/panel.rs"] {
            assert_eq!(hits_in(path, FLYOUT), [], "{path}");
            assert_eq!(hits_in(path, STATE), [], "{path}");
            assert_eq!(hits_in(path, ROW), [], "{path}");
        }
        assert_eq!(hits_in(WORKSPACES, FLYOUT), []);
        assert_eq!(lines(WORKSPACES, STATE), [2]);
        for src in [FLYOUT, STATE, ROW] {
            assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        }
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, FLYOUT);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unseen-panel") && failed.contains("reveal_panel"), "{failed}");
        let allowed = FLYOUT.replace("    app.ui", "    // test-lint: allow unseen-panel the panel is always in the column of icons\n    app.ui");
        assert_ne!(allowed, FLYOUT);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
