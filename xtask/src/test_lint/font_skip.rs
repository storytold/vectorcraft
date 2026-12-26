//! The `silent-font-skip` rule: a test that returns without a message when a font is missing.
//!
//! A test that needs a font and returns when it is not there passes without checking anything. When
//! nothing is printed, neither the log nor the result shows it, and a build that loses its fonts
//! keeps passing. A test of a bundled font can require it. A test of a font that some builds lack
//! prints `SKIPPED: …` before it returns, and asserts that `CRAFT_FONTS_REQUIRED` is not set where
//! the craft-fonts checkout supplies the font.
//!
//! The rule reads the bare `return`s of a test whose condition looks a font up: directly
//! (`db.has_family(…)`, `db.face(family, style)`, `db.face_covering(…)`, `db.loaded_faces()`), or
//! through one function of the file that does (`let Some(family) = installed_family() else { return };`).
//! Other types have methods of these names, so the receiver has to be a font database: `FontDb::…`,
//! a local or a parameter whose declaration names `FontDb`, or a value called `db` or `…_db`.
//! A print or an assertion in the block that returns or in that function is a message. A comment is
//! not, since no run shows it, and neither is one in a function declared there that nothing calls.
//!
//! A `return` whose condition calls a function of another file is not reported, and neither is one
//! that `early-return` reports.

use std::cell::LazyCell;

use super::reach::run_code;
use super::{
    File, Hit, Rule, bare_return_end, call_name_end, calls_at, enclosing_open, is_assert_macro, is_ident, let_binding, macro_calls, matching, nested,
    norm, panel_dialog::called_fn, runs_with_assertion_within, skip_guard, skip_ws, split_args, statement_end, words,
};

type Span = (usize, usize);

/// Methods of the font database that say whether a font is there.
const LOOKUPS: &[&str] = &["has_family", "has_installed_family", "face_covering", "loaded_faces"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    // A function declared inside another one prints and looks up nothing until something calls it.
    let run = LazyCell::new(|| run_code(m));
    let mut hits = vec![];
    for t in &file.tests {
        for at in words(m, b"return", t.open, t.close) {
            let Some(end) = bare_return_end(m, at + "return".len()) else { continue };
            // A return at the end of the test skips nothing. A return whose condition
            // [`skip_guard`] does not take for a skip is a hit of `early-return` already.
            let rest_empty = m[end..t.close].iter().all(|c| c.is_ascii_whitespace() || matches!(c, b';' | b'}'));
            if rest_empty || nested(m, t.open, at) || !skip_guard(file, t.open, at, end) {
                continue;
            }
            let block = m[t.open..at].iter().rposition(|&c| c == b'{').map_or(t.open, |p| p + t.open);
            let start = guard_start(m, t.open, block);
            if start >= block || says_why(&run, (block, at)) {
                continue;
            }
            let guard = (start, block);
            let direct = looks_up(&run, t.open, guard);
            let helper = if direct { None } else { silent_lookup(&run, guard) };
            if helper.is_none() && !direct {
                continue;
            }
            let mut hit = file.hit(at, Rule::SilentFontSkip, &t.name, "returns without a message when a font is missing".into());
            hit.first = file.lines.of(skip_ws(m, start));
            // The function can be what lost its message.
            if let Some((from, to)) = helper {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            }
            hits.push(hit);
        }
    }
    hits
}

/// Where the statement that `block` belongs to starts, past the blocks of closures in its arguments.
fn guard_start(m: &[u8], open: usize, block: usize) -> usize {
    let mut depth = 0usize;
    for at in (open + 1..block).rev() {
        match m[at] {
            b')' | b']' => depth += 1,
            b'(' | b'[' => depth = depth.saturating_sub(1),
            b';' | b'{' | b'}' if depth == 0 => return at + 1,
            _ => {}
        }
    }
    open + 1
}

/// Whether the block opened at `open` prints or asserts something before `to`, in code that can run.
fn says_why(m: &[u8], (open, to): Span) -> bool {
    // To the end of the block: an arm before the one that returns can say why.
    let close = matching(m, open).unwrap_or(to);
    macro_calls(m, open, to).iter().any(|c| {
        (c.name.ends_with("print") || c.name.ends_with("println") || c.name == "panic" || is_assert_macro(&c.name))
            && runs_with_assertion_within(m, open + 1, close, c.at, &[], true)
    })
}

