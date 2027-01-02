//! The `unread-params` rule: a command of the engine or of the app's panels whose params text cannot be read.
//!
//! The params text starts with the object of the parameters, and each entry of the object starts with a key:
//! `{ids?: the objects, size=12}`. In `{ids?: two or more objects, in any order}` the second comma starts
//! another entry, and `in any order` is no key. `Session::execute` checks no parameter of such a command, and
//! the `unlisted-param` rule leaves it out.
//!
//! The rule reads the text with the engine's own code ([`command_params::unread`]). A text that is not a
//! string literal, a constant of the file or a `concat!` of these is reported too, because the checks of the
//! params texts cannot read it ([`command_specs`]). The text can be in a constant or in a macro away from the
//! command, so a change of any line of the file counts.
//!
//! The commands of the app's panels have their texts in the rows of `PANEL_COMMANDS` ([`PANELS`]).
//! `cargo xtask ui-commands` reads the texts of `UI_COMMANDS`.

use super::unknown_command::{Row, rows};
use super::{File, Hit, Rule, command_params, command_specs, in_regions, item_at, words};
use crate::ui_commands::PANELS;

/// Why a text is reported that [`command_specs::text_of`] cannot read.
const NO_TEXT: &str = "it is not a string literal, a constant of the file or a `concat!` of these";
/// What is reported of the table of the panels' commands when its declaration is not read.
pub(super) const NO_TABLE: &str = "the table `PANEL_COMMANDS` cannot be read: it is not a slice of rows";

/// Whether the file can declare commands.
pub(super) fn concerns(path: &str, src: &str) -> bool {
    path == PANELS || command_specs::declares(path) && (src.contains("cmd!") || src.contains("-> CommandSpec"))
}

/// A hit at `at`. A change of any line of the file counts.
fn anywhere(file: &File, at: usize, note: String) -> Hit {
    let mut hit = file.hit(at, Rule::UnreadParams, "", note);
    hit.gates = (1..=file.lines.of(file.src.len())).collect();
    hit
}

/// The hit at `at` of the command `id`, whose text cannot be read.
fn unread(file: &File, at: usize, id: &str, why: &str) -> Hit {
    anywhere(file, at, format!("the params text of `{id}` cannot be read: {why}"))
}

/// The rows of `PANEL_COMMANDS` whose text cannot be read, or the whole table when it cannot be read itself.
fn panel_hits(file: &File, src: &str) -> Vec<Hit> {
    let Some(rows) = rows(file.path, src, &file.m) else {
        return vec![anywhere(file, 0, NO_TABLE.to_owned())];
    };
    let hit = |Row { span: (from, to), id_at, fields }: Row| {
        let why = match &fields[..] {
            [_, Some(text)] => command_params::unread(text)?,
            [_, None] => NO_TEXT.to_owned(),
            _ => "the row is not a tuple of an id and a text".to_owned(),
        };
        let id = fields.first().and_then(Option::as_deref).unwrap_or(&src[from..to]);
        Some(unread(file, id_at, id, &why))
    };
    rows.into_iter().filter_map(hit).collect()
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let src = String::from_utf8_lossy(file.src);
    if !concerns(file.path, &src) {
        return vec![];
    }
    if file.path == PANELS {
        return panel_hits(file, &src);
    }
    let (codes, found) = command_specs::declared_in(&[(file.path.to_owned(), src.into_owned())]);
    let hit = |(code, declared): (usize, command_specs::Declared)| {
        // What a macro stands for has offsets of its own, so its use counts by the line.
        let used_at = codes[code].used_at;
        let in_test = match used_at {
            Some(line) => file.regions.iter().any(|&(from, to)| (file.lines.of(from)..=file.lines.of(to)).contains(&line)),
            None => in_regions(&file.regions, declared.at),
        };
        if in_test {
            return None;
        }
        let why = match &declared.text {
            Some(text) => command_params::unread(text)?,
            // The uses of the macro give the text.
            None if used_at.is_none() && in_macro(&file.m, declared.at) => return None,
            None => NO_TEXT.to_owned(),
        };
        let mut hit = unread(file, declared.at, &declared.id, &why);
        if let Some(line) = used_at {
            (hit.line, hit.first, hit.last) = (line, line, line);
        }
        Some(hit)
    };
    found.into_iter().filter_map(hit).collect()
}

