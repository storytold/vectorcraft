//! The `font-version` rule: a test that expects two reads of a value to be equal, or to differ, when
//! the scan of the system's fonts can change it between them.
//!
//! The first use of the font database starts a scan on another thread, and each part it finishes
//! gives the database a new generation. `dock::body_version`, `control_version` and `layout_inputs`
//! hold that number, so `assert_eq!(body_version(&app, &ctx, panel), before)` fails when the scan ends
//! between the two reads, and an `assert_ne!` passes for the same reason. Hold
//! `steady_fonts(FontDb::global())` before the app is made.
//!
//! The rule reads `assert_eq!` calls whose operands are both a read of such a value: the call, a
//! local that starts as one, or a function or closure of the file that gives one. The value can be in
//! `Some(..)` or `Option::Some(..)`, taken out with `unwrap()` or `expect(..)`, or the last expression of
//! a plain block. An `assert_ne!` counts for the versions of a view only ([`VIEWS`]): a test that changes
//! the fonts itself says with `layout_inputs` that it did. A test is not reported when it, or a function
//! of its file that it calls, holds the fonts or waits for them before the first read.

use std::cell::LazyCell;

use super::flow::{Callable, Source, Span, callables, called, closure_body, is_some, locals, receiver, source, unborrowed, value_of, whole_call};
use super::{File, Hit, Rule, block_tail, calls_at, enclosing_open, macro_calls, matching, norm, skip_turbofish, skip_ws, split_args, words};

/// The functions whose value holds the generation of the shared font database.
const READS: &[&str] = &["body_version", "control_version", "layout_inputs", "shared_layout_inputs"];

/// Those of [`READS`] that say whether a view of the window runs again.
const VIEWS: &[&str] = &["body_version", "control_version"];

/// The functions that hold the fonts, or wait for the scan to end, with the helpers of the test
/// modules that call `steady_fonts`.
const HOLDS: &[&str] = &["steady_fonts", "steady_inputs", "steady_layout_inputs", "steady_live_inputs", "families", "family_list", "ensure_catalog"];

/// The functions that run the closure they get at each call and give its value.
const RUNS: &[&str] = &["in_language"];

/// How many locals and calls the rule follows from an operand.
const DEPTH: usize = 6;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let all = LazyCell::new(|| callables(m));
    let mut hits = vec![];
    for t in &file.tests {
        for a in macro_calls(&file.exec, t.open, t.close) {
            let equal = a.name.ends_with("assert_eq");
            let [left, right, ..] = a.args[..] else { continue };
            if !equal && !a.name.ends_with("assert_ne") {
                continue;
            }
            let (Some(first), Some(last)) = (read(file, &all, left, 0), read(file, &all, right, 0)) else { continue };
            // The same local on both sides is one read.
            if first.at == last.at || first.name != last.name || !equal && !VIEWS.contains(&first.name) {
                continue;
            }
            // Fonts held after the first read can have changed since it.
            if holds(file, &all, (t.open, first.at.min(last.at).max(t.open)), &mut vec![]) {
                continue;
            }
            let note = format!("two reads of `{}`, which the scan of the system's fonts can change between them", first.name);
            let mut hit = file.hit(a.at, Rule::FontVersion, &t.name, note);
            hit.last = file.lines.of(right.1);
            hit.gates.extend([first.call, first.at, last.call, last.at].map(|at| file.lines.of(at)));
            hits.push(hit);
        }
    }
    hits
}

/// A read of one of [`READS`].
struct Read {
    name: &'static str,
    /// What the test calls for it: the read itself, a function or closure of the file, or one of [`RUNS`].
    call: usize,
    /// Where the value is read: inside the callback for one of [`RUNS`], else at `call`.
    at: usize,
}

