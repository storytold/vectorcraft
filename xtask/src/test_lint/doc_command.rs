//! The part of the `command-params` step that reads [`PAGE`]: a command that the page names and that does not exist.
//!
//! A renamed or removed command leaves the page with an id that a reader cannot run. The check reads two things:
//!
//! - the id after `"command":` in a JSON example, which the engine or the app has to have;
//! - the id at the start of a text between backticks outside a code block, when its first part is the first part of a known
//!   id. A command, a method of the control channel, an effect or a group of ids, such as `ui.action`, has to have that name.
//!
//! It leaves out the `app` object of scripts, the commands of plug-ins (`plugin.<plugin>.<command>`), settings such as
//! `ui.recent_files`, an id with a placeholder (`file.openRecentN`, `ui.character.{action}`, `layer.*`) and the names in
//! [`NO_COMMANDS`].

use std::collections::HashSet;
use std::path::Path;

use super::command_params::Known;
use super::removed_message::literals;
use super::unknown_command::is_id;
use super::{is_ident, is_test_file, mask, read_all};

/// The page that describes the commands.
pub(super) const PAGE: &str = "docs/mcp.md";

/// Where the effects are declared.
const EFFECTS: &str = "crates/effects/src/";

/// The names on the page that have the form of a command's id and are none.
const NO_COMMANDS: &[&str] = &[
    // The step of an action that stops it.
    "action.stop",
    // Properties of the document in a script, and a feature that a script uses.
    "document.selection",
    "file.write",
    // Fields of a paint, of an object and of a reply.
    "appearance.contents_index",
    "gradient.contour",
    "gradient.kind",
    "paint.appearanceItem",
    "ui.dialog.fields",
    "ui.dialog.fields.overrides",
    "ui.status",
    // An id that the page gives as one that does not run.
    "view.goto03",
];

/// A line for each command that the page names and that does not exist, and for each entry of [`NO_COMMANDS`] that the page
/// no longer names. `sources` are the Rust files of the repository.
pub(super) fn check(root: &Path, sources: &[(String, String)], known: &Known) -> Result<Vec<String>, String> {
    let page = read_all(root, &[PAGE.to_owned()])?;
    Ok(page.iter().flat_map(|(_, page)| problems(page, &Names::of(sources, known), NO_COMMANDS)).collect())
}

/// What the ids on the page can name.
struct Names<'a> {
    known: &'a Known,
    /// The ids of the commands, the methods of the control channel and the effects.
    ids: HashSet<String>,
    /// The first part of each id.
    heads: HashSet<String>,
    /// What the ids have before one of their dots.
    groups: HashSet<String>,
}

impl Names<'_> {
    fn of<'a>(sources: &[(String, String)], known: &'a Known) -> Names<'a> {
        let mut ids: HashSet<String> = known.command_names().map(str::to_owned).collect();
        for (_, src) in sources.iter().filter(|(path, _)| path.starts_with(EFFECTS) && !is_test_file(path)) {
            ids.extend(literals(src, &mask(src)).into_iter().map(|(.., text)| text).filter(|text| is_id(text)));
        }
        let heads = ids.iter().map(|id| head(id).to_owned()).collect();
        let groups = ids.iter().flat_map(|id| id.match_indices('.').map(move |(dot, _)| id[..dot].to_owned())).collect();
        Names { known, ids, heads, groups }
    }

    /// Whether `id`, which a text of the page starts with, looks like a command and nothing has that name.
    fn lacks(&self, id: &str) -> bool {
        let head = head(id);
        let setting = head == "ui" && id.contains('_');
        let numbered = || id.strip_suffix('N').is_some_and(|start| self.ids.contains(&format!("{start}1")));
        let named = || self.ids.contains(id) || self.groups.contains(id) || numbered();
        self.heads.contains(head) && head != "app" && !setting && self.known.lacks_command(id) && !named()
    }

    /// The line for the `id` on line `line` of the page, with the command whose id differs only in capitals and `_`.
    fn problem(&self, line: usize, id: &str) -> String {
        let plain = |id: &str| id.replace('_', "").to_lowercase();
        let wanted = plain(id);
        let near = self.ids.iter().filter(|known| plain(known) == wanted && !self.known.lacks_command(known)).min();
        let near = near.map_or(String::new(), |near| format!(": it is `{near}`"));
        format!("{PAGE}:{line}: no command has the id `{id}`{near}")
    }
}

