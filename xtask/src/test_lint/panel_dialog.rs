//! The `dialog-before-panel` rule: a dialog opened on an app before the app goes into the panel
//! fixture.
//!
//! `Panel::new(app, draw)` gives the app the fixture's own window. A dialog opened before that
//! belongs to the window the app had, so the fixture's frames can leave it out and a click finds
//! none of its controls. Make the panel first, open the dialog through `&mut panel.app()`, and draw
//! a frame.
//!
//! The rule reads a test that makes a fixture (`Panel::new`, `showing`, `measured` or `recording`)
//! from a local app and the drawing function `dialogs`. It reports the fixture when the last thing
//! the test does with the app before it is to open a dialog: a call of an `open` function of a
//! `dialogs` module, or of a function of the file whose name starts with `open` and which runs a
//! menu command (`menus::invoke`) or calls such an `open` function.
//!
//! A test that opens a dialog again through the fixture (`&mut panel.app()` handed to a function, or
//! `panel.app().run("ui.…")`) is not reported, and neither is one that does anything else with the
//! app after it opens the dialog, such as closing it.

use super::{File, Hit, Rule, TestFn, calls_at, is_ident, item_at, matching, norm, skip_ws, split_args, statement_start, words};

/// The fixture's constructors.
const FIXTURES: &[&str] = &["new", "showing", "measured", "recording"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.exec;
    let mut hits = vec![];
    for t in &file.tests {
        let calls = calls_at(m, t.open, t.close);
        for (at, name, method) in &calls {
            if *method || !FIXTURES.contains(&name.as_str()) || !path(m, *at).split("::").any(|part| part == "Panel") {
                continue;
            }
            let args = arguments(m, at + name.len());
            let [app, draw] = args.as_slice() else { continue };
            if !app.bytes().all(is_ident) || !(draw == "dialogs" || draw.ends_with("::dialogs")) {
                continue;
            }
            let Some((opened, (from, to))) = last_opened(file, t, &calls, app, *at) else { continue };
            if reopens(file, t, *at) {
                continue;
            }
            let line = file.lines.of(opened);
            let note = format!("the dialog opened on line {line} belongs to the window the app had before the panel");
            let mut hit = file.hit(*at, Rule::DialogBeforePanel, &t.name, note);
            hit.gates.push(line);
            // The function can be what changed.
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            // The arguments can be what changed.
            hit.last = matching(m, skip_ws(m, at + name.len())).map_or(hit.last, |close| file.lines.of(close));
            hits.push(hit);
        }
    }
    hits
}

/// The path before the name at `at` (`crate::dialogs::`), without whitespace.
fn path(m: &[u8], at: usize) -> String {
    let start = (0..at).rev().take_while(|&i| is_ident(m[i]) || m[i] == b':').last().unwrap_or(at);
    norm(&m[start..at])
}

/// The arguments, without whitespace, of the call whose name ends at `end`.
fn arguments(m: &[u8], end: usize) -> Vec<String> {
    let open = skip_ws(m, end);
    let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return vec![] };
    split_args(m, open + 1, close).into_iter().map(|(from, to)| norm(&m[from..to])).collect()
}

/// Where the test opens a dialog on `app`, when that is the last thing it does with it before `to`,
/// and the code that opens it: that call, or the body of the function it calls.
fn last_opened(file: &File, t: &TestFn, calls: &[(usize, String, bool)], app: &str, to: usize) -> Option<(usize, (usize, usize))> {
    let m = &file.exec;
    let used = *words(m, app.as_bytes(), t.open, to).last()?;
    let borrowed = format!("&mut{app}");
    let (at, name, _) = calls.iter().rfind(|(at, name, method)| {
        !method && *at < used && matching(m, skip_ws(m, at + name.len())).is_some_and(|close| used < close && close < to)
    })?;
    // A call inside a closure or a block may not run.
    if !arguments(m, at + name.len()).contains(&borrowed) || file.depths[*at] != file.depths[t.open] + 1 {
        return None;
    }
    let code = if is_open(m, *at, name) { (*at, *at) } else { opens_a_dialog(m, name)? };
    Some((*at, code))
}

/// Whether the call `name` at `at` is the `open` function of a `dialogs` module.
fn is_open(m: &[u8], at: usize, name: &str) -> bool {
    name.starts_with("open") && path(m, at).split("::").any(|part| part == "dialogs")
}