/// Whether `at` is in the body of a `macro_rules!`.
fn in_macro(m: &[u8], at: usize) -> bool {
    words(m, b"macro_rules", 0, at).into_iter().filter_map(|start| item_at(m, start)).any(|(_, _, open, close)| open < at && at < close)
}

#[cfg(test)]
mod tests {
    use super::super::command_specs::tests::MADE;
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{Hit, NO_TABLE, NO_TEXT, PANELS};

    const PATH: &str = "crates/engine/src/cmd/mesh.rs";
    /// The note of a text with the entry `in any order`.
    const NO_KEY: &str = "the params text of `mesh.join` cannot be read: `in any order` doesn't start with a parameter name";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unread-params").collect()
    }

    /// A file with the command `mesh.join`, whose params text is `text` in the code, on line 3.
    fn command(text: &str) -> String {
        format!("pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n        cmd!(\"mesh.join\", \"Join\", [], None, {text}, ok, run),\n    ]\n}}\n")
    }

    fn shown(src: &str) -> Vec<(usize, String)> {
        hits_in(PATH, src).into_iter().map(|h| (h.line, h.note)).collect()
    }

    #[test]
    fn a_text_with_an_entry_that_names_no_parameter_is_reported() {
        let text = "\"{ids?: two or more objects, in any order} joins them\"";
        assert_eq!(shown(&command(text)), [(3, NO_KEY.to_owned())]);
        assert_eq!(shown(&command(text).replace("cmd!(\"", "cmd!(query \"")), [(3, NO_KEY.to_owned())]);
        for (text, why) in [
            ("\"joins the objects\"", "doesn't start with the params object"),
            ("\"{ids?: the objects\"", "isn't closed"),
            ("\"{ids?} or {any object}\"", "`any object` doesn't start with a parameter name"),
            ("r\"{ids?}\"", "it is not a string literal"),
            ("shared::TEXT", "it is not a string literal"),
        ] {
            let found = shown(&command(text));
            assert!(matches!(&found[..], [(3, note)] if note.contains(why)), "{text}: {found:?}");
        }
    }

    #[test]
    fn a_text_that_can_be_read_is_not_reported() {
        for text in [
            "\"{}\"",
            "\"{ids? (two or more objects, in any order), size=12} joins them, in any order\"",
            "\"{ids?: [a, b], mode?: \\\"near, far\\\"|\\\"all\\\"} or {name}\"",
            "\"{…settings as file.new}\"",
            "concat!(\"{ids?, \", \"size?}\")",
        ] {
            assert_eq!(shown(&command(text)), [], "{text}");
        }
    }

    #[test]
    fn a_text_in_a_constant_or_a_macro_is_read() {
        let with_constant = |text: &str| format!("{}const TEXT: &str = \"{text}\";\n", command("TEXT"));
        assert_eq!(shown(&with_constant("{ids?, in any order}")), [(3, NO_KEY.to_owned())]);
        assert_eq!(shown(&with_constant("{ids?}")), []);
        assert_eq!(shown(MADE), []);
        let made = MADE.replace("set: \"attrs: {…}\"", "set: \"in any order\"");
        let note = "the params text of `charStyle.set` cannot be read: `in any order` doesn't start with a parameter name";
        assert_eq!(shown(&made), [(15, note.to_owned())], "at the use of the macro");
        let in_macro = |text: &str| format!("macro_rules! join {{\n    ($text:literal) => {{\n{}    }};\n}}\n", command(text));
        assert_eq!(shown(&in_macro("$text")), [], "a use of the macro gives the text");
        assert_eq!(shown(&in_macro("\"{ids?, in any order}\"")), [(5, NO_KEY.to_owned())]);
    }

    #[test]
    fn a_text_in_the_table_of_the_panels_commands_is_read() {
        let found = |row: &str| {
            let table = format!("const PANEL_COMMANDS: &[(&str, &str)] = /* schema */ &[\n    (\"ui.links.dcs\", \"{{}}\"),\n    {row},\n];\n");
            let examples = "const EXAMPLES: &[(&str, &str)] = &[(\"ui.links.example\", \"an unreadable text\")];\n";
            hits_in(PANELS, &format!("{examples}{table}const TEXT: &str = \"{{show?}}\";\n"))
        };
        let shown = |row: &str| found(row).into_iter().map(|h| (h.line, h.note)).collect::<Vec<_>>();
        let note = |id: &str, why: &str| format!("the params text of `{id}` cannot be read: {why}");
        let no_key = "`in any order` doesn't start with a parameter name";
        for (text, why) in [
            ("\"{show?: one kind, in any order}\"", no_key),
            ("menus::TEXT", NO_TEXT),
            // The literal in the call is not the text.
            ("schema(\"{}\")", NO_TEXT),
        ] {
            assert_eq!(shown(&format!("(\"ui.links.show\", {text})")), [(4, note("ui.links.show", why))], "{text}");
        }
        assert_eq!(shown("LINKS"), [(4, note("LINKS", "the row is not a tuple of an id and a text"))]);
        for text in ["\"{show?: one kind} the links, in any order\"", "TEXT", "concat!(\"{show?}\", \" the links\")"] {
            assert_eq!(shown(&format!("(\"ui.links.show\", {text})")), [], "{text}");
        }
        let long = found("(\n        \"ui.links.show\",\n        \"{show?, in any order}\",\n    )");
        assert_eq!(long.iter().map(|h| h.line).collect::<Vec<_>>(), [5], "the line of the id");
        assert!(touches(&long[0], Some(&[6].into())) && !touches(&long[0], Some(&[20].into())), "line 6 has the text");
        let reason = "// test-lint: allow unread-params the text is a sample";
        let text = "\"{show?, in any order}\"";
        assert_eq!(shown(&format!("(\n        {reason}\n        \"ui.links.show\",\n        {text},\n    )")), []);
        assert_eq!(shown(&format!("{reason}\n    (\"ui.links.show\", {text})")), [], "a row on one line");
        let unreadable = hits_in(PANELS, "const PANEL_COMMANDS: &[(&str, &str)] = make_table();");
        assert_eq!(unreadable.iter().map(|h| h.note.as_str()).collect::<Vec<_>>(), [NO_TABLE]);
    }

    #[test]
    fn a_command_of_a_test_and_of_another_crate_is_not_reported() {
        let src = command("\"{any object}\"");
        assert_eq!(hits_in(PATH, &src).len(), 1);
        for path in ["crates/ui-egui/src/mesh.rs", "crates/engine/src/cmd/tests.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        assert_eq!(shown(&format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
        let made = MADE.replace("set: \"attrs: {…}\"", "set: \"in any order\"");
        assert_eq!(shown(&made).len(), 1);
        assert_eq!(shown(&made.replace("\npub fn specs", "\n#[cfg(test)]\npub fn specs")), [], "a use of a macro in a test");
    }

    #[test]
    fn a_change_of_any_line_of_the_file_counts_and_a_reason_exempts_the_command() {
        let src = format!("{}const TEXT: &str = \"{{any object}}\";\n", command("TEXT"));
        let found = hits_in(PATH, &src);
        assert_eq!(found.len(), 1);
        assert!(touches(&found[0], Some(&[6].into())) && !touches(&found[0], Some(&[9].into())), "line 6 has the constant");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unread-params: start the text with"), "{failed}");
        assert_eq!(shown(&src.replace("        cmd!", "        // test-lint: allow unread-params the text is a sample\n        cmd!")), []);
    }
}
