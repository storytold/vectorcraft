//! The `path-word` rule: a word looked for in a status or an error that can also hold the path of
//! the test's folder.
//!
//! After a save the status is `Saved <folder>/Untitled-1.png`. `!status.contains("note")` then fails
//! when the temporary folder of the machine, or the checkout it is named after, has `note` in its
//! name. `status.contains("eps")` passes on the name of the folder `placed-eps`, whatever the rest
//! of the status says.
//!
//! In a test that makes a temporary folder (`temp_dir`, `TempDir::new`, `Folder::new`), itself or
//! through a function of its file, the rule reports in the condition of an `assert!`:
//!
//! - `!….status.contains("word")`, where the literal is one word that a folder's name can hold. A
//!   literal with a space or punctuation (`"with 1 note"`, `"note:"`) passes.
//! - `contains` on a status, a message or an error with a literal that the test's own folder name
//!   holds. Negated, it checks that the text gives no path away, and passes.

use super::reach::{Functions, run_code};
use super::{File, Hit, Rule, contains, enclosing_open, is_ident, literals_in, macro_calls, matching, skip_ws};

/// The calls that make a temporary folder, by function name, and by type for `new`.
const FOLDERS: [&str; 2] = ["temp_dir", "tempdir"];
const FOLDER_TYPES: [&[u8]; 3] = [b"TempDir::", b"Folder::", b"Dir::"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if file.tests.is_empty() || !contains(m, b".contains(") || ![&b"emp_dir"[..], b"empdir", b"empDir", b"Folder"].iter().any(|n| contains(m, n)) {
        return vec![];
    }
    let m = &run_code(m);
    let functions = Functions::of(m);
    let mut hits = vec![];
    for t in &file.tests {
        // The lines on which the test makes its folders, with the calls that lead there, and the
        // names it gives them.
        let (mut made, mut names) = (vec![], vec![]);
        for (body, path) in functions.paths((t.open, t.close)) {
            for call in functions.calls_in(body) {
                let typed = call.name == "new" && FOLDER_TYPES.iter().any(|ty| m[..call.at].ends_with(ty));
                if typed || FOLDERS.contains(&call.name.as_str()) {
                    let end = call.args.first().map_or(call.at, |&(_, to)| to);
                    made.extend(file.lines.of(call.at)..=file.lines.of(end));
                    made.extend(path.iter().map(|&at| file.lines.of(at)));
                    names.extend(literals_in(file.src, m, call.at, end));
                }
            }
        }
        if made.is_empty() {
            continue;
        }
        for assert in macro_calls(m, t.open, t.close).into_iter().filter(|call| matches!(call.name.as_str(), "assert" | "debug_assert")) {
            let Some(&condition) = assert.args.first() else { continue };
            for call in functions.calls_in(condition).iter().filter(|call| call.method && call.name == "contains" && call.args.len() == 1) {
                let Some((receiver, negated)) = receiver(m, call.at) else { continue };
                let (from, to) = call.args[0];
                let [word] = &literals_in(file.src, m, from, to)[..] else { continue };
                // The whole argument is the literal.
                if m[from..to].trim_ascii().first() != Some(&b'"') || m[from..to].trim_ascii().last() != Some(&b'"') || word.is_empty() {
                    continue;
                }
                let shown = String::from_utf8_lossy(word);
                let note = if !negated && MESSAGES.contains(&receiver) && names.iter().any(|name| contains(name, word)) {
                    format!("`{shown}` is part of the name of this test's folder, which `{receiver}` can hold")
                } else if negated && receiver == "status" && word.iter().all(|&c| is_ident(c) || c == b'-') {
                    format!("fails when the path in `status` holds `{shown}`, such as in the name of the temporary folder")
                } else {
                    continue;
                };
                let mut hit = file.hit(call.at, Rule::PathWord, &t.name, note);
                hit.gates.extend(file.lines.of(assert.at)..=file.lines.of(condition.1));
                // A folder, another name for it, or the helper that makes it can be what changed.
                hit.gates.extend(&made);
                hits.push(hit);
            }
        }
    }
    hits
}

/// What a status or an error is called.
const MESSAGES: [&str; 7] = ["status", "message", "msg", "error", "err", "e", "warning"];

