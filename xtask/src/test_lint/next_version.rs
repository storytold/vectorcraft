//! The `next-version` rule: a test of a file from a later version that writes the number of the next one.
//!
//! `assert!(matches!(load(&array(7)), Err(FormatError::TooNew(7))))` passes while the format is at version 6.
//! The change that adds version 7 breaks it, although nothing about files from a later version changed. With
//! two such changes open at once, each passes alone and the second one breaks the main branch.
//!
//! In test code, the rule reports a version below [`FAR`]:
//!
//! - `Err(…TooNew(7))` in a `matches!` or as a compared operand of an assertion;
//! - a `"version": 2` in a row or in the arguments of a call that also has a text which says that the file is of a
//!   newer or later version, as in `(json!({"format": "presets", "version": 2}), "newer")`.
//!
//! It does not report a `TooNew` that the test makes to look at its message or to convert it, one that the test rules
//! out with `assert_ne!`, `assert!(!matches!(…))` or `assert!(matches!(…) == false)`, version 1, or a number that the test calculates, such as
//! `VERSION + 1`.

use super::flow::{Span, path_start};
use super::os_paths::is_group;
use super::repeat_scan::is_negated;
use super::{File, Hit, Rule, contains, enclosing_open, in_regions, is_assert_macro, is_ident, mask_parts, matching, skip_ws, split_args, words};

/// The first number that no format is about to reach.
const FAR: u32 = 20;

/// The error of a reader that gets a file of a later version.
const TOO_NEW: &[u8] = b"TooNew";

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let mut hits = refused(file);
    hits.extend(rows(file));
    hits
}

fn hit(file: &File, at: usize, version: u32) -> Hit {
    file.hit(at, Rule::NextVersion, file.test_at(at), format!("version {version} stands for a later version until the format gets there"))
}

/// The number at `at`, when it is one that a format can reach soon.
fn near(text: &[u8], at: usize) -> Option<u32> {
    let digits = text[at..].iter().take_while(|c| c.is_ascii_digit()).count();
    let cut = text.get(at + digits).is_some_and(|&c| is_ident(c) || c == b'.');
    let version = std::str::from_utf8(&text[at..at + digits]).ok()?.parse().ok()?;
    (!cut && (2..FAR).contains(&version)).then_some(version)
}

/// The versions in the `Err(…TooNew(7))` that a test expects.
fn refused(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let mut hits = vec![];
    for at in words(m, TOO_NEW, 0, m.len()) {
        let open = skip_ws(m, at + TOO_NEW.len());
        if m.get(open) != Some(&b'(') || !in_regions(&file.regions, at) {
            continue;
        }
        let number = skip_ws(m, open + 1);
        let Some(version) = near(m, number).filter(|_| matching(m, open) == Some(skip_ws(m, digits_end(m, number)))) else { continue };
        if is_expected(m, at) {
            let mut found = hit(file, at, version);
            found.last = file.lines.of(number);
            hits.push(found);
        }
    }
    hits
}

fn digits_end(m: &[u8], at: usize) -> usize {
    at + m[at..].iter().take_while(|c| c.is_ascii_digit()).count()
}

/// Whether the variant at `at` is, with the variants around it, the pattern of a `matches!` or a compared operand of
/// an assertion, and in an `Err`. An assertion that the error is another one does not expect it.
fn is_expected(m: &[u8], at: usize) -> bool {
    let (mut inner, mut refused) = (at, false);
    while let Some(open) = enclosing_open(m, inner).filter(|&open| m[open] == b'(') {
        let head = m[..open].trim_ascii_end();
        let is_macro = head.ends_with(b"!");
        let head = if is_macro { head[..head.len() - 1].trim_ascii_end() } else { head };
        let (before, name) = head.split_at(head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count());
        if is_macro {
            let name = String::from_utf8_lossy(name);
            // `assert!(!matches!(…))` and `assert_ne!` check that the reader does not refuse the version.
            if name.ends_with("_ne") || is_ruled_out(m, path_start(m, before.len()), open) {
                return false;
            }
            // The first operand of a `matches!` is the value, which the test can make itself.
            let is_pattern = || {
                let value = matching(m, open).and_then(|close| split_args(m, open + 1, close).first().copied());
                value.is_some_and(|(_, end)| end <= inner)
            };
            return refused && (name == "matches" && is_pattern() || is_assert_macro(&name) && name != "assert");
        }
        if !name.first().is_some_and(u8::is_ascii_uppercase) {
            return false;
        }
        refused |= name == b"Err";
        inner = open;
    }
    false
}

/// Whether the macro from `from`, with its arguments at `open`, is in the condition of an `assert!` that holds when the
/// macro gives `false`: `assert!(!matches!(…))` or `assert!(matches!(…) == false)`.
fn is_ruled_out(m: &[u8], from: usize, open: usize) -> bool {
    let mut around = enclosing_open(m, from);
    while let Some(group) = around.filter(|&group| is_group(m, group)) {
        around = enclosing_open(m, group);
    }
    let asserts = |open: usize| m[..open].trim_ascii_end().strip_suffix(b"!").is_some_and(|head| head.trim_ascii_end().ends_with(b"assert"));
    around.is_some_and(asserts) && is_negated(m, from, open).is_some_and(|(negated, _)| negated)
}

