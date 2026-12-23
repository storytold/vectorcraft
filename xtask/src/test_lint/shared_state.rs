//! The `shared-state` rule: a test that changes a setting of the whole process while the tests
//! beside it can read it.
//!
//! The pull request gate runs each test in a process of its own. The Windows and FreeBSD runs use
//! `cargo test`, where the tests of one binary are threads of one process and run side by side, so
//! these tests fail only there. The rule reads the calls of [`SETTERS`] in a test, those of a
//! `Drop` it declares included, the hyphenation exceptions given to `set_pref` or `prefs.set`, and,
//! in an integration test, `i18n::set_current` with another language than English. The unit tests of
//! the app each have a language of their own.
//!
//! These are not reported:
//!
//! - A test that holds a lock or a guard at the change: a local with what a call with `steady`,
//!   `serial`, `lock` or `turn` in its name gives, or a local that starts with `_` with what
//!   another function gives (`let _adding = adding_fonts();`). Such a function of the file has to
//!   give a `…Guard`, or lock and give a type of its own, and one of another file must not be
//!   named after a folder or a file.
//! - A test that runs in a process of its own (`in_own_process`), as `shared-color` reads it, an
//!   ignored one, and the only test of a file in the `tests` folder itself.
//! - A call that sets the value in use again, such as
//!   `set_hyphenation_exceptions(&hyphenation_exceptions())`.
//! - A change made through a function outside the test. `shared-color` reports the color settings.

use super::shared_process::{anywhere_in, expected_to_fail, ignored, isolated};
use super::{
    File, Hit, Rule, TestFn, calls_at, contains, enclosing_open, find_all, is_ident, item_at, matching, norm, skip_ws, statement_end,
    statement_start, words,
};

/// The functions that replace a setting of the whole process, and the function that reads it.
const SETTERS: &[(&str, &str)] = &[
    ("set_hyphenation_exceptions", "hyphenation_exceptions"),
    ("set_trim_inner_lobes", "trims_inner_lobes"),
    ("set_user_font_dirs", "user_font_dirs"),
    ("proof::set_view", "view"),
    ("packs::set_backend", "backend"),
    ("safe_mode::set_active", "active"),
    ("safe_mode::set_disabled", "disabled"),
];

const LANGUAGE: &str = "i18n::set_current";

/// The preference that `set_hyphenation_exceptions` passes on.
const EXCEPTIONS: &[u8] = b"\"hyphenationExceptions\"";

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let last = |path: &str| contains(&file.m, path.rsplit("::").next().unwrap_or(path).as_bytes());
    if !SETTERS.iter().any(|(setter, _)| last(setter)) && !last(LANGUAGE) && !contains(file.src, EXCEPTIONS) {
        return vec![];
    }
    let unit = file.path.contains("/src/");
    // A file in the `tests` folder itself is a program of its own, unless it has modules.
    let program = file.path.split_once("/tests/").is_some_and(|(_, name)| !name.contains('/'))
        && words(&file.m, b"mod", 0, file.m.len()).into_iter().all(|at| file.m[statement_end(&file.m, at) - 1] == b'}');
    if !unit && program && file.tests.len() < 2 {
        return vec![];
    }
    let mut hits = vec![];
    for t in file.tests.iter().filter(|t| !ignored(file, t)) {
        let changes = SETTERS.iter().flat_map(|&(setter, reader)| changes(file, t, setter, reader));
        let languages = changes_of_language(file, t).into_iter().filter(|_| !unit);
        let changes = changes.chain(languages).chain(preferences(file, t)).filter(|&at| !isolated(file, t, at));
        // A `Drop` that the test declares runs at its end.
        let Some(at) = changes.filter(|&at| !guarded(file, t, if in_function(file, t, at) { t.close } else { at })).min() else { continue };
        let note = "changes a setting of the whole process that the tests beside it read".to_owned();
        hits.push(anywhere_in(file, t, file.hit(at, Rule::SharedState, &t.name, note)));
    }
    hits
}

/// The calls of the function `path` in `t`, each with its arguments.
fn calls(file: &File, t: &TestFn, path: &str) -> Vec<(usize, String)> {
    let m = &file.m;
    let (module, name) = path.rsplit_once("::").unwrap_or(("", path));
    words(m, name.as_bytes(), t.open, t.close)
        .into_iter()
        .filter_map(|at| {
            let open = skip_ws(m, at + name.len());
            let close = matching(m, open).filter(|_| m[open] == b'(')?;
            let head = m[..at].trim_ascii_end();
            // A method and a function that the test declares are others.
            let other = head.ends_with(b".") || head.ends_with(b"fn") || !module.is_empty() && !norm_end(head).ends_with(&format!("{module}::"));
            (!other).then(|| (at, file.src_norm((open + 1, close))))
        })
        .collect()
}

