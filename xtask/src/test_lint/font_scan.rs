//! The `font-scan` rule: a test that counts how often the app builds its menus or runs its docked
//! panels while the scan of the installed fonts can still end.
//!
//! The app starts that scan in the background. When it ends, the fonts' generation changes, and the
//! menus and the docked panels, whose keys hold that generation, are built once more. A test that
//! counts builds gets one too many when the scan ends between its two readings, and a test that
//! asks for a build passes without the change it is about. A process of its own does not help: the
//! scan runs there too.
//!
//! The rule reads the tests that read `menus.rebuilds`, `menus.tree_builds` or `dock_runs()`,
//! themselves or through a function of the test code of their file that they call. It reports one
//! when, up to the first count, neither the test nor any function or method of the file with a name
//! that it calls, itself or through another one, waits for the scan:
//! `FontDb::global().family_list()` or another call that lists the installed families.
//!
//! A test that calls a function of another file with `settle` or `steady` in its name
//! (`settled_app()`) is not reported.

use super::document_date::{Code, Source};
use super::{File, Hit, Rule, calls_at, contains, enclosing_open, in_regions, is_ident, norm, statement_end, statement_start, words};

/// Calls that wait until the installed fonts are read.
const WAITS: &[&str] = &["family_list", "families", "listed_families"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !COUNTS.iter().any(|(name, _)| contains(&file.m, name.as_bytes())) {
        return vec![];
    }
    let Some(source) = Source::new(file) else { return vec![] };
    let mut hits = vec![];
    for t in &file.tests {
        let test = Code { params: (t.open, t.open), body: (t.open + 1, t.close) };
        let own = counts(&source, test).map(|at| (at, at));
        let called = calls_at(source.m, test.body.0, test.body.1).into_iter().filter(|(_, _, method)| !method).find_map(|(at, name, _)| {
            let [(helper, _)] = source.functions.get(&name)?[..] else { return None };
            in_regions(&file.regions, helper.body.0).then(|| counts(&source, helper)).flatten().map(|inner| (at, inner))
        });
        let Some((at, inner)) = own.into_iter().chain(called).min() else { continue };
        let to = if source.in_closure(test, at) { first_call(source.m, test, at).unwrap_or(t.close) } else { at };
        let to = statement_end(source.m, to).min(t.close);
        let before = Code { body: (test.body.0, to), ..test };
        let run = reached(&source, before, inner);
        if run.iter().any(|&code| waits(&source, code)) {
            continue;
        }
        let note = "counts builds that the end of the installed-font scan adds to".to_owned();
        let mut hit = file.hit(at, Rule::FontScan, &t.name, note);
        // A change to any function that runs up to the count can take the wait out.
        let places: Vec<usize> = run.iter().map(|code| code.body.0).chain([inner]).collect();
        hit.gates = source.gates(file, t, places.iter());
        hits.push(hit);
    }
    hits
}

/// The counters: a field of the menus, or a function without arguments.
const COUNTS: &[(&str, &str)] = &[("rebuilds", "menus.rebuilds"), ("tree_builds", "menus.tree_builds"), ("dock_runs", "dock_runs()")];

/// The first place where `code` reads a counter.
fn counts(source: &Source, code: Code) -> Option<usize> {
    let m = source.m;
    COUNTS
        .iter()
        .flat_map(|(name, read)| {
            words(m, name.as_bytes(), code.body.0, code.body.1).into_iter().filter(move |&at| {
                let (from, to) = (statement_start(m, code.body.0, at), statement_end(m, at).min(code.body.1));
                let (before, after) = read.split_at(read.find(name).unwrap_or(0));
                norm(&m[from..at]).ends_with(before) && norm(&m[at..to]).starts_with(after)
            })
        })
        .min()
}

/// Where `test` first uses the local with the closure that `at` is in.
fn first_call(m: &[u8], test: Code, at: usize) -> Option<usize> {
    let (start, end) = words(m, b"let", test.body.0, at).into_iter().map(|start| (start, statement_end(m, start))).find(|&(_, end)| at < end)?;
    let name = m[start + "let".len()..].trim_ascii_start();
    let name = name.strip_prefix(b"mut ").unwrap_or(name);
    let name = &name[..name.iter().take_while(|&&c| is_ident(c)).count()];
    words(m, name, end, test.body.1).first().copied()
}

/// `test` and the functions and methods of the file that can run in it: those with a name that it
/// calls, itself or through another one, up to the `count`. `App::new()` runs no `new` of another
/// type.
fn reached(source: &Source, test: Code, count: usize) -> Vec<Code> {
    let m = source.m;
    let mut found = vec![test];
    let mut next = 0;
    while let Some(&code) = found.get(next) {
        next += 1;
        for (at, name, _) in calls_at(m, code.body.0, code.body.1) {
            let head = m[..at].trim_ascii_end().strip_suffix(b"::").unwrap_or_default();
            let owner = &head[head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count()..];
            let of_type = owner.first().is_some_and(u8::is_ascii_uppercase) && owner != b"Self";
            for &(called, _) in source.functions.get(&name).into_iter().flatten() {
                let block = enclosing_open(m, called.params.0 - 1);
                let other = of_type && block.is_none_or(|open| words(m, owner, statement_start(m, 0, open), open).is_empty());
                if !other && found.iter().all(|seen| seen.body.0 != called.body.0) {
                    let (from, to) = called.body;
                    let to = if (from..to).contains(&count) { statement_end(m, count).min(to) } else { to };
                    found.push(Code { body: (from, to), ..called });
                }
            }
        }
    }
    found
}

