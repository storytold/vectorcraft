//! The `link-time` rule: two documents that each link a file the test has just written, compared
//! whole.
//!
//! A link keeps its file's modification time only when it reads the file at least 2 s after that
//! time (`STAMP_SETTLE_MS` in `crates/engine/src/cmd/links.rs`). A test that places a new file in
//! one session and then in another, and compares the two documents, fails on a busy machine when the
//! 2 s pass between the two reads: only the second link has a time. A file with an old modification
//! time gives both links the same one.
//!
//! The rule reports a comparison (`assert_eq!(a, b)`, or `==` in an `assert!`) when all of these
//! hold:
//!
//! - The two sides are the same expression of two different locals, and it reads a document:
//!   `*a.doc == *b.doc`, or `state(&a) == state(&b)` with a function or closure of the file that
//!   copies one.
//! - The test, or a function of its file that it calls, writes a file (`write`) and runs
//!   `file.place`, not only with `"link": false`.
//! - None of them sets a file time (`set_modified`, `set_times`, or a `settle` helper) or runs links
//!   on a clock of the test (`test_clock`). The rule does not check which file gets the time, or
//!   which placement has `"link": false`.
//!
//! It does not report two copies of one session's document, such as the ones before and after Undo:
//! only a second read of the file can change the time.

use super::reach::Functions;
use super::{File, Hit, Rule, contains, is_ident, literals_in, macro_calls, matching, norm, top_level_at, words};

type Span = (usize, usize);

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if file.tests.is_empty() || !contains(file.src, b"\"file.place") {
        return vec![];
    }
    let functions = Functions::of(m);
    let mut hits: Vec<Hit> = vec![];
    for t in &file.tests {
        let Some((at, a, b)) = comparisons(file, (t.open, t.close)).into_iter().find(|(_, side, _)| reads_document(m, &functions, *side)) else {
            continue;
        };
        let reached = functions.reached((t.open, t.close));
        let called = |names: &[&str]| reached.iter().any(|&body| functions.calls_in(body).iter().any(|call| names.contains(&call.name.as_str())));
        let named = |word: &[u8]| reached.iter().any(|&(from, to)| !words(m, word, from, to).is_empty());
        let places = reached.iter().any(|&(from, to)| literals_in(file.src, m, from, to).iter().any(|text| *text == b"file.place"));
        // Placed art without a link keeps no file time.
        let gives = |text: &str| reached.iter().any(|&(from, to)| norm(&file.src[from..=to.min(m.len() - 1)]).contains(text));
        let embedded = gives("\"link\":false") && !gives("\"link\":true");
        if !places || embedded || !called(&["write"]) || called(&["settle", "set_modified", "set_times"]) || named(b"test_clock") {
            continue;
        }
        let side = |(from, to): Span| norm(&m[from..to]);
        let note = format!("compares the documents of `{}` and `{}`, whose links read a file this test has just written", side(a), side(b));
        let mut hit = file.hit(at, Rule::LinkTime, &t.name, note);
        // The function that writes the file can be what changed.
        for &(from, to) in &reached {
            hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
        }
        hit.gates.extend(file.lines.of(t.attr)..=file.lines.of(t.close));
        hits.push(hit);
    }
    hits
}

/// The comparisons in the assertions of `span` whose sides are one expression of two locals: the
/// place and the two sides.
fn comparisons(file: &File, (from, to): Span) -> Vec<(usize, Span, Span)> {
    let m = &file.m;
    let mut out = vec![];
    for call in macro_calls(m, from, to) {
        match (call.name.trim_start_matches("debug_").trim_start_matches("prop_"), &call.args[..]) {
            ("assert_eq", &[a, b, ..]) => out.push((call.at, a, b)),
            ("assert", &[(start, end), ..]) => {
                let Ok(condition) = std::str::from_utf8(&m[start..end]) else { continue };
                let mut part = start;
                for stop in top_level_at(condition, "&&").into_iter().map(|p| start + p).chain([end]) {
                    if let [equals] = top_level_at(&condition[part - start..stop - start], "==")[..] {
                        out.push((call.at, (part, part + equals), (part + equals + 2, stop)));
                    }
                    part = (stop + 2).min(end);
                }
            }
            _ => {}
        }
    }
    out.retain(|&(_, a, b)| differ_in_one_name(&names(&m[a.0..a.1]), &names(&m[b.0..b.1])));
    out
}

/// The identifiers of `text` and the runs of other characters between them.
fn names(text: &[u8]) -> Vec<String> {
    let text = norm(text);
    let mut out: Vec<String> = vec![];
    for c in text.chars() {
        let word = |c: char| c.is_alphanumeric() || c == '_';
        match out.last_mut() {
            Some(last) if last.chars().next_back().is_some_and(word) == word(c) => last.push(c),
            _ => out.push(c.into()),
        }
    }
    out
}

/// Whether `a` and `b` are the same but for one local.
fn differ_in_one_name(a: &[String], b: &[String]) -> bool {
    let mut apart = a.iter().zip(b).enumerate().filter(|(_, (a, b))| a != b);
    let Some((i, (x, y))) = apart.next() else { return false };
    let local = |name: &str| name.bytes().all(is_ident) && !name.starts_with(|c: char| c.is_ascii_digit() || c.is_uppercase());
    // Not a field, a method or a function.
    let used = i == 0 || !a[i - 1].ends_with(['.', ':']);
    a.len() == b.len() && apart.next().is_none() && used && local(x) && local(y) && !a.get(i + 1).is_some_and(|next| next.starts_with('('))
}