/// Whether `m[from..to]`, in the function that starts at `scope`, asks the font database for a font
/// itself.
fn looks_up(m: &[u8], scope: usize, (from, to): Span) -> bool {
    calls_at(m, from, to).iter().any(|(at, name, method)| {
        let open = skip_ws(m, at + name.len());
        // `face` is also the name of other methods: the database's takes a family and a style.
        let lookup = LOOKUPS.contains(&name.as_str()) || (name == "face" && matching(m, open).is_some_and(|c| split_args(m, open + 1, c).len() == 2));
        *method && lookup && on_font_db(m, scope, *at)
    })
}

/// Whether `m[from..to]`, in the function that starts at `scope`, asks whether a font is there: the
/// methods `has_family` and `face` of a font database, or a function or a local with `has_family` in
/// its name. These methods of another type say nothing about the fonts of the build.
pub(super) fn asks_for_font(m: &[u8], scope: usize, (from, to): Span) -> bool {
    let methods: Vec<usize> = calls_at(m, from, to).into_iter().filter(|(.., method)| *method).map(|(at, ..)| at).collect();
    let mut at = from;
    while at < to {
        let end = at + m[at..to].iter().take_while(|&&c| is_ident(c)).count();
        let name = &m[at..end];
        let method = methods.contains(&at);
        let asks = name.windows(b"has_family".len()).any(|part| part.eq_ignore_ascii_case(b"has_family")) || method && name == b"face";
        if asks && (!method || on_font_db(m, scope, at)) {
            return true;
        }
        at = end + 1;
    }
    false
}

/// Whether the method at `at`, in the function that starts at `scope`, is called on a font database.
fn on_font_db(m: &[u8], scope: usize, at: usize) -> bool {
    let Some(mut receiver) = m[..at].trim_ascii_end().strip_suffix(b".").map(<[u8]>::trim_ascii_end) else { return false };
    // `(db)` and `(*db)`
    while receiver.ends_with(b")") && enclosing_open(m, receiver.len() - 1).is_some_and(|open| groups(m, open)) {
        receiver = m[..receiver.len() - 1].trim_ascii_end();
    }
    // `db()` and `FontDb::global()`
    let call = receiver.ends_with(b")").then(|| enclosing_open(m, receiver.len() - 1)).flatten();
    let end = call.map_or(receiver.len(), |open| m[..open].trim_ascii_end().len());
    let start = m[..end].iter().rposition(|&c| !is_ident(c)).map_or(0, |p| p + 1);
    let (before, name) = (m[..start].trim_ascii_end(), &m[start..end]);
    if call.is_some() && before.strip_suffix(b"::").is_some_and(|path| path.trim_ascii_end().ends_with(b"FontDb")) {
        return true;
    }
    if call.is_none() && !name.is_empty() && !before.ends_with(b".") {
        let made = let_binding(&m[scope..], name, at - scope).map(|from| norm(&m[scope + from..statement_end(m, scope + from)]));
        // The type of a parameter ends at the next one.
        let typed = words(m, name, scope, at).into_iter().any(|word| {
            let ty = m[word + name.len()..at].trim_ascii_start().strip_prefix(b":");
            // `fonts::` starts a path.
            ty.filter(|ty| !ty.starts_with(b":"))
                .and_then(|ty| ty.split(|c| b",)|=;{".contains(c)).next())
                .is_some_and(|ty| !words(ty, b"FontDb", 0, ty.len()).is_empty())
        });
        if typed || made.as_deref().is_some_and(|made| made.contains("FontDb")) {
            return true;
        }
        if made.is_some_and(|made| other_type(&made)) {
            return false;
        }
    }
    name == b"db" || name.ends_with(b"_db")
}

/// Whether the `(` at `open` only groups an expression, rather than holding the arguments of a
/// function, a method or a macro.
fn groups(m: &[u8], open: usize) -> bool {
    let before = m[..open].trim_ascii_end();
    // `made()(db)` calls what the first call gives. `!(db)` negates, and `made!(db)` is a macro.
    let called = matches!(before.last(), Some(b')' | b']')) || before.strip_suffix(b"!").and_then(<[u8]>::last).is_some_and(|&c| is_ident(c));
    m[open] == b'(' && !called && call_name_end(m, 0, open).is_none()
}