/// The part of an id before its first dot.
fn head(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

/// [`check`] for the text `page`, where `no_commands` are the names that are no commands.
fn problems(page: &str, names: &Names, no_commands: &[&str]) -> Vec<String> {
    let mut unknown: Vec<(usize, &str)> = example_ids(page).filter(|(_, id)| names.known.lacks_command(id)).collect();
    let mut used = HashSet::new();
    let mut in_block = false;
    for (line, text) in page.lines().enumerate() {
        if text.trim_start().starts_with("```") {
            in_block = !in_block;
            continue;
        }
        if in_block {
            continue;
        }
        for id in text_ids(text).filter(|id| names.lacks(id)) {
            if no_commands.contains(&id) {
                used.insert(id);
            } else {
                unknown.push((line + 1, id));
            }
        }
    }
    unknown.sort_by_key(|(line, _)| *line);
    let mut found: Vec<String> = unknown.into_iter().map(|(line, id)| names.problem(line, id)).collect();
    let unused = no_commands.iter().filter(|name| !used.contains(*name));
    found.extend(unused.map(|name| format!("{}: {PAGE} no longer names `{name}`, or it is a command now: remove it from `NO_COMMANDS`", file!())));
    found
}

/// The texts after `"command":` on the page, each with the number of the line that it starts on. Spaces and line breaks can
/// stand on both sides of the colon.
fn example_ids(page: &str) -> impl Iterator<Item = (usize, &str)> {
    let (mut line, mut counted) = (1, 0);
    page.match_indices("\"command\"").filter_map(move |(at, key)| {
        let text = page[at + key.len()..].trim_start().strip_prefix(':')?.trim_start().strip_prefix('"')?;
        let start = page.len() - text.len();
        line += page[counted..start].matches('\n').count();
        counted = start;
        Some((line, text.split_once('"')?.0))
    })
}

/// The ids right after the backticks of a line. Each backtick counts, because a text between backticks can go over the end
/// of a line, and the next line then starts inside it.
fn text_ids(line: &str) -> impl Iterator<Item = &str> {
    line.split('`').skip(1).filter_map(|text| {
        let end = text.bytes().position(|c| c != b'.' && !is_ident(c)).unwrap_or(text.len());
        let (id, rest) = text.split_at(end);
        (is_id(id) && !rest.starts_with(['*', '…', '<', '{'])).then_some(id)
    })
}

#[cfg(test)]
mod tests {
    use super::super::undescribed_command::tests::LISTS;
    use super::{Known, Names, problems};

    /// [`problems`] with the commands of [`LISTS`], two effects and a file of tests that names another one. The id of one of
    /// the effects starts as the script object does.
    fn told(page: &str, no_commands: &[&str]) -> Vec<String> {
        let effects = ("crates/effects/src/solids.rs", "pub const IDS: [&str; 2] = [\"threeD.extrude\", \"app.bend\"];\n// \"threeD.comment\"\n");
        let tests = ("crates/effects/src/tests.rs", "const OTHER: &str = \"threeD.sample\";\n");
        let sources: Vec<(String, String)> = LISTS.into_iter().chain([effects, tests]).map(|(path, src)| (path.to_owned(), src.to_owned())).collect();
        let known = Known::of(&sources, &[], &|_| None);
        problems(page, &Names::of(&sources, &known), no_commands)
    }

    fn missing(line: usize, id: &str) -> String {
        format!("docs/mcp.md:{line}: no command has the id `{id}`")
    }

    #[test]
    fn a_command_that_does_not_exist_is_reported_in_an_example_and_between_backticks() {
        let page = "Run `ui.links.sort {sort}` or `window.previous`.\n\n```json\n{\"name\":\"run\",\"arguments\":{\"command\":\"file.sort\"}}\n{\"command\" : \"ui.links.show\"}\n```\n\nThen `threeD.sample`.\n";
        assert_eq!(
            told(page, &[]),
            [missing(1, "ui.links.sort"), missing(1, "window.previous"), missing(4, "file.sort"), missing(8, "threeD.sample")]
        );
        let over_two_lines = "The text `{a,\nb}` goes on, and `ui.links.sort` is on its second line.\n";
        assert_eq!(told(over_two_lines, &[]), [missing(2, "ui.links.sort")]);
        // The key and the value of an example can be on different lines, and the line of the value is the one reported.
        let split = "```json\n{\"command\":\n  \"ui.links.sort\"}\n{\"command\"\r\n\r\n: \"file.sort\"}\n{\"command\":\n\"ui.links.show\"}\n```\n`window.previous`, {\"command\": \"ui.links.sort\"}\n";
        assert_eq!(
            told(split, &[]),
            [missing(3, "ui.links.sort"), missing(6, "file.sort"), missing(10, "ui.links.sort"), missing(10, "window.previous")]
        );
        // An example runs a command, and the control channel's methods and the effects are none.
        for id in ["ui.click", "threeD.extrude", "app.undo"] {
            assert_eq!(told(&format!("{{\"command\": \"{id}\"}}"), &[]), [missing(1, id)]);
        }
    }

    #[test]
    fn an_id_with_other_capitals_names_the_command() {
        let found = told("`ui.Links.show` and `window.user_brush_library1`\n", &[]);
        let expected = [("ui.Links.show", "ui.links.show"), ("window.user_brush_library1", "window.userBrushLibrary1")];
        assert_eq!(found, expected.map(|(id, near)| format!("{}: it is `{near}`", missing(1, id))));
    }

    #[test]
    fn names_that_exist_and_names_of_other_things_are_not_reported() {
        for text in [
            "",
            "`window.next`, `ui.links.show {show}`, `ui.ofEngine` and `window.userBrushLibrary7`",
            "`ui.click`, `threeD.extrude` and the group `ui.wheel.rule`",
            "`window.userBrushLibraryN`, `ui.links.*`, `ui.links.{key}`, `ui.links.<key>`, `ui.links.show…` and `ui.links.`",
            "`app.undo()`, `plugin.test.grow`, `ui.recent_files` and `layer.sort`",
            "ui.links.sort without backticks",
            "```\n`ui.links.sort`\n```",
            "{\"command\": \"<id>\"}, {\"command\": \"plugin.test.grow\"}, {\"command\": 3} and \"command\"",
        ] {
            assert_eq!(told(text, &[]), [""; 0], "{text}");
        }
    }

    #[test]
    fn an_entry_for_a_name_that_is_no_command_goes_when_the_page_does_not_need_it() {
        assert_eq!(told("`ui.status`\n", &["ui.status"]), [""; 0]);
        for page in ["`ui.links.show`\n", "```\n`ui.status`\n```\n"] {
            let found = told(page, &["ui.status"]);
            assert!(matches!(&found[..], [one] if one.contains("doc_command.rs: docs/mcp.md no longer names `ui.status`")), "{found:?}");
        }
        let example = told("`ui.status` in {\"command\": \"ui.status\"}\n", &["ui.status"]);
        assert_eq!(example, [missing(1, "ui.status")], "an entry does not cover an example");
    }
}
