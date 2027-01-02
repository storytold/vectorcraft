//! The `replaced-window` rule: a test that gives its app a new window while a dialog is open.
//!
//! `background::with_jobs(&mut app, jobs)` and `background::threaded(&mut app)` install their jobs in a new
//! window context and give it to the app. The open dialogs stay in the old context, so
//!
//! ```text
//! crate::io::open_path(&mut app, &path).unwrap();
//! crate::tests_background::threaded(&mut app);
//! ```
//!
//! closes the Missing Links dialog that the file opened, and the test fails where it looks for the dialog.
//! `threaded_in_window` installs the jobs in the window that the app has. For other jobs, call `with_jobs`
//! before the dialog opens.
//!
//! The rule reports the two calls in a test when an earlier one gave the same app to [`OPENERS`] or to the
//! `open` of a dialog's module, in the test itself or in a function of the file that the test gives the app
//! or takes it from. Calls in different branches of the same `if` or arms of the same `match` are skipped, unless a
//! loop around them runs both for one app. A function whose name starts with `close` and that gets the app between the
//! two calls closes the dialog, so the rule reports nothing then. In an `if` or `else` whose condition does not mention
//! the app, that call may not run, and counts only with one in another block. The rule does not find a dialog that a
//! command (`app.run(…)`) or a function of another file opens. Another `threaded` or `with_jobs`, one that the file
//! does not take from a `background` module, is not reported.

use std::collections::HashSet;

use super::flow::{Callable, arguments, binding, callables, path_start};
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_block, enclosing_open, exclusive_execution, imports, let_pattern_end, matching, norm,
    statement_end, statement_start, words,
};

/// The functions that open a file in the app or show a dialog.
const OPENERS: &[&str] = &["open_path", "open_with_on", "open_dialog", "show_question"];

/// The calls that give the app another window.
const REPLACERS: &[&str] = &["threaded", "with_jobs"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.exec;
    if !contains(m, b"background") || !REPLACERS.iter().any(|name| contains(m, name.as_bytes())) {
        return vec![];
    }
    let all = callables(m);
    let helpers = opening_helpers(m, &all);
    let mut hits = vec![];
    for t in &file.tests {
        let calls = calls_at(m, t.open, t.close);
        for (at, name, _) in calls.iter().filter(|(at, name, method)| !method && REPLACERS.contains(&name.as_str()) && of_background(m, *at, name)) {
            let Some(app) = arguments(m, *at).first().map(|&(from, to)| norm(&m[from..to])) else { continue };
            let Some(app) = app.strip_prefix("&mut") else { continue };
            // A loop before this binding makes a new app each time.
            let made = binding(m, &all, app, *at).map_or(t.open, |(bound, _)| bound.max(t.open));
            let opened = calls.iter().find(|(opener, called, method)| {
                *opener < *at
                    && !method
                    && (opens(m, *opener, called) || helpers.contains(called))
                    && has_app(m, t.open, *opener, app)
                    && !exclusive_execution(m, made, &[*opener], &[*at], true)
                    && !bound_again(m, app, *opener, *at)
                    && !is_closed(m, &calls, t.open, (*opener, *at), app)
            });
            if let Some((opener, called, _)) = opened {
                let mut hit = file.hit(
                    *at,
                    Rule::ReplacedWindow,
                    &t.name,
                    format!("`{name}` gives the app a new window, without the dialogs that `{called}` opened"),
                );
                hit.gates = vec![file.lines.of(*opener)];
                hits.push(hit);
            }
        }
    }
    hits
}

/// The functions of the file, by name, that open a file or show a dialog, themselves or through another one.
fn opening_helpers(m: &[u8], all: &[Callable]) -> HashSet<String> {
    let mut found = HashSet::new();
    loop {
        let known = found.len();
        for f in all.iter().filter(|f| f.scope.is_none()) {
            let calls = calls_at(m, f.body.0, f.body.1);
            if calls.iter().any(|(at, name, method)| !method && (opens(m, *at, name) || found.contains(name))) {
                found.insert(f.name.clone());
            }
        }
        if found.len() == known {
            return found;
        }
    }
}

/// Whether the call of `name` at `at` is one of [`OPENERS`] or the `open` of a module in `dialogs`.
fn opens(m: &[u8], at: usize, name: &str) -> bool {
    OPENERS.contains(&name) || (name == "open" && m[path_start(m, at)..at].windows(b"dialogs::".len()).any(|part| part == b"dialogs::"))
}