/// Whether `code` waits for the scan of the installed fonts, or calls something that can.
fn waits(source: &Source, code: Code) -> bool {
    calls_at(source.m, code.body.0, code.body.1).iter().any(|(_, name, _)| {
        WAITS.contains(&name.as_str()) || !source.functions.contains_key(name) && ["settle", "steady"].iter().any(|part| name.contains(part))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "font-scan").map(|h| (h.line, h.test)).collect()
    }

    const COUNTED: &str = "let before = app.menus.rebuilds;\nframe(&mut app);\nassert_eq!(app.menus.rebuilds, before);";

    #[test]
    fn a_count_without_a_wait_for_the_fonts_is_found() {
        let test = |body: &str| format!("#[test]\nfn t() {{\nlet mut app = app();\n{body}\n}}\n");
        assert_eq!(found(&test(COUNTED)), [(4, "t".to_owned())]);
        for (body, line) in [
            (
                "let builds = |app: &mut App| {\nlet before = app.menus.tree_builds;\nframe(app);\napp.menus.tree_builds - before\n};\nassert_eq!(builds(&mut app), 1);",
                5,
            ),
            ("let builds = |app: &App| app.menus.rebuilds;\nlet n = builds(&app);\nFontDb::global().family_list();\nassert_eq!(builds(&app), n);", 4),
            ("FontDb::global().scan_in_background();\nassert_eq!(app.menus.rebuilds, 1);", 5),
            ("if !in_own_process(\"t\") {\nreturn;\n}\nlet n = app\n.menus\n.rebuilds;\nassert_eq!(n, 1);", 9),
            ("let before = dock_runs();\nframe(&mut app);\nassert_eq!(dock_runs(), before);", 4),
            ("let before = dock_runs();\nFontDb::global().family_list();\nassert_eq!(dock_runs(), before);", 4),
        ] {
            assert_eq!(found(&test(body)), [(line, "t".to_owned())], "{body}");
        }
        let helper = "fn builds(app: &mut App) -> u64 {\nlet before = app.menus.rebuilds;\nframe(app);\napp.menus.rebuilds - before\n}\n";
        assert_eq!(found(&format!("{helper}{}", test("assert_eq!(builds(&mut app), 0);"))), [(9, "t".to_owned())], "a helper that counts");
        let late = helper.replace("frame(app);", "FontDb::global().family_list();");
        assert_eq!(found(&format!("{late}{}", test("assert_eq!(builds(&mut app), 0);"))), [(9, "t".to_owned())], "a helper that waits too late");
        let later = helper.replace("frame(app);", "read_fonts();") + "fn read_fonts() {\nFontDb::global().family_list();\n}\n";
        assert_eq!(found(&format!("{later}{}", test("assert_eq!(builds(&mut app), 0);"))), [(12, "t".to_owned())], "one that waits later");
        let mixed = test("let n = builds(&mut app);\nFontDb::global().family_list();\nassert_eq!(app.menus.rebuilds, n);");
        assert_eq!(found(&format!("{helper}{mixed}")), [(9, "t".to_owned())], "a helper that counts before the wait");
        let other = "impl Other {\nfn new() -> Other {\nFontDb::global().family_list();\nOther\n}\n}\n";
        let src = format!("{other}#[test]\nfn t() {{\nlet mut app = App::new();\n{COUNTED}\n}}\n");
        assert_eq!(found(&src), [(10, "t".to_owned())], "another type's function waits");
        assert_eq!(found(&src.replace("App::new", "Other::new")), [], "the type that waits");
    }

    #[test]
    fn a_count_after_a_wait_and_other_counts_pass() {
        let waits = "fn settled() -> App {\nlet app = App::new();\nFontDb::global().family_list();\napp\n}\n";
        for src in [
            format!("#[test]\nfn t() {{\nvectorcraft_text::FontDb::global().family_list();\n{COUNTED}\n}}\n"),
            format!("{waits}#[test]\nfn t() {{\nlet mut app = settled();\n{COUNTED}\n}}\n"),
            format!("{waits}fn open() -> App {{\nsettled()\n}}\n#[test]\nfn t() {{\nlet mut app = open();\n{COUNTED}\n}}\n"),
            format!("#[test]\nfn t() {{\nlet mut app = crate::testing::settled_app();\n{COUNTED}\n}}\n"),
            "#[test]\nfn t() {\nlet builds = |app: &App| app.menus.rebuilds;\nFontDb::global().family_list();\nassert_eq!(builds(&app), 1);\n}\n"
                .to_owned(),
            "#[test]\nfn t() {\nassert_eq!(app.previews.rebuilds, 1);\nassert_eq!(tree_builds, 1);\n}\n".to_owned(),
            format!("fn frame(app: &mut App) {{\n{COUNTED}\n}}\n"),
        ] {
            assert_eq!(found(&src), [], "{src}");
        }
    }

    #[test]
    fn a_reason_allows_the_count_and_a_bare_hit_fails_the_run() {
        let src = format!("fn other() {{}}\n#[test]\nfn t() {{\nlet mut app = app();\n{COUNTED}\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "font-scan").unwrap();
        assert!(touches(hit, Some(&[4].into())), "the line that makes the app");
        assert!(!touches(hit, Some(&[1].into())), "another function");
        let made = src.replace("fn other() {}", "fn app() -> App { App::new() }");
        let hits = lint_file("crates/x/src/tests.rs", &made, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "font-scan").unwrap();
        assert!(touches(hit, Some(&[1].into())), "a function that runs before the count, where a wait can go missing");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("font-scan") && failed.contains("family_list()"), "{failed}");
        let allowed = src.replace("let before", "// test-lint: allow font-scan no fonts are read\nlet before");
        assert_eq!(found(&allowed), []);
    }
}