/// The path in front of a name, `head` being all the code before it.
fn norm_end(head: &[u8]) -> String {
    let len = head.iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
    norm(&head[head.len() - len..])
}

/// The calls of `setter` in `t` that do not set what `reader` reads.
fn changes(file: &File, t: &TestFn, setter: &str, reader: &str) -> Vec<usize> {
    let read = format!("{reader}()");
    calls(file, t, setter).into_iter().filter(|(_, value)| !value.trim_end_matches(',').ends_with(&read)).map(|(at, _)| at).collect()
}

/// The calls in `t` that make the interface another language than English. A value without a
/// language in it, such as a local, can be the language in use before.
fn changes_of_language(file: &File, t: &TestFn) -> Vec<usize> {
    let english = |value: &str| value.trim_end_matches(',').ends_with("Lang::EN") || value.contains("from_code(\"en\")");
    calls(file, t, LANGUAGE).into_iter().filter(|(_, value)| value.contains("Lang::") && !english(value)).map(|(at, _)| at).collect()
}

/// The places in `t` that give the hyphenation exceptions preference words: `set_pref` with its
/// key, and `prefs.set`.
fn preferences(file: &File, t: &TestFn) -> Vec<usize> {
    let m = &file.m;
    let empty = [",\"\"", ",json!(\"\")", ",\"value\":\"\"", ":\"\"", ",\"value\":json!(\"\")"];
    let sets = |key: &usize| {
        let mut outer = enclosing_open(m, *key);
        while let Some(open) = outer.filter(|&open| open > t.open) {
            let head = m[..open].trim_ascii_end();
            let Some(close) = matching(m, open).filter(|_| m[open] == b'(' && !head.ends_with(b"!")) else {
                outer = enclosing_open(m, open);
                continue;
            };
            let command =
                [&b"execute"[..], b"run"].iter().any(|run| head.ends_with(run)) && file.src_norm((open + 1, close)).starts_with("\"prefs.set\"");
            let value = file.src_norm((key + EXCEPTIONS.len(), close));
            return (command || head.ends_with(b"set_pref"))
                && !expected_to_fail(m, (open, close))
                && !empty.iter().any(|text| value.starts_with(text));
        }
        false
    };
    find_all(&file.src[t.open..t.close], EXCEPTIONS).map(|p| t.open + p).filter(|&key| m[key] == b'"').filter(sets).collect()
}

/// Whether `at` is in a function that `t` declares.
fn in_function(file: &File, t: &TestFn, at: usize) -> bool {
    let m = &file.m;
    let mut outer = enclosing_open(m, at);
    while let Some(open) = outer.filter(|&open| open > t.open) {
        if m[open] == b'{' && !words(m, b"fn", statement_start(m, t.open + 1, open), open).is_empty() {
            return true;
        }
        outer = enclosing_open(m, open);
    }
    false
}

