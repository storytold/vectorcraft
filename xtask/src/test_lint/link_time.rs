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
//!   copies one. One that only reads fields or calls methods of its copy, such as
//!   `doc.layers.len()`, passes.
//! - The test, or a function of its file that it calls, writes a file (`write`) and runs
//!   `file.place`, not only with `"link": false`.
//! - None of them sets a file time (`set_modified`, `set_times`, or a `settle` helper) or runs links
//!   on a clock of the test (`test_clock`). The rule does not check which file gets the time, or
//!   which placement has `"link": false`.
//!
//! It does not report two copies of one session's document, such as the ones before and after Undo:
//! only a second read of the file can change the time.

use super::reach::{Function, Functions, run_code};
use super::{
    File, Hit, Rule, contains, enclosing_open, is_ident, let_pattern_end, literals_in, macro_calls, matching, norm, skip_ws, statement_end,
    statement_start, top_level_at, words,
};

type Span = (usize, usize);

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if file.tests.is_empty() || !contains(file.src, b"\"file.place") {
        return vec![];
    }
    let m = &run_code(&file.m);
    // The source without the code that never runs.
    let src: Vec<u8> = file.src.iter().zip(file.m.iter().zip(m)).map(|(&c, (all, run))| if all == run { c } else { b' ' }).collect();
    let functions = Functions::of(m);
    let mut hits: Vec<Hit> = vec![];
    for t in &file.tests {
        let compared = comparisons(m, (t.open, t.close)).into_iter().find(|(_, side, _)| reads_document(&src, m, &functions, *side));
        let Some((at, a, b)) = compared else { continue };
        let reached = functions.reached((t.open, t.close));
        let called = |names: &[&str]| reached.iter().any(|&body| functions.calls_in(body).iter().any(|call| names.contains(&call.name.as_str())));
        let named = |word: &[u8]| reached.iter().any(|&(from, to)| !words(m, word, from, to).is_empty());
        let places = reached.iter().any(|&(from, to)| literals_in(file.src, m, from, to).iter().any(|text| *text == b"file.place"));
        // Placed art without a link keeps no file time.
        let gives = |text: &str| reached.iter().any(|&(from, to)| norm(&src[from..=to.min(m.len() - 1)]).contains(text));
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
fn comparisons(m: &[u8], (from, to): Span) -> Vec<(usize, Span, Span)> {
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
    out.retain(|&(at, a, b)| {
        let (a, b) = (names(&m[a.0..a.1]), names(&m[b.0..b.1]));
        differ_in_one_name(&a, &b) && !a.iter().zip(&b).any(|(x, y)| x != y && read_from_one_value(m, (from, at), x, y))
    });
    out
}

/// Whether the locals `x` and `y` are read from one value in the same way, such as the `s` of
/// `let before = s.doc().unwrap().clone()` and `let after = s.doc().unwrap().clone()`.
fn read_from_one_value(m: &[u8], (from, to): Span, x: &str, y: &str) -> bool {
    let value = |name: &str| {
        let at = words(m, name.as_bytes(), from, to).into_iter().rfind(|&at| is_bound(m, at))?;
        let eq = let_pattern_end(m, at);
        (m.get(eq) == Some(&b'=')).then(|| norm(&m[eq + 1..statement_end(m, eq)]))
    };
    // A call (`app(true)`) makes a value of its own each time.
    let read =
        |value: &String| value.trim_start_matches(['*', '&', '(']).trim_start_matches(|c: char| c.is_alphanumeric() || c == '_').starts_with('.');
    value(x).filter(read).is_some_and(|value_x| value(y) == Some(value_x))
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
fn reads_document(src: &[u8], m: &[u8], functions: &Functions, (from, to): Span) -> bool {
    let text = norm(&m[from..to]);
    // `*a.doc`, `a.doc.clone()`, `undated(&a.doc)`.
    let whole = text.trim_start_matches(['*', '&']).trim_end_matches(".clone()");
    let call = whole.find('(').filter(|&open| {
        let name = &whole[..open];
        !name.is_empty() && name.bytes().all(is_ident) && matching(whole.as_bytes(), open) == Some(whole.len() - 1)
    });
    let Some(open) = call else { return whole.ends_with(".doc") };
    // A function that reads something else of the document can compare it without the times.
    functions.named(&whole[..open]).any(|f| copies_document(src, m, f))
}

/// Whether `f` copies a document, a `.doc` or one of its parameters, and uses the copy whole.
fn copies_document(src: &[u8], m: &[u8], f: &Function) -> bool {
    let to = (f.body.1 + 1).min(m.len());
    words(m, b"clone", f.body.0, to).into_iter().any(|at| {
        let Some(source) = m[f.body.0..at].trim_ascii_end().strip_suffix(b".") else { return false };
        let after = skip_ws(m, at + "clone".len());
        let Some(call) = matching(m, after).filter(|_| m[after] == b'(') else { return false };
        // `(*st.doc).clone()`, and not a part of the copy (`a.doc.clone().layers`).
        let source = source.trim_ascii_end();
        let inner = source.strip_suffix(b")").unwrap_or(source);
        let document = inner.ends_with(b".doc") || f.params.iter().any(|param| copies_parameter(m, f, source, param));
        document && m.get(skip_ws(m, call + 1)) != Some(&b'.') && used_whole(src, m, (f.body.0, to), at)
    })
}

/// Whether `source`, the text of the body of `f` before a `.clone()`, ends with its parameter
/// `param`, which holds a document: by its type, or without one in `let … = param.clone()`.
fn copies_parameter(m: &[u8], f: &Function, source: &[u8], param: &str) -> bool {
    let Some(before) = source.strip_suffix(param.as_bytes()).filter(|before| !before.last().is_some_and(|&c| is_ident(c) || c == b'.')) else {
        return false;
    };
    // An earlier statement can give the name of the parameter to a local.
    let statement = statement_start(m, f.body.0, f.body.0 + before.len());
    let shadowed = words(m, param.as_bytes(), f.body.0, statement).into_iter().any(|at| is_bound(m, at));
    let typed = words(m, param.as_bytes(), f.span.0, f.body.0).into_iter().find_map(|at| {
        let colon = skip_ws(m, at + param.len());
        m[colon..f.body.0.max(colon)].strip_prefix(b":")
    });
    let document = match typed {
        Some(typed) => {
            let end = typed.iter().position(|c| matches!(c, b',' | b')' | b'|')).unwrap_or(typed.len());
            !words(typed, b"Document", 0, end).is_empty()
        }
        None => before.trim_ascii_end().ends_with(b"="),
    };
    document && !shadowed
}

/// Whether the name at `at` is the one that a `let` binds.
fn is_bound(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    let before = before.strip_suffix(b"mut").map_or(before, |before| before.trim_ascii_end());
    before.strip_suffix(b"let").is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c)))
}

