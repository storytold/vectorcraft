//! The `copied-message` rule: a test that looks for words copied from a message that has a constant.
//!
//! `assert!(warnings.iter().any(|w| w.contains("keeps the colors it was read with")))` repeats a part of
//! `OLD_INK_COLORS`. A change on another branch can reword the constant. Git merges the two without a
//! conflict, and the test fails after the merge. With `!w.contains(…)` it is worse: the test looks for
//! words that nothing gives, and passes whatever the code does. `w.contains(OLD_INK_COLORS)` follows the
//! message.
//!
//! The rule reads each `const` and `static` of the crate's shipped code that is a `&str` written out, and
//! the `contains`, `starts_with` and `ends_with` calls of its test code. It reports a call whose text has
//! [`MIN_WORDS`] or more words and [`MIN_LENGTH`] or more bytes and is a part of one of the constants.
//!
//! It does not read a raw string (`r"…"`), a text of several lines, such as the usage text of a command
//! line, or a message that the code makes with `format!` or writes where it gives it. A crate that only
//! holds tests of another crate (`crates/engine-tests-files`) is not read: the constants are not its own.

use std::collections::HashMap;

use super::flow::arguments;
use super::loops::{shipped, test_only};
use super::{File, Hit, Rule, calls_at, crate_of, in_regions, literals_in, name_at, norm, parallel, skip_ws, statement_end, unescape, words};

/// The fewest words and bytes of a text that count as a part of a message.
const MIN_WORDS: usize = 3;
const MIN_LENGTH: usize = 18;

/// The messages of each crate ([`crate_of`]).
pub type Messages = HashMap<String, Vec<Message>>;

/// A constant that holds a message.
pub struct Message {
    name: String,
    text: String,
}

/// The paths of the `files` that can hold such a constant.
pub(super) fn holders(files: &[(String, String)]) -> Vec<String> {
    files.iter().filter(|(_, src)| can_hold(src)).map(|(path, _)| path.clone()).collect()
}

/// Whether a `str` stands before a `=`, or before a comment that can stand between the two.
fn can_hold(src: &str) -> bool {
    src.match_indices("str").any(|(at, word)| src[at + word.len()..].trim_start().starts_with(['=', '/']))
}

/// The messages of the crates that `files` belong to. `module_cfgs` are the predicates that the modules
/// of the [`holders`] inherit.
pub(super) fn messages(files: &[(String, String)], module_cfgs: &HashMap<String, Vec<String>>) -> Messages {
    let read = parallel::map(files, |(path, src)| {
        let inherited = module_cfgs.get(path).map_or(&[][..], Vec::as_slice);
        if can_hold(src) { constants(path, src, inherited) } else { vec![] }
    });
    let mut found = Messages::new();
    for ((path, _), own) in files.iter().zip(read) {
        if !own.is_empty() {
            found.entry(crate_of(path)).or_default().extend(own);
        }
    }
    found
}

/// The messages that the shipped code of a file declares.
fn constants(path: &str, src: &str, module_cfgs: &[String]) -> Vec<Message> {
    let file = File::new(path, src);
    // Without what a `cfg` keeps to test builds: `#[cfg(test)] const NOTE: &str = "…";`.
    let Some(m) = shipped(&file, module_cfgs) else { return vec![] };
    let mut found = vec![];
    for keyword in ["const", "static"] {
        for at in words(&m, keyword.as_bytes(), 0, m.len()) {
            let (from, to) = name_at(&m, at + keyword.len());
            let colon = skip_ws(&m, to);
            if m.get(colon) != Some(&b':') {
                continue;
            }
            let end = statement_end(&m, colon);
            let Some(equals) = m[colon..end].iter().position(|&c| c == b'=').map(|at| colon + at) else { continue };
            let value = skip_ws(&m, equals + 1).min(end);
            if !matches!(norm(&m[colon + 1..equals]).as_str(), "&str" | "&'staticstr") || norm(&m[value..end]) != "\"\"" {
                continue;
            }
            if let Some(text) = written(src.as_bytes(), &m, (value, end)).filter(|text| is_message(text)) {
                found.push(Message { name: String::from_utf8_lossy(&m[from..to]).into_owned(), text });
            }
        }
    }
    found
}