/// The name of the value that the method at `at` is called on, and whether a `!` negates the call.
fn receiver(m: &[u8], at: usize) -> Option<(&str, bool)> {
    let mut end = m[..at].trim_ascii_end().strip_suffix(b".")?.trim_ascii_end().len();
    for view in [&b".to_string()"[..], b".as_str()", b".clone()", b"()"] {
        end = m[..end].strip_suffix(view).unwrap_or(&m[..end]).trim_ascii_end().len();
    }
    let word = |end: usize| m[..end].iter().rposition(|&c| !is_ident(c)).map_or(0, |p| p + 1);
    let start = word(end);
    // Back through `rig.app(0).ui.`, on one line or several.
    let mut path = start;
    while let Some(before) = m[..path].trim_ascii_end().strip_suffix(b".") {
        let mut end = before.trim_ascii_end().len();
        while end > 0 && matches!(m[end - 1], b')' | b']' | b'?') {
            end = if m[end - 1] == b'?' { end - 1 } else { enclosing_open(m, end - 1)? };
        }
        path = word(end);
    }
    let name = std::str::from_utf8(&m[start..end]).ok().filter(|name| !name.is_empty())?;
    // The `!` of a macro (`assert!(`) follows its name.
    let not = |before: &[u8]| before.strip_suffix(b"!").is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)));
    let before = m[..path].trim_ascii_end();
    // `!(status.contains("note"))`
    let group = before.strip_suffix(b"(").filter(|group| {
        let call = matching(m, skip_ws(m, at + "contains".len()));
        call.is_some_and(|call| matching(m, group.len()) == Some(skip_ws(m, call + 1)))
    });
    Some((name, not(before) != group.is_some_and(|group| not(group.trim_ascii_end()))))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// The line and note of each `path-word` hit of `src`.
    fn found(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "path-word").map(|h| (h.line, h.note)).collect()
    }

    /// A test that saves into its own folder and then makes `checks`.
    fn saved(checks: &str) -> String {
        format!("#[test]\nfn t() {{\n    let dir = vectorcraft_testkit::temp_dir(\"sfw-status\");\n    save(&mut app, &dir);\n    {checks}\n}}\n")
    }

    /// The status after the save is `Saved <folder>/Untitled-1.png`.
    #[test]
    fn a_word_that_the_temporary_path_can_hold_is_found() {
        let note = "fails when the path in `status` holds `note`, such as in the name of the temporary folder";
        assert_eq!(found(&saved("assert!(!desktop.ui.status.contains(\"note\"), \"{}\", desktop.ui.status);")), [(5, note.to_owned())]);
        for bad in [
            "assert!(ok && !status.contains(\"note\"));",
            "assert!(!app().ui.status.as_str().contains(\"skipped\"));",
            "assert!(!(status.contains(\"note\")));",
            "assert!(\n!rig\n.app(0)\n.ui\n.status\n.as_str()\n.contains(\"note\")\n);",
        ] {
            assert_eq!(found(&saved(bad)).len(), 1, "{bad}");
        }
        for fine in [
            "assert!(!(err.contains(\"sfw\")));",
            "assert!(!app.ui.status.contains(\"with 1 note\"));",
            "assert!(!app.ui.status.contains(\"note:\"));",
            "assert!(!app.ui.status.contains(word));",
            "assert!(app.ui.status.contains(\"note\"));",
            "assert!(rig.app().ui.status.contains(\"note\") && done);",
            "assert!(!svg.contains(\"note\"));",
            "assert_eq!(app.ui.status, \"Saved.\");",
            "assert!(app.ui.status.is_empty(), \"{}\", !status.contains(\"note\"));",
        ] {
            assert!(found(&saved(fine)).is_empty(), "{fine}");
        }
        let no_folder = saved("assert!(!app.ui.status.contains(\"note\"));").replace("vectorcraft_testkit::temp_dir(\"sfw-status\")", "7");
        assert!(found(&no_folder).is_empty(), "no path is written");
        let unmade = saved("assert!(!app.ui.status.contains(\"note\"));").replace("let dir = ", "let _dir = || ");
        assert!(found(&unmade).is_empty(), "nothing calls the closure that makes the folder");
    }

    #[test]
    fn a_word_of_the_tests_own_folder_name_is_found() {
        let note = "`sfw` is part of the name of this test's folder, which `err` can hold";
        assert_eq!(found(&saved("assert!(err.contains(\"sfw\"), \"{err}\");")), [(5, note.to_owned())]);
        let helper = "fn folder() -> Folder { Folder::new(\"eps-links\") }\n#[test]\nfn t() {\n    let dir = folder();\n    \
                      assert!(e.to_string().contains(\"links\"));\n    assert!(names.contains(\"links\"));\n}\n";
        assert_eq!(found(helper).iter().map(|h| h.0).collect::<Vec<_>>(), [5], "through a function of the file");
        for fine in [
            "assert!(err.contains(\"sfw is off\"));",
            "assert!(ok && !err.contains(\"sfw\"));",
            "assert!(list.contains(\"sfw\"));",
            "assert!(err.contains(\"\"));",
        ] {
            assert!(found(&saved(fine)).is_empty(), "{fine}");
        }
    }

    #[test]
    fn a_changed_condition_counts_and_a_reason_allows_it() {
        let src = saved("assert!(\n        ready\n            && !app.ui.status.contains(\"note\")\n    );");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "path-word").unwrap();
        assert_eq!((hit.line, touches(hit, Some(&[6].into())), touches(hit, Some(&[4].into()))), (7, true, false));
        assert!(touches(hit, Some(&[3].into())), "the line that makes the folder");
        let renamed = lint_file("crates/x/src/tests.rs", &saved("assert!(err.contains(\"sfw\"));"), &Ctx::default());
        let hit = renamed.iter().find(|h| h.rule.id() == "path-word").unwrap();
        assert_eq!((touches(hit, Some(&[3].into())), touches(hit, Some(&[4].into()))), (true, false), "a new name for the folder");
        let helpers = "fn plain() -> Folder { Folder::new(\"plain\") }\nfn links() -> Folder { Folder::new(\"eps-links\") }\nfn dir() -> Folder {\n    links()\n}\n\
                       #[test]\nfn t() {\n    let dir = dir();\n    save(&dir);\n    assert!(err.contains(\"links\"));\n}\n";
        let through = lint_file("crates/x/src/tests.rs", helpers, &Ctx::default());
        let hit = through.iter().find(|h| h.rule.id() == "path-word").unwrap();
        let touched: Vec<usize> = (1..=11).filter(|&line| touches(hit, Some(&[line].into()))).collect();
        assert_eq!(touched, [2, 4, 8, 10], "the folder, and each call that picks the helper that makes it");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("path-word") && failed.contains("whole"), "{failed}");
        let allowed =
            src.replace("            && !app", "            // test-lint: allow path-word this status never holds a path\n            && !app");
        assert!(found(&allowed).is_empty());
    }
}