/// The versions in the rows and calls whose text says that they are of a later version.
fn rows(file: &File) -> Vec<Hit> {
    let (m, src) = (&file.m, file.src);
    if !contains(src, b"version\\\"") && !contains(src, b"\"version\"") {
        return vec![];
    }
    let code = mask_parts(&String::from_utf8_lossy(src), true, false);
    let mut hits: Vec<Hit> = vec![];
    for word in [&b"newer"[..], b"later version"] {
        let mut from = 0;
        while let Some(at) = super::find(src, word, from) {
            from = at + word.len();
            // In a string, not in code or a comment.
            if m[at] != b' ' || !in_regions(&file.regions, at) {
                continue;
            }
            let Some(open) = enclosing_open(m, at).filter(|&open| m[open] == b'(') else { continue };
            let Some(close) = matching(m, open) else { continue };
            let parts = split_args(m, open + 1, close);
            if !parts.iter().any(|&part| says_later(file, part, at)) {
                continue;
            }
            let others = parts.into_iter().filter(|&(from, to)| !(from..to).contains(&at));
            let Some((place, version)) = others.filter_map(|part| last_version(&code, part)).next_back() else { continue };
            if !hits.iter().any(|hit| hit.line == file.lines.of(place)) {
                let mut found = hit(file, place, version);
                (found.first, found.last) = (found.line.min(file.lines.of(at)), found.line.max(file.lines.of(at)));
                hits.push(found);
            }
        }
    }
    hits
}

/// Whether the part is one string, with `at` in it, that says that something is of a later version.
fn says_later(file: &File, (from, to): Span, at: usize) -> bool {
    let from = skip_ws(&file.m, from);
    let part = file.m[from..to].trim_ascii_end();
    let is_text = part.len() > 1 && part.starts_with(b"\"") && part.ends_with(b"\"") && !part[1..part.len() - 1].contains(&b'"');
    let text = String::from_utf8_lossy(&file.src[from..from + part.len()]);
    (from..from + part.len()).contains(&at) && is_text && (text == "\"newer\"" || text.contains("newer version") || text.contains("later version"))
}

