//! The `undescribed-command` rule: a command of the app that no params text describes.
//!
//! The app's own commands have their params texts in `UI_COMMANDS` and `PANEL_COMMANDS`. The app checks no
//! parameter of a command that neither table lists, so a call with a misspelled one succeeds.
//!
//! The rule reads the string literals of the interface's code, outside tests, that start as the ids of its
//! commands do ([`OWN`]), and reports an id that neither table lists ([`Known::undescribed`]). It leaves out
//! the methods of the control channel, whose names have the same form, and a literal with only a part of an
//! id: one that ends in a `.` or goes on with the `{…}` of a format string, or that a listed id continues with
//! a number.
//!
//! An id that the code puts together from parts is in no literal. A debug build of the app, also in a test,
//! panics when such a command has succeeded and no params text describes it. It does not check a command that
//! was refused.

use super::command_params::Known;
use super::removed_message::literals;
use super::unknown_command::in_app;
use super::{File, Hit, Rule, in_regions, is_ident};

/// What the ids of the app's own commands start with.
const OWN: [&str; 2] = ["ui.", "window."];

/// Whether the file can name a command of the app.
pub(super) fn concerns(path: &str, src: &str) -> bool {
    in_app(path) && OWN.iter().any(|head| src.contains(head))
}

/// The literals in the interface's code, outside tests, that start with the id of a command without a params text.
pub(super) fn hits(file: &File, known: &Known) -> Vec<Hit> {
    let src = String::from_utf8_lossy(file.src);
    if !concerns(file.path, &src) {
        return vec![];
    }
    let hit = |(open, _, text): (usize, usize, String)| {
        let id = id_in(&text).filter(|id| known.undescribed(id) && !in_regions(&file.regions, open))?;
        Some(file.hit(open, Rule::UndescribedCommand, "", format!("no params text describes the command `{id}`")))
    };
    literals(&src, &file.m).into_iter().filter_map(hit).collect()
}

/// The id of a command of the app that `text` starts with, or `None` when the text has only a part of one.
fn id_in(text: &str) -> Option<&str> {
    if !OWN.iter().any(|head| text.starts_with(head)) {
        return None;
    }
    let end = text.bytes().position(|c| c != b'.' && !is_ident(c)).unwrap_or(text.len());
    let (id, rest) = text.split_at(end);
    (!id.ends_with('.') && !rest.starts_with('{')).then_some(id)
}

/// The rule's tests, and the files of [`tests::LISTS`] for the tests of the whole workspace's check.
#[cfg(test)]
pub(super) mod tests {
    use super::super::command_params::Known;
    use super::super::{Ctx, Hit, finish, lint_file, touches};
    use crate::ui_commands::{MIRROR, PANELS};

    /// A command of the engine, the app's two tables and the control channel, each in its file.
    pub(crate) const LISTS: [(&str, &str); 4] = [
        (
            "crates/engine/src/cmd/select.rs",
            "pub fn specs() -> Vec<CommandSpec> {\n    vec![cmd!(\"ui.ofEngine\", \"All\", [], None, \"{}\", ok, run)]\n}\n",
        ),
        (
            MIRROR,
            "pub const UI_COMMANDS: &[(&str, &str, &str, &str)] = &[\n    (\"window.next\", \"Next\", \"\", \"{}\"),\n    (\"window.userBrushLibrary1\", \"\", \"\", \"{}\"),\n];\n",
        ),
        (PANELS, "const PANEL_COMMANDS: &[(&str, &str)] = &[\n    (\"ui.links.show\", \"{show}\"),\n    (\"ui.wheel.rule.triad\", \"{}\"),\n];\n"),
        (
            "crates/ui-egui/src/control.rs",
            "fn dispatch(method: &str) -> Reply {\n    match method {\n        \"ui.click\" | \"ui.drag\" => point(),\n        \"ui.type\" if typing() => text(),\n        _ if method == \"ui.other\" || on() => run(),\n    }\n}\nfn command(id: &str) {\n    match id { \"ui.links.sort\" => sort(), _ => {} }\n}\n",
        ),
    ];

