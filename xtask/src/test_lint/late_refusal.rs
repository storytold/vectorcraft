//! The `late-refusal` rule: a command that is on for every selection and then refuses one without a path.
//!
//! ```text
//! cmd!("view.guides.make", "Make Guides", ["View", "Guides"], None, "{}", has_selection, make_guides)
//! ```
//!
//! With an image selected, the menu item is on, and `make_guides` answers "Make Guides: select paths".
//! With `has_selected_path` the item is dimmed and says why.
//!
//! The rule reads the `cmd!` rows of `crates/engine/src/cmd.rs` and `crates/engine/src/cmd` that ship. It
//! reports a row with `has_selection` whose run function, in the same file, holds a text that asks for paths,
//! shapes or rectangles ([`asks_for_paths`]): "select open paths to close", or "no rectangles or ellipses
//! selected".
//!
//! These are not reported:
//!
//! - A text about the number of objects, such as "select two closed paths".
//! - A text that names a path after another object, such as "select the objects to attach to the path".
//! - A text in a constant or in a function that the run function calls.
//! - A run function in another file, and a closure.

use super::flow::{Callable, Span, callables};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, is_ident, literals_in, matching, norm, skip_ws, split_args};

/// The check that is true for every selection.
const ANY_SELECTION: &str = "has_selection";

/// The objects that a check for a path knows.
const KINDS: &[&str] = &["path", "paths", "shape", "shapes", "rectangle", "rectangles"];

/// The words of a text about the number of objects.
const COUNTS: &[&str] = &["one", "two", "three", "exactly", "least", "most", "more"];

/// The words that end the part of a text that names the objects to select.
const ENDS: &[&str] = &["to", "that", "with", "in", "on", "of", "from"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let commands = file.path == "crates/engine/src/cmd.rs" || file.path.starts_with("crates/engine/src/cmd/");
    if !commands || !contains(&file.m, ANY_SELECTION.as_bytes()) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = callables(m);
    let rows = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, _)| name == "cmd!");
    rows.filter_map(|(at, ..)| row_hit(file, m, &all, at)).collect()
}

/// The hit of the `cmd!` row at `at`, if its run function refuses a selection without a path.
fn row_hit(file: &File, m: &[u8], all: &[Callable], at: usize) -> Option<Hit> {
    let open = skip_ws(m, skip_ws(m, at + "cmd".len()) + 1);
    let close = matching(m, open)?;
    let parts = split_args(m, open + 1, close);
    let text = |&(from, to): &Span| norm(&m[from..to]);
    let check = parts.iter().position(|part| text(part).rsplit("::").next() == Some(ANY_SELECTION))?;
    let run = text(parts.get(check + 1)?);
    if !run.bytes().all(is_ident) {
        return None;
    }
    let mut named = all.iter().filter(|c| c.scope.is_none() && c.name == run);
    let (Some(function), None) = (named.next(), named.next()) else { return None };
    let (place, refusal) = refusal(file, m, function.body)?;
    let note = format!("is on for every selection, and `{run}` refuses one without a path: \"{refusal}\"");
    let mut hit = file.hit(skip_ws(m, parts[check].0), Rule::LateRefusal, "", note);
    hit.first = file.lines.of(at);
    hit.last = file.lines.of(close);
    // A run function that starts to refuse makes an older row wrong.
    hit.gates.push(file.lines.of(place));
    Some(hit)
}

/// The first text in `body` that asks for paths, and where it starts.
fn refusal(file: &File, m: &[u8], (from, to): Span) -> Option<(usize, String)> {
    let quotes = (from..to).filter(|&i| m[i] == b'"').step_by(2);
    let texts = literals_in(file.src, m, from, to);
    quotes.zip(texts).map(|(at, text)| (at, String::from_utf8_lossy(&text).into_owned())).find(|(_, text)| asks_for_paths(text))
}

