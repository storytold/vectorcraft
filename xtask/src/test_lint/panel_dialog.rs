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
//! app after it opens the dialog, such as closing it. Another fixture of the same name does not
//! count. The body of a closure counts only when the test runs the closure, that of a function
//! declared inside another one only when something calls it, and an opener behind a condition is not
//! reported.

use std::cell::LazyCell;

use super::reach::run_code;
use super::{
    File, Hit, Rule, TestFn, call_name_end, calls_at, closure_bodies, enclosing_block, enclosing_open, inline_module_blocks, is_ident, item_at,
    let_pattern_end, matching, norm, runs_with_assertion_within, shadow_binding, skip_ws, split_args, statement_end, statement_start, words,
};

/// The fixture's constructors.
const FIXTURES: &[&str] = &["new", "showing", "measured", "recording"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.exec;
    // The functions a test declares are blank in `exec`.
    let run = LazyCell::new(|| run_code(&file.m));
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
            let Some((opened, (from, to))) = last_opened(file, &run, t, &calls, app, *at) else { continue };
            if reopens(file, t, *at) {
                continue;
            }
            let line = file.lines.of(opened);
            let note = format!("the dialog opened on line {line} belongs to the window the app had before the panel");
            let mut hit = file.hit(*at, Rule::DialogBeforePanel, &t.name, note);
            hit.gates.push(line);
            hit.gates.extend(closure_uses(file, t, opened, *at));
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
/// and the code that opens it: that call, or the body of the function it calls, read in `run`.
fn last_opened(file: &File, run: &[u8], t: &TestFn, calls: &[(usize, String, bool)], app: &str, to: usize) -> Option<(usize, (usize, usize))> {
    let m = &file.exec;
    let start = t.open + 1;
    let body = &m[start..t.close];
    let bound = shadow_binding(body, app, to - start);
    // Code that cannot run, such as the body of a closure the test drops, does nothing with the app,
    // and neither does code that names another local `app` or binds one.
    let binds = |used: usize| {
        let before = m[..used].trim_ascii_end();
        before.strip_suffix(b"mut").unwrap_or(before).trim_ascii_end().ends_with(b"let")
    };
    let used = words(m, app.as_bytes(), start, to).into_iter().rfind(|&used| {
        !binds(used) && shadow_binding(body, app, used - start) == bound && runs_with_assertion_within(m, start, to, used, &[], true)
    })?;
    let borrowed = format!("&mut{app}");
    let (at, name, _) = calls.iter().rfind(|(at, name, method)| {
        !method && *at < used && matching(m, skip_ws(m, at + name.len())).is_some_and(|close| used < close && close < to)
    })?;
    // A call inside a block with a condition, such as the body of an `if`, may not run. Neither may
    // one inside a closure that the test does not call itself: one it keeps in a field, or one that
    // is an argument (`kind.map(|k| { … })`).
    let argument = |body: usize| enclosing_open(m, body).is_some_and(|open| m[open] == b'(' && call_name_end(m, start, open).is_some());
    if !arguments(m, at + name.len()).contains(&borrowed)
        || closure_bodies(m, start, to).iter().any(|(body, sites)| body.contains(at) && (sites.is_none() || argument(*body.start())))
        || !runs_with_assertion_within(m, start, to, *at, &[], false)
    {
        return None;
    }
    let code = if is_open(m, *at, name) { (*at, *at) } else { opens_a_dialog(run, *at, name)? };
    Some((*at, code))
}

/// Whether the call `name` at `at` is the `open` function of a `dialogs` module.
fn is_open(m: &[u8], at: usize, name: &str) -> bool {
    name.starts_with("open") && path(m, at).split("::").any(|part| part == "dialogs")
}

/// The one function of the file that the call of `name` at `call` can name, as the offsets of its
/// `fn` and its braces. A name without a path can come from any module of the file, or from a block
/// around the call. One with `self::` or `super::` names a function of that inline module, and any
/// other path is not followed. A function of an `impl` or a `trait` needs its type before the name.
pub(super) fn called_fn(m: &[u8], call: usize, name: &str) -> Option<(usize, usize, usize)> {
    let path = path(m, call);
    let rest = path.strip_prefix("self::").unwrap_or(&path);
    let up = rest.matches("super::").count();
    if rest.len() != up * "super::".len() {
        return None;
    }
    let mut module = inline_module_blocks(m, call);
    module.truncate(module.len().checked_sub(up)?);
    let mut found = words(m, b"fn", 0, m.len()).into_iter().filter_map(|f| {
        let (_, _, open, close) = item_at(m, f).filter(|(n, ..)| *n == name.as_bytes())?;
        let modules = inline_module_blocks(m, f);
        let block = enclosing_block(m, f).map(|(block, _)| block);
        let in_module = block == modules.last().map(|(module, _)| *module);
        let around_call = block.is_some_and(|block| block < call && matching(m, block).is_some_and(|end| call < end));
        let named = if path.is_empty() { in_module || around_call } else { in_module && modules == module };
        named.then_some((f, open, close))
    });
    found.next().filter(|_| found.next().is_none())
}

/// The body of the `open…` function `name` of the file that the call at `call` names, when it runs
/// a menu command or opens a dialog.
fn opens_a_dialog(m: &[u8], call: usize, name: &str) -> Option<(usize, usize)> {
    let (_, open, close) = called_fn(m, call, name).filter(|_| name.starts_with("open"))?;
    let opens = |at: usize, n: &str| is_open(m, at, n) || (n == "invoke" && path(m, at).ends_with("menus::"));
    let runs = |at: usize| runs_with_assertion_within(m, open + 1, close, at, &[], true);
    calls_at(m, open, close).iter().any(|(at, n, method)| !method && opens(*at, n) && runs(*at)).then_some((open, close))
}

/// The name that a `let` statement without whitespace binds.
fn let_name(statement: &str) -> Option<&str> {
    statement.strip_prefix("letmut").or_else(|| statement.strip_prefix("let"))?.split(['=', ':']).next()
}

/// The lines before `to` that run the closures whose bodies hold the call at `at`.
fn closure_uses(file: &File, t: &TestFn, at: usize, to: usize) -> Vec<usize> {
    let around = closure_bodies(&file.exec, t.open + 1, to).into_iter().filter(|(body, _)| body.contains(&at));
    around.filter_map(|(_, sites)| sites).flatten().map(|site| file.lines.of(site)).collect()
}

/// Whether `value`, the rest of a `let` statement from its `=` and without whitespace, is one call of
/// a fixture's constructor (`=Panel::new(second(),dialogs)`).
fn makes_fixture(value: &str) -> bool {
    let value = value.trim_start_matches('=');
    let value = value.strip_prefix("&mut").unwrap_or(value);
    let Some((path, _)) = value.split_once('(') else { return false };
    let Some((ty, constructor)) = path.rsplit_once("::") else { return false };
    let named = ty.bytes().all(|c| is_ident(c) || c == b':') && ty.split("::").any(|part| part == "Panel");
    named && FIXTURES.contains(&constructor) && matching(value.as_bytes(), path.len()) == Some(value.len() - 1)
}

/// Whether the test, after it makes the fixture at `at`, hands the fixture's app on to be changed or
/// runs a command of the interface (`ui.…`) on it, or keeps the fixture somewhere the rule cannot
/// follow. Code that the test cannot run, such as the body of a closure it drops, does neither.
fn reopens(file: &File, t: &TestFn, at: usize) -> bool {
    let m = &file.exec;
    let first = statement_start(m, t.open, at);
    let statement = norm(&m[first..at]);
    let Some(name) = let_name(&statement) else { return true };
    let start = t.open + 1;
    let body = &m[start..t.close];
    // A `let` that makes another fixture under this name. Any other binding of the name, such as a
    // closure's parameter, `let p: &mut Panel = &mut p;` or `let p = if reuse { saved } else { … };`,
    // can stand for this fixture.
    let another = |used: usize| {
        let bound = shadow_binding(body, name, used - start).filter(|&bound| start + bound != skip_ws(m, first));
        bound.is_some_and(|bound| {
            let made = &m[start + bound..statement_end(m, start + bound)];
            let value = &made[let_pattern_end(made, 0)..];
            made.starts_with(b"let") && makes_fixture(&norm(value)) && words(value, name.as_bytes(), 0, value.len()).is_empty()
        })
    };
    name.is_empty()
        || words(m, name.as_bytes(), at, t.close).into_iter().any(|used| {
            if another(used) {
                return false;
            }
            let lent = m[..used].trim_ascii_end().strip_suffix(b"mut").is_some_and(|before| before.trim_ascii_end().ends_with(b"&"));
            let rest = file.src_norm((used, statement_end(m, used).min(t.close)));
            let Some(rest) = rest.strip_prefix(name) else { return false };
            (lent && rest.starts_with(".app()") || rest.starts_with(".app().run(\"ui."))
                && runs_with_assertion_within(m, t.open + 1, t.close, used, &[], true)
        })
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
    fn a_closure_opens_a_dialog_only_when_the_test_runs_it() {
        let panel = "let mut p = Panel::new(app, dialogs);";
        for (body, hits) in [
            // Before the panel.
            (format!("let later = || open_from_menu(&mut app);\ndrop(later);\n{panel}\np.click(\"Add\");"), 0),
            (format!("let mut now = || open_from_menu(&mut app);\nnow();\n{panel}\np.click(\"Add\");"), 1),
            (format!("let mut now = || {{\n    open_from_menu(&mut app);\n}};\nnow();\n{panel}\np.click(\"Add\");"), 1),
            (format!("let later = || {{\n    open_from_menu(&mut app);\n}};\ndrop(later);\n{panel}\np.click(\"Add\");"), 0),
            (format!("open_from_menu(&mut app);\nlet later = || open_from_menu(&mut app);\ndrop(later);\n{panel}\np.click(\"Add\");"), 1),
            (format!("open_from_menu(&mut app);\nlet later = || cancel(&mut app);\ndrop(later);\n{panel}\np.click(\"Add\");"), 1),
            (format!("open_from_menu(&mut app);\nlet mut now = || cancel(&mut app);\nnow();\n{panel}\np.click(\"Add\");"), 0),
            // In the panel.
            (format!("open_from_menu(&mut app);\n{panel}\nlet _ = || open_from_menu(&mut p.app());\np.click(\"Add\");"), 1),
            (format!("open_from_menu(&mut app);\n{panel}\nlet later = || open_from_menu(&mut p.app());\ndrop(later);\np.click(\"Add\");"), 1),
            (format!("open_from_menu(&mut app);\n{panel}\nlet later = || p.app().run(\"ui.dialog\", &q);\ndrop(later);\np.click(\"Add\");"), 1),
            (format!("open_from_menu(&mut app);\n{panel}\nlet mut now = || open_from_menu(&mut p.app());\nnow();\np.click(\"Add\");"), 0),
            (format!("open_from_menu(&mut app);\n{panel}\nrepeat(2, || open_from_menu(&mut p.app()));\np.click(\"Add\");"), 0),
        ] {
            assert_eq!(in_test(&body), hits, "{body}");
        }
        let test = "#[test]\nfn t() {\nlet mut app = app();\nopen_later(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");\n}\n";
        for (body, count) in [("crate::menus::invoke(app, &id, p);", 1), ("let later = || crate::menus::invoke(app, &id, p);\ndrop(later);", 0)] {
            assert_eq!(hits(&format!("fn open_later(app: &mut App) {{\n{body}\n}}\n{test}")).len(), count, "{body}");
        }
    }

    #[test]
    fn a_block_counts_when_it_always_runs_and_names_the_same_app() {
        for (opens, hits) in [
            ("{\n    open_from_menu(&mut app);\n}", 1),
            ("if wide {\n    open_from_menu(&mut app);\n}", 0),
            ("match kind {\n    Kind::Wide => open_from_menu(&mut app),\n    _ => {}\n}", 0),
            ("kind.map(|k| {\n    open_from_menu(&mut app);\n});", 0),
            ("kinds.iter().for_each(|k| {\n    open_from_menu(&mut app);\n});", 0),
            ("repeat(times, || {\n    open_from_menu(&mut app);\n});", 0),
            ("let hooks = Hooks { on: |k| {\n    open_from_menu(&mut app);\n} };\ndrop(hooks);", 0),
            ("register!(|k| {\n    open_from_menu(&mut app);\n});", 0),
            ("(|| {\n    open_from_menu(&mut app);\n})();", 1),
            ("wait(open_from_menu(&mut app));", 1),
            ("{\n    let mut app = second();\n    open_from_menu(&mut app);\n}", 0),
            ("open_from_menu(&mut app);\n{\n    let mut app = second();\n    cancel(&mut app);\n}", 1),
            ("open_from_menu(&mut app);\nlet mut app = second();", 0),
        ] {
            assert_eq!(in_test(&format!("{opens}\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");")), hits, "{opens}");
        }
    }

    #[test]
    fn another_panel_of_the_same_name_does_not_open_the_dialog_again() {
        let opened = "open_from_menu(&mut app);\nlet mut p = Panel::new(app, dialogs);";
        for (after, hits) in [
            ("{\n    let mut p = Panel::new(second(), dialogs);\n    open_from_menu(&mut p.app());\n}", 1),
            ("{\n    let mut p = Panel::new(second(), dialogs);\n    p.app().run(\"ui.dialog\", &q);\n}", 1),
            ("{\n    let mut p = Panel::new(second(), dialogs);\n    p.frame();\n}\nopen_from_menu(&mut p.app());", 0),
            ("{\n    let p = &mut fixtures::Panel::showing(second(), dialogs);\n    open_from_menu(&mut p.app());\n}", 1),
            // This can be the same panel.
            ("let saved = p;\nlet mut p = if reuse { saved } else { Panel::new(second(), dialogs) };\nopen_from_menu(&mut p.app());", 0),
            ("let saved = p;\nlet mut p = Panel::new(second(), dialogs).or(saved);\nopen_from_menu(&mut p.app());", 0),
            ("let saved = p;\nlet mut p = Panel::from(saved);\nopen_from_menu(&mut p.app());", 0),
            // The same panel under a binding of its own.
            ("{\n    let p = &mut p;\n    open_from_menu(&mut p.app());\n}", 0),
            ("{\n    let p: &mut Panel = &mut p;\n    open_from_menu(&mut p.app());\n}", 0),
            ("with(&mut p, |p| open_from_menu(&mut p.app()));", 0),
        ] {
            assert_eq!(in_test(&format!("{opened}\n{after}\np.click(\"Add\");")), hits, "{after}");
        }
    }

    #[test]
    fn a_function_declared_in_a_function_opens_a_dialog_when_it_is_called() {
        let rest = "let mut p = Panel::new(app, dialogs);\np.click(\"Add\");\n}\n";
        let own = HELPER.replace("open_from_menu", "open_here");
        for opens in [format!("{own}open_here(&mut app);"), format!("open_here(&mut app);\n{own}")] {
            assert_eq!(hits(&format!("#[test]\nfn t() {{\nlet mut app = app();\n{opens}\n{rest}")).len(), 1, "{opens}");
        }
        assert_eq!(hits(&format!("#[test]\nfn t() {{\nlet mut app = app();\n{own}{rest}")).len(), 0, "declared and not called");
        for (inner, count) in [("", 0), ("later(app);\n", 1)] {
            let helper = format!(
                "fn open_document(app: &mut App) {{\nfn later(app: &mut App) {{\ncrate::menus::invoke(app, &id, p);\n}}\napp.load();\n{inner}}}\n"
            );
            let test = format!("#[test]\nfn t() {{\nlet mut app = app();\nopen_document(&mut app);\n{rest}");
            assert_eq!(hits(&format!("{helper}{test}")).len(), count, "{inner}");
        }
    }

    #[test]
    fn a_function_of_a_type_is_not_the_one_a_path_or_a_name_calls() {
        let test = |call: &str| {
            format!("#[test]\nfn t() {{\nlet mut app = app();\n{call}(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");\n}}\n")
        };
        for call in ["open_from_menu", "self::open_from_menu"] {
            let test = test(call);
            assert_eq!(hits(&format!("{HELPER}{test}")).len(), 1, "{call}");
            assert_eq!(hits(&format!("{HELPER}impl App {{\n{HELPER}}}\n{test}")).len(), 1, "{call}: the function beside it is the one");
            for around in ["impl App", "trait Menus", "fn other()"] {
                assert_eq!(hits(&format!("{around} {{\n{HELPER}}}\n{test}")).len(), 0, "{call}: {around}");
            }
        }
    }

    #[test]
    fn a_path_to_another_file_is_not_followed() {
        for (path, hits) in [("self::", 1), ("super::", 0), ("other::", 0)] {
            assert_eq!(
                in_test(&format!("{path}open_from_menu(&mut app);\nlet mut p = Panel::new(app, dialogs);\np.click(\"Add\");")),
                hits,
                "{path}"
            );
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
        let run = hits(&src.replace("    open_from_menu(&mut app);", "    let mut now = || open_from_menu(&mut app);\n    now();"));
        assert_eq!(run.len(), 1);
        assert!(touches(&run[0], Some(&[9].into())), "the line that runs the closure");
        assert!(!touches(&run[0], Some(&[10].into())), "a line after it");
        let run =
            hits(&src.replace("    open_from_menu(&mut app);", "    let mut now = || {\n        open_from_menu(&mut app);\n    };\n    now();"));
        assert_eq!(run.len(), 1);
        assert!(touches(&run[0], Some(&[11].into())), "the line that runs the closure with braces");
        assert!(!touches(&run[0], Some(&[12].into())), "a line after it");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dialog-before-panel") && failed.contains("&mut panel.app()"), "{failed}");
        let allowed = src.replace("    let mut p", "    // test-lint: allow dialog-before-panel it draws in any window\n    let mut p");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