/// The read of one of [`READS`] that the operand gets its value from.
fn read(file: &File, all: &[Callable], span: Span, depth: usize) -> Option<Read> {
    let m = &file.m;
    if depth > DEPTH {
        return None;
    }
    // `{ version(app) }`
    let (from, to) = unborrowed(m, span);
    let span = block_tail(m, from, to);
    if let Some(value) = optional(m, span) {
        return read(file, all, value, depth + 1);
    }
    if let Some((at, name)) = whole_call(m, span) {
        if let Some(own) = READS.iter().find(|own| **own == name) {
            return Some(Read { name: own, call: at, at });
        }
        let (value, is_callback) = match called(file, all, &name, at)[..] {
            [callee] => (value_of(m, &all[callee])?, false),
            [] if RUNS.contains(&name.as_str()) => (callback(m, span)?, true),
            _ => return None,
        };
        let inner = read(file, all, value, depth + 1)?;
        if !(value.0..value.1).contains(&inner.at) {
            return Some(inner);
        }
        // Each call of a function of the file reads the value once more. A callback is a part of the code around the call.
        return Some(Read { name: inner.name, call: at, at: if is_callback { inner.at } else { at } });
    }
    let names = locals(m, span);
    let [(at, name)] = names.as_slice() else { return None };
    if norm(&m[span.0..span.1]).trim_start_matches(['&', '*']) != *name {
        return None;
    }
    match source(m, all, name, *at)? {
        Source::Let(value) => read(file, all, value, depth + 1),
        Source::Param(..) => None,
    }
}

/// The value in `Some(value)`, `value.unwrap()` or `value.expect(..)`, when that is the whole expression.
fn optional(m: &[u8], span: Span) -> Option<Span> {
    let (from, to) = unborrowed(m, span);
    let ends = |open: usize| matching(m, open).is_some_and(|close| close + 1 == to);
    // `calls_at` leaves `Some` out.
    if let Some(end) = words(m, b"Some", from, to).first().map(|at| at + "Some".len()).filter(|&end| is_some(&norm(&m[from..end]))) {
        let open = skip_turbofish(m, skip_ws(m, end));
        if m.get(open) == Some(&b'(') && ends(open) {
            // A comma can follow the value.
            return split_args(m, open + 1, to - 1).into_iter().next();
        }
    }
    let taken =
        |(at, name, method): &(usize, String, bool)| *method && matches!(name.as_str(), "unwrap" | "expect") && ends(skip_ws(m, at + name.len()));
    let (at, ..) = calls_at(m, from, to).into_iter().find(taken)?;
    Some(receiver(m, at)).filter(|value| value.0 == from)
}

/// The body of the closure that the call in `span` ends with: `in_language(lang, || version(app))`.
fn callback(m: &[u8], span: Span) -> Option<Span> {
    let (_, to) = unborrowed(m, span);
    let open = enclosing_open(m, to - 1)?;
    let last = split_args(m, open + 1, to - 1).into_iter().rfind(|&(from, end)| !m[from..end].trim_ascii().is_empty())?;
    Some((closure_body(m, last)?, last.1))
}