/// Whether the call at `at` gets `app`, or gives its value to a `let` that binds `app`.
fn has_app(m: &[u8], open: usize, at: usize, app: &str) -> bool {
    let given = arguments(m, at).iter().any(|&(from, to)| norm(&m[from..to]).trim_start_matches("&mut").trim_start_matches('&') == app);
    let start = statement_start(m, open, at);
    let head = m[start..at].trim_ascii_start();
    let bound =
        || head.starts_with(b"let ") && head.iter().position(|&c| c == b'=').is_some_and(|end| !words(head, app.as_bytes(), 0, end).is_empty());
    given || bound()
}

/// Whether a function closes the dialog of `app` between the calls at `opener` and `at`. Two calls that may each not
/// run can be in the branches of one `if`, when they are in different blocks.
fn is_closed(m: &[u8], calls: &[(usize, String, bool)], open: usize, (opener, at): (usize, usize), app: &str) -> bool {
    let closers = calls
        .iter()
        .filter(|(closer, name, method)| (opener..at).contains(closer) && !method && name.starts_with("close") && has_app(m, open, *closer, app));
    let closers: Vec<usize> = closers.map(|&(closer, ..)| closer).collect();
    let blocks: HashSet<_> = closers.iter().map(|&closer| enclosing_block(m, closer).map(|(open, _)| open)).collect();
    blocks.len() > 1 || closers.iter().any(|&closer| !can_be_skipped(m, closer, (opener, at), app))
}

/// Whether the call at `closer` is in an `if` or `else` that may not run after `opener` and before `at`. A condition
/// that mentions `app` or takes a value apart asks whether there is something to close.
fn can_be_skipped(m: &[u8], closer: usize, (opener, at): (usize, usize), app: &str) -> bool {
    let mut inside = closer;
    while let Some((open, start)) = enclosing_block(m, inside) {
        // A block around one of the other two runs when that one does.
        if open < opener || matching(m, open).is_none_or(|close| close > at) {
            return false;
        }
        let head = &m[start..open];
        let has = |word: &[u8]| !words(head, word, 0, head.len()).is_empty();
        if (has(b"if") || has(b"else")) && !has(b"let") && !has(app.as_bytes()) {
            return true;
        }
        inside = open;
    }
    false
}

/// Whether a `let` between `from` and `at` gives the name `app` to another value that `at` uses.
fn bound_again(m: &[u8], app: &str, from: usize, at: usize) -> bool {
    words(m, b"let", from, at).into_iter().any(|bound| {
        let names_app = !words(m, app.as_bytes(), bound, let_pattern_end(m, bound + "let".len())).is_empty();
        names_app && enclosing_open(m, bound).and_then(|open| matching(m, open)).is_some_and(|close| close > at)
    })
}