/// Whether the expression at `span` gives a whole document: a `.doc`, or a call of a function of the
/// file that copies one.
fn reads_document(m: &[u8], functions: &Functions, (from, to): Span) -> bool {
    let text = norm(&m[from..to]);
    // `*a.doc`, `a.doc.clone()`, `undated(&a.doc)`.
    let whole = text.trim_start_matches(['*', '&']).trim_end_matches(".clone()");
    let call = whole.find('(').filter(|&open| {
        let name = &whole[..open];
        !name.is_empty() && name.bytes().all(is_ident) && matching(whole.as_bytes(), open) == Some(whole.len() - 1)
    });
    let Some(open) = call else { return whole.ends_with(".doc") };
    // A function that reads something else of the document can compare it without the times.
    functions.named(&whole[..open]).any(|f| {
        let body = norm(&m[f.body.0..(f.body.1 + 1).min(m.len())]);
        let copied = f.params.iter().any(|param| body.contains(&format!("={param}.clone();")));
        copied || body.contains(".doc).clone()") || body.contains(".doc.clone()")
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// The line and note of each `link-time` hit of `src`.
    fn found(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "link-time").map(|h| (h.line, h.note)).collect()
    }

    const STATE: &str = "fn state(app: &App) -> (Document, usize) {\n    let st = app.session.doc().unwrap();\n    let mut doc = (*st.doc).clone();\n    \
                         doc.metadata.created = None;\n    (doc, st.history.undo.len())\n}\n";
    const SAVED: &str = "fn saved(name: &str, bytes: &[u8]) -> String {\n    let path = dir().join(name);\n    std::fs::write(&path, bytes).unwrap();\n    \
                         path.to_string_lossy().into_owned()\n}\n";

    /// The test of a file placed off the UI thread, which failed on a busy machine.
    fn placed_apart(compare: &str) -> String {
        format!(
            "{STATE}{SAVED}#[test]\nfn places_as_one_read_at_once() {{\n    let p = json!({{\"path\": saved(\"a.tif\", &tiff())}});\n    \
             let mut at_once = app(false);\n    at_once.run(\"file.place\", p.clone()).unwrap();\n    let mut app = app(true);\n    \
             start(&mut app, &p);\n    {compare}\n}}\n"
        )
    }

    #[test]
    fn two_sessions_that_place_a_new_file_are_found_and_an_old_file_time_passes() {
        let src = placed_apart("assert!(state(&app) == state(&at_once), \"placed as at once\");");
        let note = "compares the documents of `state(&app)` and `state(&at_once)`, whose links read a file this test has just written";
        assert_eq!(found(&src), [(19, note.to_owned())]);
        for time in ["crate::tests_folder::settle(&path);", "file.set_modified(old).unwrap();"] {
            let settled = src.replace("bytes).unwrap();\n", &format!("bytes).unwrap();\n    {time}\n"));
            assert_ne!(settled, src);
            assert!(found(&settled).is_empty(), "{time}");
        }
    }

    #[test]
    fn every_way_to_compare_the_documents_is_read() {
        for apart in [
            "assert_eq!(state(&app), state(&at_once));",
            "assert!(ready && *app.doc == *at_once.doc);",
            "assert_eq!(app.doc().unwrap().doc, at_once.doc().unwrap().doc, \"{name}\");",
            "let undated = |d: &Document| {\nlet mut d = d.clone();\nd.metadata.created = None;\nd\n};\nassert!(undated(&a.doc) == undated(&b.doc));",
        ] {
            assert_eq!(found(&placed_apart(apart)).len(), 1, "{apart}");
        }
        for fine in [
            // One session's document: Undo gives the time back with the link.
            "let before = state(&app);\napp.run(\"edit.undo\");\nassert!(state(&app) == before);",
            "assert_eq!(state(&app), state(&app));",
            "assert_eq!(app.doc.layers, at_once.doc.layers);",
            "assert_eq!(names(&app), names(&at_once));",
            "assert_eq!(outline(&app.doc), outline(&at_once.doc));",
            "assert!(state(&app) != state(&at_once));",
        ] {
            assert!(found(&placed_apart(fine)).is_empty(), "{fine}");
        }
    }

    /// Documents that link nothing the test wrote are equal whenever they are read.
    #[test]
    fn a_test_that_writes_or_places_no_file_passes() {
        let src = placed_apart("assert!(state(&app) == state(&at_once));");
        assert_eq!(found(&src).len(), 1);
        assert!(found(&src.replace("std::fs::write(&path, bytes)", "keep(&path, bytes)")).is_empty());
        assert!(found(&src.replace("\"file.place\"", "\"shape.rectangle\"")).is_empty());
        assert!(found(&src.replace("{\"path\":", "{\"link\": false, \"path\":")).is_empty(), "embedded, so no link has a time");
        assert!(found(&src.replace("\"file.place\"", "\"file.place.info\"")).is_empty(), "a query places nothing");
        // Another test of the file places one.
        let other = src.replace("\"file.place\"", "\"shape.rectangle\"") + "#[test]\nfn u() { assert_eq!(run(\"file.place\"), 1); }\n";
        assert!(found(&other).is_empty());
    }

    #[test]
    fn a_change_of_the_helper_that_writes_counts_and_a_reason_allows_it() {
        let src = placed_apart("assert!(state(&app) == state(&at_once));");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "link-time").unwrap();
        let write = src.lines().position(|line| line.contains("fs::write")).unwrap() + 1;
        assert!(touches(hit, Some(&[write].into())), "the line that writes the file");
        let failed = finish(&hits, 0, 1, "main").unwrap_err();
        assert!(failed.contains("link-time") && failed.contains("set_modified"), "{failed}");
        let allowed = src.replace("    assert!", "    // test-lint: allow link-time the file is embedded, so no link reads it\n    assert!");
        assert!(found(&allowed).is_empty());
    }
}
