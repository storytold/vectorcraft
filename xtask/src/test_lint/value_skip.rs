//! The `value-skip` rule: a test that returns when a value it computed does not fit, with a comment
//! as the only sign of it.
//!
//! `early-return` takes a comment beside a `return` for a reason to skip. The comment is in no log,
//! so a test that searches for the width, the size or the position it needs and returns when the
//! search finds none checks nothing on a build whose fonts or numbers differ, and still passes.
//! Build the input so that the value is always there, or `expect` it.
//!
//! The rule reports a bare `return` whose condition reads a local of the test, calls a closure of it
//! or is a search itself (`(1..end).find_map(|k| { … })`), when `early-return` leaves it alone for its comment only. Not reported: a block that prints
//! or asserts first; a condition or a local that asks for a file, a font, the environment, the
//! platform or a child process; a condition that calls a function; and a test that changes the
//! permissions of a file, which an account that can open every file does not see.

use super::flow::{Source, Span, callables, locals, source};
use super::{
    File, Hit, Rule, TestFn, bare_return_end, calls_at, contains, enclosing_open, mask_parts, matching, names_resource, nested, skip_guard,
    uncommented_skip, words,
};

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let mut all = None;
    // The source without its comments: a comment that names a font asks for none.
    let mut code = None;
    let mut hits = vec![];
    let permissions = |t: &TestFn| contains(&m[t.open..t.close], b"set_permissions");
    for t in file.tests.iter().filter(|t| !permissions(t)) {
        for at in words(m, b"return", t.open, t.close) {
            let Some(end) = bare_return_end(m, at + "return".len()) else { continue };
            let rest_empty = m[end..t.close].iter().all(|c| c.is_ascii_whitespace() || matches!(c, b';' | b'}'));
            if rest_empty || nested(m, t.open, at) || !skip_guard(file, t.open, at, end) {
                continue;
            }
            let code = code.get_or_insert_with(|| mask_parts(&String::from_utf8_lossy(file.src), true, false));
            // Without its comment the return would be a hit of `early-return`.
            if uncommented_skip(file, code, t.open, at, end) {
                continue;
            }
            // A return in the body of the test itself has no condition.
            let Some(block) = enclosing_open(m, at).filter(|&block| block > t.open) else { continue };
            let from = condition_start(m, t.open, block);
            // The pattern of a `let … else` binds names; its value reads them.
            let condition = m[from..block].iter().position(|&c| c == b'=').map_or(from, |p| from + p + 1);
            let reads = if m[from..block].trim_ascii_start().starts_with(b"let ") { condition } else { from };
            let searches = closure_blocks(m, (reads, block));
            if !searches.is_empty() && names_resource(&code[reads..block]) {
                continue;
            }
            let outside = |at: usize| !searches.iter().any(|&(open, close)| open < at && at < close);
            let all = all.get_or_insert_with(|| callables(m));
            // Where the closure of the test that the name calls is.
            let closure = |name: &str| {
                all.iter().map(|c| (c, c.span)).find(|(c, (from, to))| c.name == name && t.open < *from && *to < t.close).map(|(_, span)| span)
            };
            let called: Vec<String> =
                calls_at(m, reads, block).into_iter().filter(|(pos, _, method)| !method && outside(*pos)).map(|(_, name, _)| name).collect();
            if !called.iter().all(|name| closure(name).is_some_and(|span| computes(m, code, span))) {
                continue;
            }
            // The value of each local of the test that the condition reads.
            let values: Vec<(String, Span)> = locals(m, (reads, block))
                .into_iter()
                .filter(|(pos, _)| outside(*pos))
                .filter_map(|(pos, name)| match source(m, all, &name, pos) {
                    Some(Source::Let(value)) if value.0 > t.open => Some((name, value)),
                    _ => None,
                })
                .collect();
            let named =
                values.iter().find(|(_, value)| computes(m, code, *value)).map(|(name, _)| name.clone()).or_else(|| called.into_iter().next());
            let what = match named {
                Some(name) => format!("`{name}`, which it computed, does not fit"),
                // The search itself is the condition, and nothing it reads asks for a resource.
                None if !searches.is_empty() && !values.iter().any(|&(_, value)| asks(code, value)) => "its search finds no value".to_owned(),
                None => continue,
            };
            hits.push(file.hit(at, Rule::ValueSkip, &t.name, format!("returns without a message when {what}")));
        }
    }
    hits
}