/// Whether the copy made at `at`, in the body `m[open..to]`, is used whole: every use counts but a
/// field or a method of the local that holds it.
fn used_whole(src: &[u8], m: &[u8], (open, to): Span, at: usize) -> bool {
    let statement = |at: usize| {
        let mut start = skip_ws(m, statement_start(m, open, at));
        // `#[allow(…)] let doc = …`
        while m[start..].starts_with(b"#[") {
            start = skip_ws(m, matching(m, start + 1).map_or(at, |close| close + 1));
        }
        start
    };
    let is_let = |start: usize| words(m, b"let", start, at).first() == Some(&start);
    let mut start = statement(at);
    // `let doc = match a { Some(st) => st.doc.clone(), … }`: the value of a block is the local's.
    let mut after = skip_ws(m, at + "clone()".len());
    while m.get(after) == Some(&b')') {
        after = skip_ws(m, after + 1);
    }
    let value = matches!(m.get(after), Some(b'}' | b',')) && words(m, b"return", start, at).is_empty();
    while value && !is_let(start) {
        let Some(block) = enclosing_open(m, start).filter(|&block| block > open) else { return true };
        start = statement(block);
    }
    if !is_let(start) {
        return true;
    }
    let name = skip_ws(m, start + "let".len());
    let pattern = m[name..let_pattern_end(m, name).min(to)].split(|&c| c == b':').next().unwrap_or_default().trim_ascii();
    let local = pattern.strip_prefix(b"mut ").unwrap_or(pattern).trim_ascii();
    if local.is_empty() || !local.iter().all(|&c| is_ident(c)) {
        return true;
    }
    let block = enclosing_open(m, start);
    let mut end = block.and_then(|block| matching(m, block)).map_or(to, |close| close.min(to));
    let after = statement_end(m, start);
    // `format!("{doc:?}")`
    let captured = |end: &[u8]| contains(&src[after.min(to)..to], &[b"{", local, end].concat());
    if captured(b"}") || captured(b":") {
        return true;
    }
    for used in words(m, local, after, end) {
        if used >= end {
            break;
        }
        let after = skip_ws(m, used + local.len());
        if is_bound(m, used) {
            // The name stands for something else after this statement.
            if enclosing_open(m, used) == block {
                end = statement_end(m, used).min(end);
            }
            continue;
        }
        // Another value's field, or the label of one.
        let before = m[..used].trim_ascii_end();
        let field = before.ends_with(b".") && !before.ends_with(b"..");
        if field || m[after..].starts_with(b":") && !m[after..].starts_with(b"::") {
            continue;
        }
        // `doc.layers`, `doc.clone().layers`, but not `doc.clone()`.
        let next = norm(&m[after..end.max(after)]);
        if !next.strip_prefix(".clone()").unwrap_or(&next).starts_with('.') {
            return true;
        }
    }
    false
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
            "assert!(ready &&&app.doc == &at_once.doc);",
            "let a = app.doc().unwrap().clone();\nlet b = at_once.doc().unwrap().clone();\nassert!(*a.doc == *b.doc);",
            "let a = placed(&p);\nlet b = placed(&p);\nassert!(*a.doc == *b.doc);",
            "assert_eq!(app.doc().unwrap().doc, at_once.doc().unwrap().doc, \"{name}\");",
            "let undated = |d: &Document| {\nlet mut d = d.clone();\nd.metadata.created = None;\nd\n};\nassert!(undated(&a.doc) == undated(&b.doc));",
        ] {
            assert_eq!(found(&placed_apart(apart)).len(), 1, "{apart}");
        }
        for fine in [
            // One session's document: Undo gives the time back with the link.
            "let before = state(&app);\napp.run(\"edit.undo\");\nassert!(state(&app) == before);",
            "let before = app.doc().unwrap().clone();\napp.run(\"edit.undo\");\nlet after = app.doc().unwrap().clone();\nassert!(*after.doc == *before.doc);",
            "assert_eq!(state(&app), state(&app));",
            "assert_eq!(app.doc.layers, at_once.doc.layers);",
            "assert_eq!(names(&app), names(&at_once));",
            "assert_eq!(outline(&app.doc), outline(&at_once.doc));",
            "assert!(state(&app) != state(&at_once));",
        ] {
            assert!(found(&placed_apart(fine)).is_empty(), "{fine}");
        }
    }

    /// A copy that a helper makes to count something is no part of what is compared.
    #[test]
    fn a_helper_that_reads_only_parts_of_its_copy_passes() {
        let with = |helper: &str| placed_apart(&format!("let of = {helper};\nassert_eq!(of(&app), of(&at_once));"));
        for whole in [
            "|a: &App| a.doc.clone()",
            "|a: &App| -> Document { (*a.session.doc).clone() }",
            "|a: &App| { let doc = a.doc.clone(); for l in &doc.layers { check(l); } (1, Some(doc)) }",
            "|a: &App| { let doc: Document = a.doc.clone(); if ready { check(1); } return doc; }",
            "|a: &App| { let doc = a.doc.clone(); let doc = doc; [doc] }",
            "|d: &Document| (d.layers.len(), d.clone())",
            "|a: &App| { let d = a.doc.clone(); serde_json::to_value(&d) }",
            "|a: &App| { let d = a.doc.clone(); (d.layers.len(), d.clone()) }",
            "|a: &App| { let (d, n) = (a.doc.clone(), 1); d }",
            "|a: &App| { #[allow(unused_mut)] let mut d = a.doc.clone(); d }",
            "|a: &App| { let elsewhere = a.doc.clone(); elsewhere }",
            "|a: &App| { let mut d = a.doc().map(|st| (*st.doc).clone()).unwrap(); d.metadata.created = None; d }",
            "|a: &App| match a.doc() { Ok(st) => Some((*st.doc).clone()), Err(_) => None }",
            "|a: &App| { if let Ok(st) = a.doc() { return Some(st.doc.clone()); } None }",
            "|a: &App| { let d = match a.doc() { Some(st) => (*st.doc).clone(), None => return None }; Some(d) }",
            "|a: &App| { let d = a.doc.clone(); Document { created: None, ..d } }",
            "|a: &App| { let d = a.doc.clone(); format!(\"{d:?}\") }",
        ] {
            assert_eq!(found(&with(whole)).len(), 1, "{whole}");
        }
        for part in [
            "|a: &App| { let d = a.doc.clone(); d.layers.len() }",
            "|d: &Document| { let d = d.clone(); (d.layers.len(), d.name) }",
            "|a: &App| { let d = a.doc.clone(); let d = d.layers.len(); d }",
            "|a: &App| { let d = a.doc.clone(); for l in &d.layers { check(l); } a.d }",
            "|d: &Document| { let d = d.layers.len(); (d.clone(), 1) }",
            "|v: &Vec<String>| { let v = v.clone(); (v.len(), v) }",
            "|a: &App| { let elsewhere = a.doc.clone(); elsewhere.layers.len() }",
            "|a: &App| { let d = match a.doc() { Some(st) => (*st.doc).clone(), None => return 0 }; d.layers.len() }",
            "|a: &App| { let d = { let st = a.doc().unwrap(); st.doc.clone() }; d.layers.len() }",
            "|a: &App| if a.doc.clone().is_empty() { 1 } else { 2 }",
        ] {
            assert!(found(&with(part)).is_empty(), "{part}");
        }
        let counts = placed_apart("assert_eq!(state(&app), state(&at_once));").replace("(doc, st.", "(doc.layers.len(), st.");
        assert!(found(&counts).is_empty(), "a function that counts the copy's layers");
    }

    /// A closure that nothing calls sets no file time and places nothing.
    #[test]
    fn code_that_never_runs_neither_excuses_nor_makes_a_hit() {
        let src = placed_apart("assert!(state(&app) == state(&at_once));");
        let before = |line: &str| src.replace("    let mut at_once", &format!("    {line}\n    let mut at_once"));
        for unrun in ["let _set = || file.set_modified(old).unwrap();", "let _p = || json!({\"link\": false});", "let _ = || test_clock();"] {
            assert_eq!(found(&before(unrun)).len(), 1, "{unrun}");
        }
        assert!(found(&before("let set = || file.set_modified(old).unwrap();\n    set();")).is_empty());
        let unplaced = src.replace("at_once.run(\"file.place\", p.clone()).unwrap();", "let _place = || at_once.run(\"file.place\", p.clone());");
        assert_ne!(unplaced, src);
        assert!(found(&unplaced).is_empty(), "nothing is placed");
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
