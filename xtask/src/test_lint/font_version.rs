//! The `font-version` rule: a test that expects two reads of a value to be equal, or to differ, when
//! the scan of the system's fonts can change it between them.
//!
//! The first use of the font database starts a scan on another thread, and each part it finishes
//! gives the database a new generation. `dock::body_version` and `layout_inputs` hold that number,
//! so `assert_eq!(body_version(&app, &ctx, panel), before)` fails when the scan ends between the two
//! reads, and an `assert_ne!` passes for the same reason. Hold `steady_fonts(FontDb::global())`
//! before the app is made.
//!
//! The rule reads `assert_eq!` calls whose operands are both a read of such a value: the call, a
//! local that starts as one, or a function or closure of the file that gives one. An `assert_ne!`
//! counts for `body_version` only: a test that changes the fonts itself says with `layout_inputs`
//! that it did. A test is not reported when it, or a function of its file that it calls, holds the
//! fonts or waits for them before the first read.

use std::cell::LazyCell;

use super::flow::{Callable, Source, Span, callables, called, locals, source, value_of, whole_call};
use super::{File, Hit, Rule, calls_at, macro_calls, norm};

/// The functions whose value holds the generation of the shared font database.
const READS: &[&str] = &["body_version", "layout_inputs", "shared_layout_inputs"];

/// The functions that hold the fonts, or wait for the scan to end, with the helpers of the test
/// modules that call `steady_fonts`.
const HOLDS: &[&str] = &["steady_fonts", "steady_layout_inputs", "steady_live_inputs", "families", "family_list", "ensure_catalog"];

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
            if first.0 == last.0 || first.1 != last.1 || !equal && first.1 != "body_version" {
                continue;
            }
            // Fonts held after the first read can have changed since it.
            if holds(file, &all, (t.open, first.0.min(last.0).max(t.open)), &mut vec![]) {
                continue;
            }
            let note = format!("two reads of `{}`, which the scan of the system's fonts can change between them", first.1);
            let mut hit = file.hit(a.at, Rule::FontVersion, &t.name, note);
            hit.last = file.lines.of(right.1);
            hit.gates.extend([first.0, last.0].map(|at| file.lines.of(at)));
            hits.push(hit);
        }
    }
    hits
}

/// Where the operand reads one of [`READS`], and which.
fn read(file: &File, all: &[Callable], span: Span, depth: usize) -> Option<(usize, &'static str)> {
    let m = &file.m;
    if depth > DEPTH {
        return None;
    }
    if let Some((at, name)) = whole_call(m, span) {
        if let Some(own) = READS.iter().find(|own| **own == name) {
            return Some((at, *own));
        }
        let [callee] = called(file, all, &name, at)[..] else { return None };
        // Each call of a function is a read of its own.
        return read(file, all, value_of(m, &all[callee])?, depth + 1).map(|(_, own)| (at, own));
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
    }
}