/// The calls of `file` whose text is a part of one of the `messages`. `module_cfgs` are the predicates that
/// its module inherits.
pub(super) fn hits(file: &File, module_cfgs: &[String], messages: &Messages) -> Vec<Hit> {
    let only_tests = module_cfgs.iter().any(|pred| test_only(pred));
    let Some(known) = messages.get(&crate_of(file.path)).filter(|_| only_tests || !file.regions.is_empty()) else { return vec![] };
    let m = &file.m;
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !method || !matches!(name.as_str(), "contains" | "starts_with" | "ends_with") || !(only_tests || in_regions(&file.regions, at)) {
            continue;
        }
        let [(from, to)] = arguments(m, at)[..] else { continue };
        if norm(&m[from..to]).trim_start_matches('&') != "\"\"" {
            continue;
        }
        let Some(text) = written(file.src, m, (from, to)).filter(|text| is_message(text)) else { continue };
        let Some(message) = known.iter().find(|message| message.text.contains(&text)) else { continue };
        let mut hit = file.hit(at, Rule::CopiedMessage, file.test_at(at), format!("the text is copied from the message `{}`", message.name));
        hit.last = file.lines.of(to);
        hits.push(hit);
    }
    hits
}

/// The value of the one string literal in `from..to`.
fn written(src: &[u8], m: &[u8], (from, to): (usize, usize)) -> Option<String> {
    literals_in(src, m, from, to).first().map(|text| unescape(&String::from_utf8_lossy(text)))
}