/// Whether the `let` statement `made`, without whitespace, gets its value from a function of a type
/// (`letdb=Store::open()`), other than a pointer around a value of any type.
fn other_type(made: &str) -> bool {
    let (pattern, value) = made.split_once('=').unwrap_or_default();
    // The first type in a tuple can belong to another name of the pattern.
    let tuple = pattern.contains('(');
    let value = value.trim_start_matches(|c| matches!(c, '&' | '*') || (c == '(' && !tuple));
    let (path, call) = value.find('(').map_or((value, ""), |open| value.split_at(open));
    // Another method can give a value of another type (`App::new().font_db()`).
    const KEEP_TYPE: &[&str] = &["await", "clone", "expect", "unwrap", "unwrap_or", "unwrap_or_default", "unwrap_or_else"];
    let after = |text: &str| matching(text.as_bytes(), 0).map_or(0, |close| close + 1);
    let mut rest = &call[after(call)..];
    while let Some(step) = rest.trim_start_matches([')', '?']).strip_prefix('.') {
        let (method, args) = step.split_at(step.bytes().position(|c| !is_ident(c)).unwrap_or(step.len()));
        if !KEEP_TYPE.contains(&method) {
            return false;
        }
        rest = &args[after(args)..];
    }
    const ANY: &[&str] = &["Arc", "Rc", "Box", "Cow", "Default", "LazyLock", "Mutex", "OnceLock", "Option", "RefCell", "RwLock"];
    path.rsplit("::").nth(1).is_some_and(|ty| ty.starts_with(|c: char| c.is_ascii_uppercase()) && !ANY.contains(&ty))
}