/// Whether the code in `span`, or a function of the file that it calls, calls one of [`HOLDS`].
/// `seen` holds the functions read so far.
fn holds(file: &File, all: &[Callable], (from, to): Span, seen: &mut Vec<usize>) -> bool {
    let m = &file.m;
    let calls = calls_at(m, from, to);
    if calls.iter().any(|(_, name, _)| HOLDS.contains(&name.as_str())) {
        return true;
    }
    let functions = calls.into_iter().filter(|(_, _, method)| !method);
    functions.flat_map(|(at, name, _)| called(file, all, &name, at)).any(|callee| {
        let new = !seen.contains(&callee);
        seen.push(callee);
        new && holds(file, all, all[callee].body, seen)
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "font-version").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    const BEFORE: &str = "let before = crate::dock::body_version(&app, &ctx, panel);\n";

    #[test]
    fn two_reads_are_found_and_reads_with_the_fonts_held_pass() {
        let same = format!("{BEFORE}assert_eq!(crate::dock::body_version(&app, &ctx, panel), before, \"{{panel}}\");");
        for (body, hits) in [
            (same.clone(), 1),
            (format!("{BEFORE}app.change();\nassert_ne!(body_version(&app, &ctx, panel), before);"), 1),
            (format!("{BEFORE}let after = body_version(&app, &ctx, panel);\nassert_eq!(before, after);"), 1),
            ("let version = || body_version(&app, &ctx, \"type\");\nlet before = version();\nassert_eq!(version(), before);".to_owned(), 1),
            ("let before = vectorcraft_text::layout_inputs();\ndraw();\nassert_eq!(vectorcraft_text::layout_inputs(), before);".to_owned(), 1),
            (format!("let _steady = vectorcraft_text::test_fonts::steady_fonts(FontDb::global());\nlet mut app = app();\n{same}"), 0),
            (format!("app.fonts.family_list();\n{same}"), 0),
            (format!("let _inputs = crate::testutil::steady_layout_inputs();\n{same}"), 0),
            // Frames of the app are no wait for the scan.
            (format!("settle(&mut app);\n{same}"), 1),
            (
                "let version = || -> u64 { body_version(&app, &ctx, \"type\") };\nlet before = version();\nassert_eq!(version(), before);".to_owned(),
                1,
            ),
            // The guard comes too late.
            (same.replace("assert_eq!", "let _steady = steady_fonts(FontDb::global());\nassert_eq!"), 1),
            (format!("{same}\nlet _steady = steady_fonts(FontDb::global());"), 1),
        ] {
            assert_eq!(in_test(&body), hits, "{body}");
        }
    }

    /// The Control bar's version is an `Option`: a test takes the first read out and wraps it again.
    #[test]
    fn a_version_in_an_option_is_read() {
        let test = |first: &str, compare: &str| format!("let before = super::control_version(&app, &ctx){first};\n{compare};");
        let equal = "assert_eq!(super::control_version(&app, &ctx), Some(before), \"{key}\")";
        let in_language =
            "let version = |lang| in_language(lang, || control_version(&app, &ctx).expect(\"a version\"));\nlet english = version(Lang::EN);\n";
        let has_version = "in_language(lang, || { control_version(&app, &ctx) }.is_some())";
        for (body, hits) in [
            (test(".expect(\"the slot has a version\")", equal), 1),
            (test(".unwrap()", equal), 1),
            (test("", "assert_eq!(super::control_version(&app, &ctx), before)"), 1),
            (test("", "assert_eq!(super::control_version(&app, &ctx).unwrap(), before.unwrap())"), 1),
            (test("", "assert_eq!(Some(control_version(&app, &ctx)).unwrap(), before)"), 1),
            (test(".unwrap()", "app.change();\nassert_ne!(super::control_version(&app, &ctx), Some(before))"), 1),
            (format!("let _steady = crate::testing::steady_inputs();\n{}", test(".unwrap()", equal)), 0),
            (test(".unwrap()", "assert_eq!(super::control_version(&app, &ctx), Some(7))"), 0),
            (test("", "assert_eq!(before.is_some(), true)"), 0),
            (test(".unwrap()", "assert_eq!(super::control_version(&app, &ctx), Some(before,))"), 1),
            (test(".unwrap()", "assert_eq!(super::control_version(&app, &ctx), Option::Some(before))"), 1),
            (test(".unwrap()", "assert_eq!(super::control_version(&app, &ctx), ::std::option::Option::Some::<u64>(before))"), 1),
            (test(".unwrap()", "assert_eq!(super::control_version(&app, &ctx), Option::Some(7))"), 0),
            // The value of a block is its last expression.
            (test(".unwrap()", "assert_eq!({ super::control_version(&app, &ctx) }.unwrap(), before)"), 1),
            (test(".unwrap()", "assert_eq!((super::control_version(&app, &ctx)).unwrap(), before)"), 1),
            (test("", "assert_eq!(&{ app.draw(); super::control_version(&app, &ctx) }, &before)"), 1),
            (test(".unwrap()", "assert_eq!({ super::control_version(&app, &ctx); 7 }, before)"), 0),
            (test(".unwrap()", "assert_eq!(if ready { super::control_version(&app, &ctx) } else { shown }.unwrap(), before)"), 0),
            (test("", "assert_eq!(in_language(lang, || before), before)"), 0),
            (test("", "let saved = || in_language(lang, || before);\nassert_eq!(saved(), before)"), 0),
            (format!("let before = {has_version};\nassert_eq!({has_version}, before);"), 0),
            // A function from outside the file runs the closure that reads the version.
            (format!("{in_language}assert_eq!(version(Lang::EN), english);"), 1),
            (format!("{in_language}assert_ne!(version(german), english);"), 1),
            (format!("let _steady = crate::testing::steady_inputs();\n{in_language}assert_eq!(version(Lang::EN), english);"), 0),
            (in_language.replace("control_version", "title_version") + "assert_eq!(version(Lang::EN), english);", 0),
            (in_language.replace("|| ", "|| { ").replace("\"))", "\") })") + "assert_eq!(version(Lang::EN), english);", 1),
            (test("", "assert_eq!(in_language(lang, || { app.draw(); super::control_version(&app, &ctx) }), before)"), 1),
            (in_language.replace("|| ", "move || ") + "assert_eq!(version(Lang::EN), english);", 1),
            (in_language.replace("|| ", "move || -> u64 { ").replace("\"))", "\") })") + "assert_eq!(version(Lang::EN), english);", 1),
            // A closure that another function gets does not have to run at each call.
            (in_language.replace("in_language(lang, ", "cell.get_or_init(") + "assert_eq!(version(Lang::EN), english);", 0),
            (in_language.replace("in_language(lang, ", "OnceLock::get_or_init(&cell, ") + "assert_eq!(version(Lang::EN), english);", 0),
        ] {
            assert_eq!(in_test(&body), hits, "{body}");
        }
    }

    #[test]
    fn a_wait_in_a_callback_counts_for_the_reads_after_it() {
        let read = "control_version(&app, &ctx)";
        let wait = "app.fonts.family_list();";
        for (first, second, hits) in [
            (format!("in_language(lang, || {{ {wait} {read} }})"), read.to_owned(), 0),
            (format!("in_language(lang, || {{ {wait} let version = {read}; version }})"), read.to_owned(), 0),
            (format!("in_language(lang, || in_language(other, || {{ {wait} {read} }}))"), read.to_owned(), 0),
            (format!("in_language(lang, || {{ app.draw(); {read} }})"), read.to_owned(), 1),
            // The wait comes after the first read.
            (format!("in_language(lang, || {{ let version = {read}; {wait} version }})"), read.to_owned(), 1),
            (read.to_owned(), format!("in_language(lang, || {{ {wait} {read} }})"), 1),
        ] {
            let body = format!("let before = {first};\nassert_eq!({second}, before);");
            assert_eq!(in_test(&body), hits, "{body}");
        }
    }

    #[test]
    fn other_values_pass() {
        for body in [
            // A test that changes the fonts says that it did.
            "let before = layout_inputs();\nadd_font();\nassert_ne!(layout_inputs(), before);",
            "let before = layout_inputs();\ndraw();\nif layout_inputs() != before {\n    return retry();\n}\nassert_eq!(drawn(), 1);",
            "let before = db.generation();\nassert_eq!(db.generation(), before);",
            "assert_eq!(body_version(&app, &ctx, panel), 7);",
            "let before = body_version(&app, &ctx, panel);\nassert_eq!(before, before.clone());",
            "for before in versions() {\n    assert_eq!(body_version(&app, &ctx, panel), before);\n}",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_function_of_the_file_can_hold_the_fonts() {
        let test = |app: &str| format!("#[test]\nfn t() {{\nlet app = {app}();\n{BEFORE}assert_eq!(body_version(&app, &ctx, panel), before);\n}}\n");
        let helpers = "fn plain() -> App {\n    App::new()\n}\nfn waited() -> App {\n    let app = plain();\n    app.fonts.family_list();\n    app\n}\n\
                       fn wrapped() -> App {\n    waited()\n}\n";
        for (app, count) in [("plain", 1), ("waited", 0), ("wrapped", 0), ("other", 1)] {
            assert_eq!(hits(&format!("{helpers}{}", test(app))).len(), count, "{app}");
        }
    }

    #[test]
    fn a_change_of_either_read_reports_it_and_a_reason_allows_it() {
        let src =
            format!("#[test]\nfn t() {{\n{BEFORE}app.show();\nassert_eq!(\n    crate::dock::body_version(&app, &ctx, panel),\n    before\n);\n}}\n");
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(5, "t")]);
        assert!(touches(&found[0], Some(&[3].into())), "the first read");
        assert!(touches(&found[0], Some(&[6].into())), "the second read");
        assert!(!touches(&found[0], Some(&[4].into())), "a line between");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("font-version") && failed.contains("steady_fonts"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow font-version the scan has ended\nassert_eq!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
        let callback = "#[test]\nfn t() {\nlet before = in_language(lang, || {\n    app.draw();\n    control_version(&app, &ctx)\n});\nassert_eq!(control_version(&app, &ctx), before);\n}\n";
        let found = hits(callback);
        let touched: Vec<usize> = (1..=8).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [3, 5, 7], "the call with the callback, the read in it and the assertion");
    }
}