    const PANEL: &str = "crates/ui-egui/src/panels/links.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        let lists = LISTS.map(|(path, src)| (path.to_owned(), src.to_owned()));
        let ctx = Ctx { params: Known::of(&lists, &[], &|_| None), ..Ctx::default() };
        lint_file(path, src, &ctx).into_iter().filter(|h| h.rule.id() == "undescribed-command").collect()
    }

    /// The lines and the notes of the hits in a panel's file with the code `body` on line 2.
    fn shown(body: &str) -> Vec<(usize, String)> {
        hits_in(PANEL, &format!("fn run(app: &mut App, id: &str) {{\n{body}\n}}\n")).into_iter().map(|h| (h.line, h.note)).collect()
    }

    fn note(id: &str) -> String {
        format!("no params text describes the command `{id}`")
    }

    #[test]
    fn a_command_that_no_list_has_is_reported_where_the_code_names_it() {
        for body in [
            "app.run(\"ui.links.sort\", json!({}));",
            "const SORT: &str = \"ui.links.sort\";",
            "match id { \"ui.links.sort\" => sort(app), _ => {} }",
            "let error = format!(\"ui.links.sort needs a {key}\");",
        ] {
            assert_eq!(shown(body), [(2, note("ui.links.sort"))], "{body}");
        }
        assert_eq!(shown("rows(\"window.previous\",\n\"ui.links.shown\");"), [(2, note("window.previous")), (3, note("ui.links.shown"))]);
        assert_eq!(shown("app.run(\"ui.wheel.rule.tetrad\", json!({}));"), [(2, note("ui.wheel.rule.tetrad"))], "beside a listed rule");
        assert_eq!(shown("matches!(id, \"ui.wheel\");"), [(2, note("ui.wheel"))], "the start of a listed id can be a command too");
        assert_eq!(shown("app.run(\"ui.other\", json!({}));"), [(2, note("ui.other"))], "the control channel compares with it");
        let dialogs = hits_in("crates/ui-dialogs/src/links.rs", "const SORT: &str = \"ui.links.sort\";\n");
        assert_eq!(dialogs.iter().map(|h| h.line).collect::<Vec<_>>(), [1]);
    }

    #[test]
    fn a_listed_command_a_method_and_a_part_of_an_id_are_not_reported() {
        for named in [
            "window.next",
            "ui.links.show",
            "ui.links.show needs a kind",
            "ui.wheel.rule.triad",
            "ui.ofEngine",
            // Methods of the control channel.
            "ui.click",
            "ui.drag",
            "ui.type",
            // The first part of numbered ids, and of ids that the code puts together.
            "window.userBrushLibrary",
            "window.userBrushLibrary7",
            "ui.links.",
            "ui.links.{key}",
            // No ids of the app's commands.
            "see ui.links.sort",
            "file.sort",
        ] {
            assert_eq!(shown(&format!("name(\"{named}\");")), [], "{named}");
        }
        assert_eq!(shown("// app.run(\"ui.links.sort\", p)"), []);
    }

    #[test]
    fn a_name_in_a_test_or_another_crate_and_one_with_a_reason_are_not_reported() {
        let src = "fn sort(app: &mut App) {\n    app.run(\"ui.links.sort\", json!({}));\n}\n";
        let found = hits_in(PANEL, src);
        assert_eq!(found.len(), 1);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("undescribed-command: add a row"), "{failed}");
        for path in ["crates/ui-egui/src/panels/links/tests.rs", "crates/mcp/src/links.rs"] {
            assert_eq!(hits_in(path, src).len(), 0, "{path}");
        }
        assert_eq!(hits_in(PANEL, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")).len(), 0);
        let allowed = src.replace("    app.run", "    // test-lint: allow undescribed-command the text is a sample\n    app.run");
        assert_eq!(hits_in(PANEL, &allowed).len(), 0);
    }
}