/// Whether the error `text`, after the name of the command, asks for paths, shapes or rectangles and not for a
/// number of them.
fn asks_for_paths(text: &str) -> bool {
    let starts = |text: &str| text.starts_with("select ") || text.starts_with("no ");
    let said = if starts(text) { text } else { text.split_once(": ").map_or("", |(_, said)| said) };
    if !starts(said) {
        return false;
    }
    let words: Vec<&str> = said.split(|c: char| !c.is_alphanumeric() && c != '-').filter(|word| !word.is_empty()).collect();
    let named: Vec<&str> = words.iter().copied().take_while(|word| !ENDS.contains(word)).collect();
    let is_number = |word: &str| !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit());
    let is_count =
        |word: &&str| COUNTS.contains(word) || is_number(word) || word.split_once('-').is_some_and(|(start, end)| is_number(start) && is_number(end));
    (said.starts_with("select ") || words.contains(&"selected")) && named.iter().any(|word| KINDS.contains(word)) && !named.iter().any(is_count)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, Hit, counts_unchanged, finish, lint_file, touches};

    const MENU: &str = "crates/engine/src/cmd/docmenu.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "late-refusal").collect()
    }

    /// The row of Make Guides with the check `enabled`, and a run function that refuses with `text`.
    fn guides(enabled: &str, text: &str) -> String {
        format!(
            "pub fn specs() -> Vec<CommandSpec> {{\n    vec![\n        cmd!(\n            \"view.guides.make\",\n            \"Make Guides\",\n            [\"View\", \"Guides\"],\n            Some(\"Cmd+5\"),\n            \"{{}} turn the selected paths into guides\",\n            {enabled},\n            make_guides\n        ),\n    ]\n}}\n\nfn make_guides(s: &mut Session, _: &Value) -> Result<Value> {{\n    let label = \"Make Guides\";\n    Err(EngineError::Other(\"{text}\".into()))\n}}\n"
        )
    }

    #[test]
    fn a_row_that_is_on_for_art_its_function_refuses_is_reported() {
        for text in [
            "Make Guides: select paths",
            "Contour: select paths or shapes",
            "Convert to Shape: no rectangles or ellipses selected",
            "select a path that is neither locked nor hidden: text has no role",
            "select segments, or paths, to add points to",
            "select paths with dashed strokes to expand",
            "select paths with at least one dashed stroke",
            "select 4-sided shapes",
        ] {
            let notes: Vec<String> = hits_in(MENU, &guides("has_selection", text)).into_iter().map(|h| h.note).collect();
            assert_eq!(notes, [format!("is on for every selection, and `make_guides` refuses one without a path: \"{text}\"")]);
        }
        let qualified = guides("super::has_selection", "select paths");
        assert_eq!(hits_in(MENU, &qualified).len(), 1, "a check named with its module");
        let query = guides("has_selection", "select paths").replace("\"view.guides.make\"", "query \"view.guides.make\"");
        assert_eq!(hits_in(MENU, &query).len(), 1, "a query");
    }

    #[test]
    fn another_check_and_a_text_about_something_else_are_not_reported() {
        assert_eq!(hits_in(MENU, &guides("has_selected_path", "Make Guides: select paths")), []);
        for text in [
            "select two closed paths",
            "select 2 closed paths",
            "select two or three paths or compound paths",
            "select at most 500 paths",
            "select the objects to attach to the path",
            "select an image",
            "no such path",
            "the path has no anchors",
            "Make Guides",
        ] {
            assert_eq!(hits_in(MENU, &guides("has_selection", text)), [], "{text}");
        }
        let closure = guides("has_selection", "select paths").replace("make_guides\n        )", "|s, p| make_guides(s, p)\n        )");
        assert!(closure.contains("|s, p|"));
        assert_eq!(hits_in(MENU, &closure), [], "a closure");
    }

    #[test]
    fn numeric_ranges_are_selection_counts() {
        for text in ["select 2-3 paths", "Select Shapes: select 10-20 shapes", "no 2-3 paths selected"] {
            assert_eq!(hits_in(MENU, &guides("has_selection", text)), [], "{text}");
        }
    }

    #[test]
    fn only_the_commands_of_the_engine_that_ship_are_read() {
        let src = guides("has_selection", "select paths");
        assert_eq!(hits_in("crates/engine/src/cmd.rs", &src).len(), 1);
        for path in ["crates/engine/src/cmd/docmenu/tests.rs", "crates/ui-egui/src/menus.rs"] {
            assert_eq!(hits_in(path, &src), [], "{path}");
        }
        assert_eq!(hits_in(MENU, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), [], "a test module");
    }

    #[test]
    fn the_hit_covers_the_row_and_the_text_and_takes_a_reason() {
        let src = guides("has_selection", "select paths");
        let found = hits_in(MENU, &src);
        assert_eq!(found.iter().map(|h| (h.line, h.first, h.last, h.gates.clone())).collect::<Vec<_>>(), [(9, 3, 11, vec![17])]);
        assert!(counts_unchanged(&found[0]), "a row that starts to ship");
        assert!(touches(&found[0], Some(&[17].into())), "the text");
        assert!(!touches(&found[0], Some(&[16].into())), "another line of the function");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("late-refusal") && failed.contains("has_selected_path"), "{failed}");
        let allowed =
            src.replace("            has_selection", "            // test-lint: allow late-refusal it also takes type\n            has_selection");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(MENU, &allowed), []);
    }
}