/// Whether the call of `name` at `at` is the one of a `background` module: by its path, or by an import.
fn of_background(m: &[u8], at: usize, name: &str) -> bool {
    let path = norm(&m[path_start(m, at)..at]);
    if !path.is_empty() {
        return path.ends_with("background::");
    }
    imports(m).into_iter().any(|from| {
        let import = norm(&m[from..statement_end(m, from)]);
        let Some((_, names)) = import.split_once("background::") else { return false };
        names == "*" || !words(names.as_bytes(), name.as_bytes(), 0, names.len()).is_empty()
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/ui-egui/src/dialogs/x/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "replaced-window").collect()
    }

    const HELPERS: &str = "fn app_for(root: &Path) -> VectorcraftApp {\n    VectorcraftApp::new(Session::new(), services(root))\n}\n\nfn opened(app: &mut VectorcraftApp, root: &Path) {\n    app.run(\"file.close\", json!({})).unwrap();\n    crate::io::open_path(app, &at(root)).unwrap();\n}\n\nfn opened_app(root: &Path) -> (VectorcraftApp, PathBuf) {\n    let mut app = app_for(root);\n    opened(&mut app, root);\n    (app, root.to_path_buf())\n}\n\n";

    fn in_test(body: &str) -> usize {
        hits(&format!("{HELPERS}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_new_window_after_a_dialog_opened_is_reported() {
        for body in [
            "let mut app = app_for(&root);\nopened(&mut app, &root);\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nif ready { opened(&mut app, &root); }\ncrate::tests_background::threaded(&mut app);",
            "let (mut app, dir) = opened_app(&root);\ncrate::tests_background::threaded(&mut app);",
            "for all in [false, true] {\n    let (mut app, dir) = opened_app(&root);\n    crate::tests::background::with_jobs(&mut app, held.clone());\n}",
            "let mut app = app_for(&root);\ncrate::io::open_path(&mut app, &path).unwrap();\nuse crate::tests::background::{Gate, threaded};\nthreaded(&mut app);",
            "let mut app = app_for(&root);\ncrate::dialogs::missing_links::open(&mut app).unwrap();\nsuper::background::threaded(&mut app);",
            // The other app is gone.
            "let (mut app, dir) = opened_app(&root);\n{\n    let mut app = app_for(&root);\n}\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\ncrate::tests::background::with_jobs(&mut app, Arc::new(InlineJobs));",
            // The two branches run one after the other for one app.
            "let mut app = app_for(&root);\nfor first in [true, false] {\n    if first { show_question(&mut app); } else { crate::tests_background::threaded(&mut app); }\n}",
            "let mut app = app_for(&root);\nfor first in [true, false] {\n    match first { true => show_question(&mut app), false => crate::tests_background::threaded(&mut app), };\n}",
            // The dialog may stay open.
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\nif should_close { close_shown(&mut app, id); }\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\nif should_close { close_shown(&mut app, id); close_now(&mut app); }\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\nif kept { other(); } else { close_shown(&mut app, id); }\ncrate::tests_background::threaded(&mut app);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_window_that_loses_no_dialog_is_not_reported() {
        for body in [
            // Before the dialog.
            "let mut app = app_for(&root);\ncrate::tests_background::threaded(&mut app);\nopened(&mut app, &root);",
            "let mut app = app_for(&root);\nif ready { opened(&mut app, &root); } else if later { other(); } else { crate::tests_background::threaded(&mut app); }",
            "let mut app = app_for(&root);\nmatch ready { true => opened(&mut app, &root), false => crate::tests_background::threaded(&mut app), }",
            // In the window that the app has.
            "let (mut app, dir) = opened_app(&root);\ncrate::tests_background::threaded_in_window(&mut app);",
            // Another app.
            "let (mut first, dir) = opened_app(&root);\nlet mut app = app_for(&root);\ncrate::tests_background::threaded(&mut app);",
            "let (mut app, dir) = opened_app(&root);\nlet mut app = app_for(&root);\ncrate::tests_background::threaded(&mut app);",
            // The dialog is closed again.
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\nclose_shown(&mut app, id);\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\n{ close_shown(&mut app, id); }\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nshow_question(&mut app);\nif let Some(id) = shown(&app) { close_shown(&mut app, id); }\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nif ready { let id = show_question(&mut app); close_shown(&mut app, id); }\ncrate::tests_background::threaded(&mut app);",
            "let mut app = app_for(&root);\nlet id = show_question(&mut app);\nif quick { close_now(&mut app); } else { close_shown(&mut app, id); }\ncrate::tests_background::threaded(&mut app);",
            // Each time around the loop has an app of its own.
            "for first in [true, false] {\n    let mut app = app_for(&root);\n    if first { show_question(&mut app); } else { crate::tests_background::threaded(&mut app); }\n}",
            // Nothing opened.
            "let mut app = app_for(&root);\napp.run(\"file.new\", json!({})).unwrap();\ncrate::tests_background::threaded(&mut app);",
            // Another function of the name.
            "let (mut app, background) = opened_app(&root);\nwith_jobs(&mut app, held.clone());",
            "let (mut app, background) = opened_app(&root);\nlet source = RecentPreviews::with_jobs(&mut app, jobs.clone());",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn the_hit_is_the_call_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\n    let mut app = app();\n    crate::io::open_path(&mut app, &path).unwrap();\n\n    crate::tests_background::threaded(&mut app);\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(6, "t", "`threaded` gives the app a new window, without the dialogs that `open_path` opened")]);
        for line in [4, 6] {
            assert!(touches(&found[0], Some(&[line].into())), "line {line}: the file opened or the new window");
        }
        assert!(!touches(&found[0], Some(&[3].into())), "the line above both");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("replaced-window") && failed.contains("threaded_in_window"), "{failed}");
        let allowed = src
            .replace("    crate::tests_background", "    // test-lint: allow replaced-window the file opens no dialog\n    crate::tests_background");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