/// The one function of the file that the condition `m[from..to]` calls and that looks a font up
/// without a message, from its `fn` to its closing brace.
fn silent_lookup(m: &[u8], (from, to): Span) -> Option<Span> {
    calls_at(m, from, to).into_iter().filter(|(.., method)| !method).find_map(|(at, name, _)| {
        let (f, open, close) = called_fn(m, at, &name)?;
        (looks_up(m, f, (open, close)) && !says_why(m, (open, close))).then_some((f, close))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "silent-font-skip").collect()
    }

    /// How many hits a test that starts with `guard` has.
    fn guarded(guard: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{guard}\nassert_eq!(draw(), 1);\n}}\n")).len()
    }

    /// A lookup that says nothing when it finds no font.
    const HELPER: &str = "fn installed_family() -> Option<String> {\n    let db = FontDb::global();\n    \
         [\"Arial\"].into_iter().find(|f| db.has_family(f)).map(String::from)\n}\n";

    #[test]
    fn a_return_that_only_a_missing_font_explains_is_found() {
        for guard in [
            "if !FontDb::global().has_family(\"Arial\") {\n    return;\n}",
            "if !db.has_family(\"Arial\") {\n    return; // No such font here.\n}",
            "let Some(face) = FontDb::global().face_covering('x') else { return };",
            "let Some(face) = [\"Arial\"].into_iter().filter_map(|f| db.face(f, \"Regular\")).next() else {\n    return;\n};",
            "let Some(face) = [\"Arial\"].into_iter().find_map(|f| { db.face(f, \"Regular\") }) else {\n    return; // No such font here.\n};",
            "let Some(face) = FontDb::global().loaded_faces().into_iter().find(|f| f.family == \"Arial\") else { return };",
        ] {
            assert_eq!(guarded(guard), 1, "{guard}");
        }
    }

    #[test]
    fn a_skip_that_says_why_and_a_required_font_pass() {
        for guard in [
            "if !db.has_family(\"Arial\") {\n    eprintln!(\"SKIPPED: needs Arial\");\n    return;\n}",
            "let Some(face) = db.face(\"Arial\", \"Regular\") else {\n    assert!(!required(), \"Arial is required\");\n    return;\n};",
            "let face = match db.face(\"Arial\", \"Regular\") {\n    Some(face) => face,\n    None if required() => panic!(\"Arial is required\"),\n    None => return, // No such font here.\n};",
            "let face = db.face_covering('x').expect(\"a bundled font has it\");",
            // Other reasons to return.
            "if !in_own_process(\"tests::t\") {\n    return;\n}",
            "let Some(face) = solid.face(0) else { return };",
            "db.each(|f| {\n    if !db.has_family(f) {\n        return;\n    }\n    draw();\n});",
        ] {
            assert_eq!(guarded(guard), 0, "{guard}");
        }
    }

    #[test]
    fn only_a_font_database_is_asked_for_a_font() {
        // `let` statements, the receiver, and the hits. The condition reads a variable, which
        // `early-return` takes for a reason to skip whatever the receiver is.
        for (made, receiver, count) in [
            ("", "store", 0),
            ("", "app.store()", 0),
            ("", "Store::global()", 0),
            ("let fonts = page.fonts();", "fonts", 0),
            ("let db = Store::open();", "db", 0),
            ("", "db", 1),
            ("", "db()", 1),
            ("", "app.db", 1),
            ("", "hook_db", 1),
            ("", "vectorcraft_text::FontDb::global()", 1),
            ("let fonts = vectorcraft_text::FontDb::global();", "fonts", 1),
            ("let fonts: &FontDb = made();", "fonts", 1),
            ("let db = Arc::new(made());", "db", 1),
            // Parentheses around the receiver.
            ("", "(db)", 1),
            ("", "(&*db)", 1),
            ("", "((app.db))", 1),
            ("", "(db())", 1),
            ("", "(FontDb::global())", 1),
            ("let fonts: &FontDb = made();", "(fonts)", 1),
            ("", "(store)", 0),
            ("let db = Store::open();", "(db)", 0),
            ("let db = (*Store::open()).clone();", "db", 0),
            ("let (page, db) = (Page::new(), made());", "db", 1),
            ("let db = App::new().font_db();", "db", 1),
            ("let db = Default::default();", "db", 1),
            ("let db = Store::open(\"a\").expect(\"a store\");", "db", 0),
            ("let db = Store::open().await.unwrap_or_else(|_| Store::new());", "db", 0),
            ("let Some(db) = Store::open() else { panic!() };", "db", 0),
            ("", "store(db)", 0),
            ("", "stores()(db)", 0),
            ("", "store!(db)", 0),
        ] {
            for lookup in ["has_family(&std::env::var(\"FAMILY\").unwrap())", "face(&std::env::var(\"FAMILY\").unwrap(), \"Regular\").is_some()"] {
                assert_eq!(guarded(&format!("{made}\nif !{receiver}.{lookup} {{\n    return;\n}}")), count, "{made} {receiver}.{lookup}");
            }
        }
        for (ty, count) in [("&FontDb", 1), ("&Store", 0)] {
            let helper = format!("fn installed_family(fonts: {ty}) -> Option<String> {{\n    fonts.has_family(\"Arial\").then(String::new)\n}}\n");
            let test = "#[test]\nfn t() {\n    let Some(family) = installed_family(&fonts) else { return };\n    assert_eq!(draw(&family), 1);\n}\n";
            assert_eq!(hits(&format!("{helper}{test}")).len(), count, "{ty}");
        }
    }

    #[test]
    fn a_function_declared_in_the_helper_counts_when_the_helper_calls_it() {
        let test = "#[test]\nfn t() {\n    let Some(family) = installed_family() else { return };\n    assert_eq!(draw(&family), 1);\n}\n";
        let report = "    fn report() {\n        eprintln!(\"SKIPPED: needs Arial\");\n    }\n";
        for (inner, count) in [(report.to_owned(), 1), (format!("{report}    report();\n"), 0)] {
            let helper = HELPER.replace("    let db", &format!("{inner}    let db"));
            assert_ne!(helper, HELPER);
            assert_eq!(hits(&format!("{helper}{test}")).len(), count, "{inner}");
        }
        // A lookup that nothing calls does not make the helper one that looks a font up.
        let other = "fn installed_family() -> Option<String> {\n    fn unused(db: &FontDb) -> bool {\n        db.has_family(\"Arial\")\n    }\n    \
                     std::env::var(\"FAMILY\").ok()\n}\n";
        assert_eq!(hits(&format!("{other}{test}")).len(), 0);
    }

    #[test]
    fn a_function_of_the_file_that_looks_the_font_up_is_followed() {
        let test = "#[test]\nfn t() {\n    let Some(family) = installed_family() else { return };\n    assert_eq!(draw(&family), 1);\n}\n";
        let src = format!("{HELPER}{test}");
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(7, "t")]);
        assert!(touches(&found[0], Some(&[3].into())), "the line of the lookup");
        assert!(!touches(&found[0], Some(&[8].into())), "the line after the return");
        let told = src.replace("    let db", "    eprintln!(\"looking for a font\");\n    let db");
        assert_ne!(told, src);
        assert!(hits(&told).is_empty(), "the function prints");
        let untold = src.replace("    let db", "    let later = || eprintln!(\"no font\");\n    drop(later);\n    let db");
        assert_ne!(untold, src);
        assert_eq!(hits(&untold).len(), 1, "the function drops the closure that prints");
        for around in ["impl Fonts", "trait Fonts"] {
            assert!(hits(&format!("{around} {{\n{HELPER}}}\n{test}")).is_empty(), "{around}: a name without a type");
            let with_self = test.replace("= installed", "= self::installed");
            assert!(hits(&format!("{around} {{\n{HELPER}}}\n{with_self}")).is_empty(), "{around}: a path without a type");
        }
        let within = test.replace("fn t() {\n", &format!("fn t() {{\n{HELPER}"));
        assert_eq!(hits(&within).len(), 1, "a function inside the test");
        assert!(hits(test).is_empty(), "a function of another file");
        assert!(hits(&format!("mod a {{\n{HELPER}}}\n{src}")).is_empty(), "two functions of one name");
        let with_path = |path: &str| src.replace("= installed", &format!("= {path}installed"));
        assert_eq!(hits(&with_path("self::")).len(), 1);
        assert!(hits(&with_path("super::")).is_empty(), "the module above is another file");
        assert!(hits(&with_path("fonts::")).is_empty(), "another module");
        let inline = |path: &str| format!("{HELPER}mod tests {{\n{}}}\n", test.replace("= installed", &format!("= {path}installed")));
        assert_eq!(hits(&inline("super::")).len(), 1, "the module above is in the file");
        assert!(hits(&inline("self::")).is_empty(), "the test's own module gets it from elsewhere");
        assert!(hits(&inline("super::super::")).is_empty(), "two modules above is another file");
    }

    /// A silent return on a method of these names of another type is a hit of `early-return`, or of
    /// `value-skip` when a comment explains it. On a font database it is a hit of this rule.
    #[test]
    fn a_family_or_a_face_of_another_type_says_nothing_about_the_fonts() {
        let ids = |body: &str| {
            let src = format!("#[test]\nfn t() {{\n{body}\nassert_eq!(draw(), 1);\n}}\n");
            lint_file("crates/x/src/tests.rs", &src, &Ctx::default()).into_iter().map(|h| h.rule.id()).collect::<Vec<_>>()
        };
        for (body, rules) in [
            ("if !store.has_family(\"Arial\") {\n    return;\n}", &["early-return"][..]),
            ("let Some(face) = solid.face(0) else { return };", &["early-return"]),
            ("let db = Store::open();\nif !db.has_family(\"Arial\") {\n    return;\n}", &["early-return"]),
            ("let found = store.has_family(\"Arial\");\nif !found {\n    return; // None here.\n}", &["value-skip"]),
            ("if !db.has_family(\"Arial\") {\n    return;\n}", &["silent-font-skip"]),
            ("let Some(face) = db.face(\"Arial\", \"Regular\") else { return };", &["silent-font-skip"]),
            // A function of another file can ask the font database.
            ("if !has_family(\"Arial\") {\n    return;\n}", &[]),
            ("if !kit::has_family(\"Arial\") {\n    return;\n}", &[]),
        ] {
            assert_eq!(ids(body), rules, "{body}");
        }
    }

    #[test]
    fn a_reason_allows_the_skip_and_a_bare_hit_fails_the_run() {
        let src = "#[test]\nfn t() {\n    if !db.has_family(\"Arial\") { return; }\n    assert_eq!(draw(), 1);\n}\n";
        let failed = finish(&hits(src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("silent-font-skip") && failed.contains("SKIPPED"), "{failed}");
        let allowed = src.replace("    if", "    // test-lint: allow silent-font-skip the next test covers it\n    if");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