/// The last `"version": 7` of the part, also in a string (`\"version\": 7`), when its number is a [`near`] one and the
/// whole value. `src` is the source without its comments.
fn last_version(src: &[u8], (from, to): Span) -> Option<(usize, u32)> {
    let mut last = None;
    let mut next = from;
    while let Some(at) = super::find(&src[..to], b"version", next) {
        next = at + b"version".len();
        let quoted = src[..at].ends_with(b"\"");
        let rest = &src[next..to];
        let rest = rest.strip_prefix(b"\\\"").or_else(|| rest.strip_prefix(b"\"")).map(<[u8]>::trim_ascii_start);
        let Some(value) = rest.and_then(|rest| rest.strip_prefix(b":")).map(<[u8]>::trim_ascii_start).filter(|_| quoted) else { continue };
        let number = to - value.len();
        // `2 + VERSION` stays above the version.
        let after = src[digits_end(src, number)..to].trim_ascii_start();
        let calculated = after.first().is_some_and(|c| b"+-*/%&|^<>".contains(c));
        last = Some((number, near(&src[..to], number).filter(|_| !calculated)));
    }
    last.and_then(|(at, version)| Some((at, version?)))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "next-version").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn the_number_of_the_next_version_is_reported() {
        for body in [
            // As they were in the tests of the format, of the tracing presets and of the preferences.
            "assert!(matches!(load(&array(7)), Err(FormatError::TooNew(7))));",
            "assert!(matches!(preview_checked(&newer), Err(FormatError::TooNew(7))));",
            "let bad = [\n    (json!({\"format\": \"vctracepresets\", \"version\": 2, \"presets\": []}).to_string(), \"newer\"),\n];",
            "let cases = vec![(json!({\"data\": file(json!({\"uiAccent\": \"blue\"})).replace(\"\\\"version\\\":1\", \"\\\"version\\\":2\")}), \
             \"newer version of VectorCraft (version 2)\")];",
            "assert!(matches!(open(&bytes), Err(QuickLookError::Format(FormatError::TooNew(8)))), \"{bytes:?}\");",
            "assert_eq!(read(&bytes), Err(Error::TooNew(3)));",
            "if !matches!(read(&bytes), Err(Error::TooNew(3))) { panic!(\"version 3 opened\"); }",
            // Two negations expect the error again.
            "assert!(!matches!(read(&bytes), Err(Error::TooNew(3))) == false);",
            "assert!(!(!matches!(read(&bytes), Err(Error::TooNew(3)))), \"version 3 opened\");",
            "assert!(!false == matches!(read(&bytes), Err(Error::TooNew(3))));",
            "assert!(matches!(read(&bytes), Err(Error::TooNew(3))) == false.then_some(()).is_none());",
            "let bad = [(json!({\"version\": 2 /* previously \"version\": 99 */}), \"newer\")];",
            "let bad = [(json!({\"version\": 2 /* the next one */, \"presets\": []}), \"newer\")];",
            "assert_eq!(read(r#\"{\"version\": 3}\"#).unwrap_err(), \"the action set file needs a later version of VectorCraft\");",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_far_or_calculated_version_is_not_reported() {
        for body in [
            "assert!(matches!(load(&array(99)), Err(FormatError::TooNew(99))));",
            "assert!(matches!(load(&array(VERSION + 1)), Err(FormatError::TooNew(v)) if v == VERSION + 1));",
            "assert_eq!(read(&bytes), Err(Error::TooNew(VERSION + 1)));",
            "assert!(matches!(load(&bytes), Err(FormatError::TooNew(_))));",
            // The version is not refused.
            "assert_ne!(read(&array(3)), Err(FormatError::TooNew(3)));",
            "assert!(!matches!(load(&array(3)), Err(FormatError::TooNew(3))));",
            "debug_assert!( ! matches!(load(&array(3)), Err(FormatError::TooNew(3))), \"an old file\");",
            "assert!(matches!(load(&array(3)), Err(FormatError::TooNew(3))) == false);",
            "assert!(!true == matches!(load(&array(3)), Err(FormatError::TooNew(3))), \"an old file\");",
            "assert!(!(matches!(load(&array(3)), Err(FormatError::TooNew(3)))));",
            // The test makes the error.
            "assert!(matches!(FormatError::from(craft::Error::TooNew(9)), FormatError::TooNew(9)));",
            "assert_eq!(FormatError::TooNew(9).to_string(), \"needs a newer app\");",
            "assert_eq!(message(&Err(FormatError::TooNew(9))), \"needs a newer app\");",
            "let e: Result<(), _> = Err(FormatError::TooNew(9));",
            "assert!(matches!(Err::<(), _>(FormatError::TooNew(9)), Err(e) if e.is_refusal()));",
            "assert!(matches!(Err(FormatError::TooNew(9)), Outcome::Refused));",
            "let bad = [(json!({\"format\": \"vctracepresets\", \"version\": 99, \"presets\": []}).to_string(), \"newer\")];",
            "let bad = [(json!({\"format\": \"vctracepresets\", \"version\": VERSION + 1}).to_string(), \"newer\")];",
            "let bad = [(json!({\"format\": \"other\", \"version\": 2}).to_string(), \"not a tracing presets file\")];",
            "let bad = [(json!({\"version\": 2}).to_string(), \"older\"), (json!({\"version\": 99}).to_string(), \"newer\")];",
            // A version of something else, and the word in what the test reads.
            "let bad = [(json!({\"defaultsVersion\": 3, \"conversion\": 2}), \"a newer version is kept\")];",
            "let kept = keep(json!({\"version\": 2, \"note\": \"from a later version\"}));",
            "let old = [(json!({\"version\": 1}), \"a newer version reads it\")];",
            "assert!(matches!(load(&bytes), Err(FormatError::BadVersion(7))));",
            // No code.
            "let note = \"Err(FormatError::TooNew(7))\";",
            "// (json!({\"version\": 2}), \"newer\")",
            "let bad = [(read(/* \"version\": 2 */), \"newer\")];",
            "let bad = [(json!({\"version\": VERSION + 1 /* used to be \"version\": 2 */}), \"newer\")];",
            "let bad = [(json!({\"version\": 2 + VERSION}), \"newer\")];",
            "let bad = [(json!({\"version\": 2 /* and the current one */ + VERSION}), \"newer\")];",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let ships = "fn read() -> bool {\nmatches!(load(&bytes), Err(FormatError::TooNew(7)))\n}\n";
        assert_eq!(lint_file("crates/x/src/read.rs", ships, &Ctx::default()).len(), 0);
    }

    #[test]
    fn the_hit_is_the_number_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet bad = [\n(json!({\"version\": 2}),\n\"newer\"),\n];\nassert!(matches!(load(&b), Err(E::TooNew(7))));\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        let note = |version: u32| format!("version {version} stands for a later version until the format gets there");
        assert_eq!(shown, [(4, "t", note(2).as_str()), (7, "t", note(7).as_str())]);
        assert!(touches(&found[0], Some(&[5].into())), "the text");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let split = hits("#[test]\nfn t() {\nassert!(matches!(load(&b), Err(E::TooNew(\n7\n))));\n}\n");
        assert_eq!(split.len(), 1);
        assert!(touches(&split[0], Some(&[4].into())), "the number on its own line");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("next-version") && failed.contains("VERSION + 1"), "{failed}");
        let reason = "// test-lint: allow next-version no version comes after it\n";
        let allowed = src.replace("(json!", &format!("{reason}(json!")).replace("assert!", &format!("{reason}assert!"));
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