/// Whether the text is long enough to be a message or a part of one, and is on one line.
fn is_message(text: &str) -> bool {
    text.len() >= MIN_LENGTH && !text.contains('\n') && text.split_whitespace().count() >= MIN_WORDS
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const CODE: &str = "/// The warning.\npub(crate) const INKS_KEPT: &str =\n    \"the inks couldn't be converted, so they keep the colors they were read with\";\nconst SHORT: &str = \"no inks\";\n";

    /// The hits in the test file of a crate whose code is `code`.
    fn hits_beside(code: &str, test: &str) -> Vec<Hit> {
        let files = [("crates/x/src/load.rs".to_owned(), code.to_owned())];
        let ctx = Ctx { messages: super::messages(&files, &HashMap::new()), ..Ctx::default() };
        lint_file("crates/x/src/tests.rs", test, &ctx).into_iter().filter(|h| h.rule.id() == "copied-message").collect()
    }

    fn count(code: &str, line: &str) -> usize {
        hits_beside(code, &format!("#[test]\nfn t() {{\n{line}\n}}\n")).len()
    }

    #[test]
    fn words_of_a_constant_are_reported() {
        for line in [
            "assert!(notes[0].contains(\"keep the colors they were read with\"));",
            "assert!(!notes.iter().any(|n| n.contains(\"inks couldn't be converted\")));",
            "assert!(notes[0].starts_with(\"the inks couldn't be\"));",
            "assert!(notes[0].ends_with(&\"they were read with\"));",
            "let kept = notes.iter().filter(|n| n.contains(\"so they keep the \\\n    colors\")).count();",
        ] {
            assert_eq!(count(CODE, line), 1, "{line}");
        }
    }

    #[test]
    fn other_texts_are_not_reported() {
        for line in [
            "assert!(notes[0].contains(INKS_KEPT));",
            "assert!(notes[0].contains(\"keeps the colors it was read with\"));",
            "assert!(notes[0].contains(\"keep the\"));",
            "assert!(notes[0].contains(\"no inks\"));",
            "assert!(notes[0].contains(&format!(\"keep the colors they were read with {n}\")));",
            "show(\"keep the colors they were read with\");",
        ] {
            assert_eq!(count(CODE, line), 0, "{line}");
        }
    }

    #[test]
    fn only_messages_that_ship_as_one_text_count() {
        let line = "assert!(notes[0].contains(\"the rest was left out\"));";
        for code in [
            "static CUT: &'static str = \"the rest was left out at the limit\";",
            "impl Reader {\n    const CUT: &str = \"the rest was left out at the limit\";\n}",
            "const CUT: &str = \"the rest was \\\n    left out\";",
            "const CUT: &str /* The note. */ = \"the rest was left out\";",
            "const CUT: &str\n    // The note.\n    = \"the rest was left out\";",
            "const CUT: &str= \"the rest was left out\";",
        ] {
            assert_eq!(super::holders(&[("crates/x/src/load.rs".to_owned(), code.to_owned())]).len(), 1, "{code}");
            assert_eq!(count(code, line), 1, "{code}");
        }
        for code in [
            "const USAGE: &str = \"read <file>\\nthe rest was left out\";",
            "const CUT: &[&str] = &[\"the rest was left out\"];",
            "const CUT: &str = concat!(\"the rest was left out\", \".\");",
            "fn cut() -> String { \"the rest was left out\".to_owned() }",
            "#[cfg(test)]\nconst CUT: &str = \"the rest was left out\";",
            "#[cfg(test)]\nmod tests {\n    const CUT: &str = \"the rest was left out\";\n}",
        ] {
            assert_eq!(count(code, line), 0, "{code}");
        }
    }

    #[test]
    fn a_module_that_only_tests_load_holds_no_messages() {
        let files = [("crates/x/src/samples.rs".to_owned(), CODE.to_owned())];
        assert_eq!(super::holders(&files), ["crates/x/src/samples.rs"]);
        let messages = |pred: &str| super::messages(&files, &[(files[0].0.clone(), vec![pred.to_owned()])].into());
        assert_eq!(messages("unix")["crates/x"].len(), 1);
        assert!(messages("test").is_empty());
    }

    #[test]
    fn the_messages_of_another_crate_and_shipped_calls_are_left_out() {
        let files = [("crates/x/src/load.rs".to_owned(), CODE.to_owned())];
        let checks = "crates/x/src/checks.rs";
        let module_cfgs = [(checks.to_owned(), vec!["test".to_owned()])].into();
        let ctx = Ctx { messages: super::messages(&files, &HashMap::new()), module_cfgs, ..Ctx::default() };
        let found = |path: &str| {
            let src = "fn kept(note: &str) -> bool {\n    note.contains(\"keep the colors they were read with\")\n}\n";
            lint_file(path, src, &ctx).iter().filter(|h| h.rule.id() == "copied-message").count()
        };
        assert_eq!(found("crates/x/tests/load.rs"), 1);
        assert_eq!(found(checks), 1, "a module that only tests load");
        assert_eq!(found("crates/x/src/show.rs"), 0);
        assert_eq!(found("crates/y/tests/load.rs"), 0);
    }

    #[test]
    fn the_hit_names_the_constant_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\n    assert!(notes[0].contains(\n        \"keep the colors they were read with\",\n    ));\n}\n";
        let found = hits_beside(CODE, src);
        assert_eq!(found.iter().map(|h| (h.line, h.last, h.test.as_str())).collect::<Vec<_>>(), [(3, 4, "t")]);
        assert!(found[0].note.contains("`INKS_KEPT`"), "{}", found[0].note);
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[6].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("copied-message") && failed.contains("the constant"), "{failed}");
        let allowed = src.replace("    assert!", "    // test-lint: allow copied-message the wording is what the test is about\n    assert!");
        assert_ne!(src, allowed);
        assert_eq!(hits_beside(CODE, &allowed), []);
    }
}