/// Whether `t` can hold back the tests beside it at `to`: it holds what something that locks gives
/// it, or what a function gives it in a local that starts with `_`.
fn guarded(file: &File, t: &TestFn, to: usize) -> bool {
    let m = &file.exec;
    let locking = |from: usize, to: usize| {
        calls_at(m, from, to).into_iter().filter_map(|(at, name, _)| {
            let name = name.to_ascii_lowercase();
            ["lock", "steady", "serial", "turn"].iter().any(|part| name.contains(part)).then_some(at)
        })
    };
    // Whether the statement with `at` in it holds until `to` what it gets: `to` is a part of it
    // (`locked(|| …)`), or it keeps it in a local that is still there.
    let held = |at: usize| {
        let (from, end) = (skip_ws(m, statement_start(m, t.open + 1, at)), statement_end(m, at));
        if (from..end).contains(&to) {
            return true;
        }
        let Some(name) = m[from..].strip_prefix(b"let ").map(|rest| rest.strip_prefix(b"mut ").unwrap_or(rest)) else { return false };
        let name = String::from_utf8_lossy(&name[..name.iter().take_while(|&&c| is_ident(c)).count()]).into_owned();
        let block = enclosing_open(m, from).and_then(|open| matching(m, open));
        name != "_" && block.is_some_and(|close| close >= to) && !norm(&m[end.min(to)..to]).contains(&format!("drop({name})"))
    };
    // A function of the file has to give a guard, or a type that can hold the lock it takes. One of
    // another file can.
    let guards = |name: &str| {
        let mut own = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(m, at)).filter(|(own, ..)| *own == name.as_bytes()).peekable();
        match own.peek() {
            Some(_) => own.any(|(_, _, open, close)| {
                let head = norm(&m[statement_start(m, 0, open)..open]);
                let given = head.rsplit_once("->").map_or("", |(_, given)| given);
                let holds = given.starts_with("impl") || given.starts_with(|c: char| c.is_ascii_uppercase()) && given != "String";
                given.contains("Guard") || holds && locking(open, close).next().is_some()
            }),
            None => !["dir", "folder", "temp", "file"].iter().any(|part| name.contains(part)),
        }
    };
    locking(t.open, to).any(held)
        || words(m, b"let", t.open, to).into_iter().any(|at| {
            let start = skip_ws(m, at + "let".len());
            let name = start + m[start..].iter().take_while(|&&c| is_ident(c)).count();
            let equals = skip_ws(m, name);
            if m[start] != b'_' || name == start + 1 || m.get(equals) != Some(&b'=') || !held(name) {
                return false;
            }
            // A call of a function (`fonts_steady()`, `Guard::new()`), not a value of a type that
            // the test makes itself (`Clear`, `Reset(before)`).
            let value = norm(&m[equals + 1..statement_end(m, equals)]);
            let callee = value.split('(').next().filter(|callee| callee.len() < value.len()).unwrap_or_default();
            let name = callee.rsplit("::").next().filter(|_| callee.bytes().all(|c| is_ident(c) || c == b':')).unwrap_or_default();
            // `Session::new()` holds nothing back.
            let made = ["new", "default"].contains(&name) && !["Guard", "Lock"].iter().any(|part| callee.contains(part));
            name.starts_with(|c: char| c.is_ascii_lowercase()) && !made && !callee.contains("Dir::") && guards(name)
        })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn found(path: &str, src: &str) -> Vec<(usize, String)> {
        let hits = lint_file(path, src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "shared-state").map(|h| (h.line, h.test)).collect()
    }

    /// The lines of the hits in a unit test with `body`.
    fn unit(body: &str) -> Vec<usize> {
        found("crates/x/src/tests.rs", &format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|(line, _)| line).collect()
    }

    const CLEAR: &str = "struct Clear;\nimpl Drop for Clear {\nfn drop(&mut self) {\nvectorcraft_text::set_hyphenation_exceptions(\"\");\n}\n}\n\
         let _clear = Clear;\n";

    #[test]
    fn a_changed_setting_without_a_guard_is_found() {
        for (body, line) in [
            (format!("{CLEAR}set_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));"), 6),
            ("vectorcraft_render::proof::set_view(cmyk());\nassert_eq!(drawn(), 1);".to_owned(), 3),
            ("let _ = made();\nlet _reset = Reset(1);\nsafe_mode::set_active(Some(Source::Flag));".to_owned(), 5),
            ("packs::set_backend(Some(fake.clone()));\nassert!(offered());".to_owned(), 3),
            ("set_pref(&mut s, \"hyphenationExceptions\", json!(\"\"));\nset_pref(&mut s, \"hyphenationExceptions\", json!(\"a-b\"));".to_owned(), 4),
            ("s.execute(\"prefs.set\", &json!({\"key\": \"hyphenationExceptions\", \"value\": \"a-b\"})).unwrap();".to_owned(), 3),
            ("let _dir = tempfile::tempdir().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _session = Session::new();\nproof::set_view(cmyk());".to_owned(), 4),
            ("proof::set_view(cmyk());\nlet _serial = serial();".to_owned(), 3),
            ("drop(LOCK.lock().unwrap());\nproof::set_view(cmyk());".to_owned(), 4),
            ("let _ = LOCK.lock().unwrap();\nproof::set_view(cmyk());".to_owned(), 4),
            ("let one = LOCK.lock().unwrap();\ndrop(one);\nproof::set_view(cmyk());".to_owned(), 5),
            ("{\nlet _one = serial();\n}\nproof::set_view(cmyk());".to_owned(), 6),
            ("{\nlet _one = serial();\nproof::set_view(cmyk());\n}\nproof::set_view(rgb());".to_owned(), 7),
            (format!("let one = LOCK.lock().unwrap();\n{CLEAR}drop(one);"), 7),
        ] {
            assert_eq!(unit(&body), [line], "{body}");
        }
        let language = "#[test]\nfn a() {\ni18n::set_current(Lang::from_code(\"de\").unwrap());\nassert_eq!(tr(\"Open\"), \"X\");\n}\n";
        let other = "#[test]\nfn b() {\nassert_eq!(tr(\"Open\"), \"Open\");\n}\n";
        assert_eq!(found("crates/x/tests/menu.rs", &format!("{language}{other}")), [(3, "a".to_owned())]);
        assert_eq!(found("crates/x/tests/menu.rs", language), [], "the only test of its process");
        assert_eq!(found("crates/x/tests/it/menu.rs", language), [(3, "a".to_owned())], "a module of a program with other tests");
        assert_eq!(found("crates/x/tests/menu.rs", &format!("mod other;\n{language}")), [(4, "a".to_owned())], "a program with modules");
        let file = |guard: &str| format!("{guard}#[test]\nfn t() {{\nlet _turn = one();\nproof::set_view(cmyk());\n}}\n");
        let own = "fn one() -> RwLockWriteGuard<'static, ()> {\nFONTS.write().unwrap()\n}\n";
        assert_eq!(found("crates/x/src/tests.rs", &file(own)), [], "a function that locks");
        let value = file("fn one() -> u8 {\n*LOCK.lock().unwrap()\n}\n");
        assert_eq!(found("crates/x/src/tests.rs", &value), [(7, "t".to_owned())], "one that keeps no lock");
        assert_eq!(found("crates/x/src/tests.rs", &format!("{language}{other}")), [], "a unit test has a language of its own");
    }

    #[test]
    fn a_guarded_change_and_the_value_in_use_pass() {
        for body in [
            format!("let _adding = adding_fonts();\n{CLEAR}"),
            format!("let _serial = LOCK.lock().unwrap();\n{CLEAR}"),
            "let mut one = LOCK.lock().unwrap();\nproof::set_view(cmyk());\ndrop(one);".to_owned(),
            "with_lock(|| {\nproof::set_view(cmyk());\n});".to_owned(),
            format!("let _guard = crate::testutil::Inputs::changing();\n{CLEAR}"),
            format!("{CLEAR}let fonts = steady_fonts(db);"),
            format!("if !crate::tests::in_own_process(\"t\") {{\nreturn;\n}}\n{CLEAR}"),
            "vectorcraft_text::set_hyphenation_exceptions(&vectorcraft_text::hyphenation_exceptions());".to_owned(),
            "view.set_active(None);\nregistry::set_active(None);\nset_view(1);".to_owned(),
            "s.execute(\"prefs.get\", &json!({\"key\": \"hyphenationExceptions\"})).unwrap();".to_owned(),
            "s.execute(\"prefs.set\", &json!({\"key\": \"hyphenationExceptions\", \"value\": 1})).unwrap_err();".to_owned(),
        ] {
            assert!(unit(&body).is_empty(), "{body}");
        }
        let english = "#[test]\nfn a() {\ni18n::set_current(i18n::Lang::EN);\n}\n#[test]\nfn b() {\ni18n::set_current(i18n::Lang::EN);\n}\n";
        assert_eq!(found("crates/x/tests/menu.rs", english), []);
        let restored = english.replace("i18n::Lang::EN", "before");
        assert_eq!(found("crates/x/tests/menu.rs", &restored), [], "the language in use before");
        let ignored = format!("#[test]\n#[ignore = \"slow\"]\nfn t() {{\n{CLEAR}}}\n");
        assert_eq!(found("crates/x/src/tests.rs", &ignored), []);
    }

    #[test]
    fn a_reason_allows_the_change_and_a_bare_hit_fails_the_run() {
        let src = format!("fn other() {{}}\n#[test]\nfn t() {{\n{CLEAR}set(1);\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "shared-state").unwrap();
        assert!(touches(hit, Some(&[11].into())), "the line that sets it");
        assert!(!touches(hit, Some(&[1].into())), "another function");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("shared-state") && failed.contains("in_own_process"), "{failed}");
        let allowed = src.replace("vectorcraft_text::set", "// test-lint: allow shared-state no other test reads it\nvectorcraft_text::set");
        assert_eq!(found("crates/x/src/tests.rs", &allowed), []);
    }
}