/// Whether the value comes from a call that asks for no file, font, platform or child process.
fn computes(m: &[u8], code: &[u8], value: Span) -> bool {
    !calls_at(m, value.0, value.1).is_empty() && !asks(code, value)
}

/// Whether the value asks for a file, a font, the platform or a child process. `layout(FontDb::global(), …)`
/// draws with the font database and asks it for nothing.
fn asks(code: &[u8], (from, to): Span) -> bool {
    names_resource(String::from_utf8_lossy(&code[from..to]).replace("FontDb::global(),", ",").as_bytes())
}

/// Where the statement that `block` belongs to starts, past the blocks of closures in its arguments.
fn condition_start(m: &[u8], open: usize, block: usize) -> usize {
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

/// The outermost blocks of closures in the condition: `find_map(|k| { … })`.
fn closure_blocks(m: &[u8], (from, to): Span) -> Vec<Span> {
    let mut found: Vec<Span> = vec![];
    for at in from..to {
        let first = found.last().is_none_or(|&(_, close)| close < at);
        if first && m[at] == b'{' && m[from..at].trim_ascii_end().ends_with(b"|") {
            found.extend(matching(m, at).filter(|&close| close < to).map(|close| (at, close)));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "value-skip").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\nassert_eq!(lines(text, width), 2);\n}}\n")).len()
    }

    const SEARCH: &str = "let width = (1..end).find_map(|k| {\nlet w = advance(k);\n(w > 60.0).then_some(w)\n});\n";

    #[test]
    fn a_return_when_the_search_for_a_width_finds_none_is_found_and_an_expected_width_passes() {
        let skip = "// A face whose mark has no advance gives no width that splits the cluster.\nlet Some(width) = width else { return };";
        let src = format!("#[test]\nfn t() {{\n{SEARCH}{skip}\nassert_eq!(lines(text, width), 2);\n}}\n");
        let found = hits(&src);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].note.as_str()), (8, "returns without a message when `width`, which it computed, does not fit"));
        assert!(finish(&found, 0, 1, "main").is_err());
        assert_eq!(in_test(&format!("{SEARCH}let width = width.expect(\"the word is wider than 60 points\");")), 0);
    }

    #[test]
    fn the_other_forms_of_the_condition_are_read() {
        for skip in [
            "if width.is_none() {\nreturn; // no width splits it\n}",
            "// No CJK face splits it.\nif width.is_none() {\nreturn;\n}",
            "// Too narrow to split.\nif width.is_none_or(|w| w < 2.0) {\nreturn;\n}",
            "match width {\n// Nothing to split.\nNone => return,\nSome(w) => check(w),\n}",
        ] {
            assert_eq!(in_test(&format!("{SEARCH}{skip}")), 1, "{skip}");
        }
    }

    #[test]
    fn a_closure_of_the_test_in_the_condition_is_a_computed_value() {
        let skip = "if (lay(\"a\")[0].advance - 20.0).abs() > 2.0 {\nreturn; // no font with full-width punctuation here\n}";
        assert_eq!(in_test(&format!("let lay = |text: &str| layout(db, &object(text)).glyphs;\n{skip}")), 1);
        assert_eq!(in_test(&format!("let lay = |text: &str| layout(db.face(\"Inter\", \"Bold\"), text).glyphs;\n{skip}")), 0);
        assert_eq!(in_test(skip), 0, "a function of the file or of another one");
        let said = skip.replace("return;", "eprintln!(\"SKIPPED: no full-width font\");\nreturn;");
        assert_eq!(in_test(&format!("let lay = |text: &str| layout(db, &object(text)).glyphs;\n{said}")), 0);
    }

    #[test]
    fn a_layout_in_the_fonts_of_the_process_is_a_computed_value_and_a_lookup_in_them_is_not() {
        let closure = "let lay = |text: &str| {\nlet mut t = TextObject::point(Point::ZERO, text, style());\nlayout(FontDb::global(), &t)\n};\n";
        let skip =
            |value: &str| format!("if ({value}.glyphs[0].advance - 20.0).abs() > 2.0 {{\nreturn; // no font with full-width Japanese here\n}}");
        assert_eq!(in_test(&format!("{closure}{}", skip("lay(\"a\")"))), 1);
        assert_eq!(in_test(&format!("let l = layout(FontDb::global(), &t);\n{}", skip("l"))), 1);
        assert_eq!(in_test(&format!("let l = FontDb::global().load(\"Inter\");\n{}", skip("l"))), 0);
    }

    #[test]
    fn a_search_written_in_the_condition_is_read_as_a_whole() {
        let search = |value: &str| format!("let Some(width) = {value} else {{\nreturn; // no width splits it\n}};");
        let widths = "(1..end).find_map(|k| {\nlet w = advance(k);\n(w > 60.0).then_some(w)\n})";
        let found = hits(&format!("#[test]\nfn t() {{\n{}\nassert_eq!(lines(text, width), 2);\n}}\n", search(widths)));
        assert_eq!(found.iter().map(|h| h.note.as_str()).collect::<Vec<_>>(), ["returns without a message when its search finds no value"]);
        for value in ["names.iter().find_map(|f| {\ndb.face(f, \"Regular\")\n})", "window(1).iter().find_map(|k| {\nadvance(k)\n})"] {
            assert_eq!(in_test(&search(value)), 0, "{value}");
        }
        assert_eq!(in_test(&format!("let files = std::fs::read_dir(dir);\n{}", search("files.find_map(|f| {\nadvance(f)\n})"))), 0);
    }

    #[test]
    fn a_skip_for_a_resource_a_message_and_the_end_of_the_test_pass() {
        let skip = "// Not here.\nlet Some(found) = found else { return };";
        for value in ["db.face(\"Inter\", \"Bold\")", "std::fs::read_dir(dir).ok()", "std::env::var(\"SUITE\").ok()", "None"] {
            assert_eq!(in_test(&format!("let found = {value};\n{skip}")), 0, "{value}");
        }
        assert_eq!(in_test(&format!("let found = search(3);\n{skip}")), 1, "CONTROL: a computed value");
        for skip in [
            "// Not here.\nlet Some(found) = found else {\neprintln!(\"SKIPPED: none\");\nreturn;\n};",
            "// Root reads it anyway.\nif std::fs::File::open(&found).is_ok() {\nreturn;\n}",
            "// Wayland keeps the windows inside.\nif !window_moves(&found) {\nreturn;\n}",
            "std::fs::set_permissions(&file, closed).unwrap();\n// Root reads it anyway.\nif found.is_ok() {\nreturn;\n}",
        ] {
            assert_eq!(in_test(&format!("let found = search(3);\n{skip}")), 0, "{skip}");
        }
        assert_eq!(hits("#[test]\nfn t() {\nlet a = f();\nassert!(a > 1);\n// Done.\nif a > 2 {\nreturn;\n}\n}\n").len(), 0);
    }

    #[test]
    fn a_return_in_the_body_of_the_test_has_no_condition_to_read() {
        assert_eq!(in_test("// Not ready yet.\nreturn;"), 0);
        assert_eq!(in_test("let a = f(3);\nif a > 2 {\ncheck(a);\n}\n// Not ready yet.\nreturn;"), 0);
    }

    #[test]
    fn a_return_without_a_comment_is_left_to_early_return() {
        assert_eq!(in_test(&format!("{SEARCH}let Some(width) = width else {{ return }};")), 0);
    }
}