/// The body of the `open…` function `name` of the file, when it runs a menu command or opens a
/// dialog.
fn opens_a_dialog(m: &[u8], name: &str) -> Option<(usize, usize)> {
    if !name.starts_with("open") {
        return None;
    }
    let mut found = words(m, b"fn", 0, m.len()).into_iter().filter_map(|f| item_at(m, f)).filter(|(n, ..)| *n == name.as_bytes());
    let (_, _, open, close) = found.next()?;
    if found.next().is_some() {
        return None;
    }
    let opens = |at: usize, n: &str| is_open(m, at, n) || (n == "invoke" && path(m, at).ends_with("menus::"));
    calls_at(m, open, close).iter().any(|(at, n, method)| !method && opens(*at, n)).then_some((open, close))
}

/// Whether the test, after it makes the fixture at `at`, hands the fixture's app on to be changed or
/// runs a command of the interface (`ui.…`) on it, or keeps the fixture somewhere the rule cannot
/// follow.
fn reopens(file: &File, t: &TestFn, at: usize) -> bool {
    let m = &file.exec;
    let statement = norm(&m[statement_start(m, t.open, at)..at]);
    let Some(name) = statement.strip_prefix("letmut").or_else(|| statement.strip_prefix("let")).and_then(|s| s.split(['=', ':']).next()) else {
        return true;
    };
    let rest = file.src_norm((at, t.close));
    name.is_empty() || rest.contains(&format!("&mut{name}.app()")) || rest.contains(&format!("{name}.app().run(\"ui."))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dialog-before-panel").collect()
    }

    const HELPER: &str = "fn open_from_menu(app: &mut App) {\n    let (id, p) = item(app);\n    crate::menus::invoke(app, &id, p);\n}\n";

    fn in_test(body: &str) -> usize {
        hits(&format!("{HELPER}#[test]\nfn t() {{\n    let mut app = app();\n{body}\n    assert_eq!(shown(), 1);\n}}\n")).len()
    }

    #[test]
    fn a_dialog_opened_before_the_panel_is_found() {
        for body in [
            "open_from_menu(&mut app);\nlet mut panel = Panel::new(app, crate::tests::picks::dialogs);\npanel.click(\"Add\");",
            "crate::dialogs::compare_fonts::open(&mut app);\nlet panel = Panel::showing(app, dialogs);\npanel.frame();",
            "open_from_menu(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.app().run(\"shape.rectangle\", &json!({}));\np.click(\"Add\");",
            "app.select(1);\nopen_from_menu(&mut app);\nlet mut p = Panel::measured(\n    app,\n    dialogs,\n);\np.click(\"Add\");",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_dialog_the_panel_shows_passes() {
        for body in [
            // Opened in the panel.
            "let mut panel = Panel::new(app, dialogs);\nopen_from_menu(&mut panel.app());\npanel.frame();\npanel.click(\"Add\");",
            // Opened again there.
            "open_from_menu(&mut app);\nlet mut p = Panel::new(app, dialogs);\nopen_from_menu(&mut p.app());\np.click(\"Add\");",
            "open_from_menu(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.app().run(\"ui.dialog\", &json!({}));\np.click(\"Add\");",
            // Closed before the panel.
            "open_from_menu(&mut app);\ncancel(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");",
            "open_from_menu(&mut app);\napp.compare = None;\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");",
            // Another drawing function, which draws what the app holds.
            "open_from_menu(&mut app);\nlet mut p = Panel::new(app, |app, ui| app.panel(ui));\np.click(\"Add\");",
            // A function that opens no dialog.
            "open_document(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_change_of_either_line_reports_it_and_a_reason_allows_it() {
        let src = format!(
            "{HELPER}#[test]\nfn t() {{\n    let mut app = app();\n    open_from_menu(&mut app);\n    let n = 1;\n    \
             let mut p = Panel::new(app, dialogs);\n    assert_eq!(p.shown(), n);\n}}\n"
        );
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.note.contains("line 8"))).collect::<Vec<_>>(), [(10, true)]);
        assert!(touches(&found[0], Some(&[8].into())), "the line that opens it");
        assert!(touches(&found[0], Some(&[3].into())), "the menu command in the helper");
        assert!(!touches(&found[0], Some(&[9].into())), "a line between");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dialog-before-panel") && failed.contains("&mut panel.app()"), "{failed}");
        let allowed = src.replace("    let mut p", "    // test-lint: allow dialog-before-panel it draws in any window\n    let mut p");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
