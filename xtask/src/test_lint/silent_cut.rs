//! The `silent-cut` rule: a reader of files that stops at a limit and does not say so.
//!
//! `if self.stops.len() >= MAX_STOPS { return; }` leaves out the rest of a gradient, and nobody who opens
//! the file learns of it. An import warns when it leaves something out (AGENTS.md).
//!
//! The rule reads the shipped code of the readers: files in `import` and `fileio` folders, `import*.rs`,
//! and the crates of [`CRATES`]. It reports
//!
//! - a length that is compared with a constant named `MAX` or `LIMIT` (`>=`, `>` or `==`), when all that
//!   follows is a bare `return` or `break`;
//! - `.take(MAX_…)` on a list that a `for` goes through or that is collected.
//!
//! It does not report a function that names what it does with the rest: one with a word such as
//! `warnings`, `note`, `cut`, `truncated` or `left_out` in the names of its code, or with an `Err`. A
//! `take` is also left out when the function compares something with the same limit, and when it takes characters,
//! bytes or the end of a list. A limit in a function that the reader calls, and a `return` with a value,
//! are not found.

use super::flow::{Callable, Span, arguments, callables, path_start, receiver};
use super::loops::{Loop, constant, loops, shipped};
use super::{File, Hit, Rule, calls_at, contains, enclosing_open, ident_char, is_ident, matching, norm, skip_turbofish, skip_ws, words};

/// The crates that read a format, without an `import` folder.
const CRATES: &[&str] = &["crates/affinity/", "crates/freehand/"];

/// Words between the `_` of a name that say what becomes of the rest: `notes` of `import_notes`, but not
/// of `footnotes`.
const SAYS: &[&str] = &[
    "cut",
    "dropped",
    "err",
    "error",
    "errors",
    "lost",
    "note",
    "notes",
    "omitted",
    "report",
    "reported",
    "skipped",
    "truncate",
    "truncated",
    "warn",
    "warned",
    "warning",
    "warnings",
];

/// The same in several words, anywhere in a name.
const SAYS_WHOLE: &[&str] = &["left_out", "over_limit", "too_many"];

/// What takes a part of a text, or the end of a list.
const PARTS: &[&str] = &[".chars()", ".char_indices()", ".bytes()", ".rev()"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !is_reader(file.path) || !(contains(&file.m, b"MAX") || contains(&file.m, b"LIMIT")) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let (all, functions) = (loops(m), callables(m));
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        let found = match name.as_str() {
            "len" if method => stops(m, at).map(|end| (end, None)),
            "take" if method => takes(m, &all, at).map(|(end, limit)| (end, Some(limit))),
            _ => None,
        };
        let Some((end, taken)) = found else { continue };
        // The function around it, also around a closure that has a name.
        let around = functions.iter().filter(|c| c.scope.is_none() && c.body.0 < at && at < c.body.1).max_by_key(|c| c.body.0);
        let Some(around) = around else { continue };
        if says(m, around) || taken.is_some_and(|limit| compared(m, around, &limit)) {
            continue;
        }
        let mut hit = file.hit(at, Rule::SilentCut, "", format!("`{}` leaves out what is past the limit and does not say so", around.name));
        hit.last = file.lines.of(end);
        hits.push(hit);
    }
    hits
}

/// Whether the file reads what another app wrote.
fn is_reader(path: &str) -> bool {
    path.split('/').any(|part| part.starts_with("import") || part == "fileio") || CRATES.iter().any(|dir| path.starts_with(dir))
}

/// Where the block ends that only leaves the function or the loop when the `len()` at `at` has come to
/// a limit: `if out.len() >= MAX_ROWS { break; }`.
fn stops(m: &[u8], at: usize) -> Option<usize> {
    let call = matching(m, skip_ws(m, at + "len".len()))?;
    let compare = skip_ws(m, call + 1);
    let right = [&b">="[..], b"==", b">"].iter().find(|op| m[compare..].starts_with(op)).map(|op| skip_ws(m, compare + op.len()))?;
    let end = right + m[right..].iter().take_while(|&&c| is_ident(c) || c == b':').count();
    if !is_limit(&m[right..end]) {
        return None;
    }
    // The rest of the condition.
    let open = end + m[end..].iter().position(|c| matches!(c, b'{' | b'}' | b';'))?;
    let close = matching(m, open).filter(|_| m[open] == b'{' && !contains(&m[end..open], b"=>"))?;
    let body = String::from_utf8_lossy(&m[open + 1..close]);
    let body = body.trim_start().trim_end_matches(|c: char| c.is_whitespace() || c == ';');
    let label =
        body.strip_prefix("break").and_then(|rest| rest.trim_start().strip_prefix('\'')).map(|label| label.strip_prefix("r#").unwrap_or(label));
    let leaves = matches!(body, "return" | "break") || label.is_some_and(|label| !label.is_empty() && label.chars().all(ident_char));
    (leaves && is_condition(m, at, open)).then_some(close)
}

/// Whether the code at `at` is a part of the condition of the block at `open`, and no argument of a call
/// in it: `on && (rows.len() >= MAX_ROWS || done)`, and not `check(rows.len() >= MAX_ROWS)`.
fn is_condition(m: &[u8], at: usize, open: usize) -> bool {
    let block = enclosing_open(m, open);
    let mut around = enclosing_open(m, at);
    while around != block {
        let Some(paren) = around.filter(|&paren| m[paren] == b'(') else { return false };
        let before = m[..paren].trim_ascii_end();
        // A bare `if` starts a condition. A raw identifier such as `r#if` can name a function.
        let is_if = !before.ends_with(b"r#if") && !words(m, b"if", before.len().saturating_sub(2), before.len()).is_empty();
        if before.last().is_some_and(|&c| is_ident(c) || c == b'!') && !is_if {
            return false;
        }
        around = enclosing_open(m, paren);
    }
    true
}

/// The closing `)` of `collect` or the closing `}` of the `for` body, and the limit passed to `take`.
fn takes(m: &[u8], all: &[Loop], at: usize) -> Option<(usize, String)> {
    let [(from, to)] = arguments(m, at)[..] else { return None };
    let limit = m[from..to].trim_ascii();
    let list = receiver(m, at);
    if !is_limit(limit) || PARTS.iter().any(|part| norm(&m[list.0..list.1]).contains(part)) {
        return None;
    }
    // From the `)` of the call: a `,` can stand after the limit.
    let mut next = skip_ws(m, matching(m, skip_turbofish(m, skip_ws(m, at + "take".len())))? + 1);
    let limit = String::from_utf8_lossy(limit.rsplit(|&c| c == b':').next().unwrap_or(limit)).into_owned();
    // The methods after it: `.map(…).collect::<Vec<_>>()`.
    while m.get(next) == Some(&b'.') {
        let name = skip_ws(m, next + 1);
        let end = name + m[name..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_turbofish(m, skip_ws(m, end));
        let close = matching(m, open).filter(|_| m[open] == b'(')?;
        if &m[name..end] == b"collect" {
            return Some((close, limit));
        }
        next = skip_ws(m, close + 1);
    }
    all.iter().find(|l| l.open == next).map(|l| (l.close, limit))
}

/// Whether the path names a constant for the most of something: `MAX_ROWS`, `brush::MAX_BRUSHES`.
fn is_limit(path: &[u8]) -> bool {
    let path = String::from_utf8_lossy(path);
    let name = path.rsplit("::").next().unwrap_or_default();
    constant(&path) && name.split('_').any(|part| part == "MAX" || part == "LIMIT")
}

/// Whether the function compares something with the limit: `list.len() > MAX_ROWS`.
fn compared(m: &[u8], c: &Callable, limit: &str) -> bool {
    words(m, limit.as_bytes(), c.body.0, c.body.1).into_iter().any(|at| {
        let before = m[..path_start(m, at)].trim_ascii_end();
        let after = &m[skip_ws(m, at + limit.len())..];
        let operators = [&b"<"[..], b">", b"<=", b">=", b"==", b"!="];
        // The `=>` of a match arm compares nothing, and neither do a shift and `read::<MAX_ROWS>(…)`.
        let left = !after.starts_with(b"<<") && !after.starts_with(b">>") && operators.iter().any(|op| after.starts_with(op));
        let right = ![&b"=>"[..], b"<<", b">>", b"<<=", b">>="].iter().any(|op| before.ends_with(op));
        (left || right && operators.iter().any(|op| before.ends_with(op))) && !before.ends_with(b"::<")
    })
}

/// Whether a name in the function says what becomes of the rest ([`SAYS`], [`SAYS_WHOLE`]).
fn says(m: &[u8], c: &Callable) -> bool {
    let (from, to): Span = c.body;
    m[from..to].split(|&c| !is_ident(c)).any(|name| {
        // A limit can have such a word too: `MAX_NOTES`.
        if is_limit(name) {
            return false;
        }
        let name = String::from_utf8_lossy(name).to_ascii_lowercase();
        name.split('_').any(|part| SAYS.contains(&part)) || SAYS_WHOLE.iter().any(|s| name.contains(s))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "silent-cut").collect()
    }

    /// How many hits a method of a reader with the body `body` has.
    fn count(body: &str) -> usize {
        hits_in("crates/x/src/import/read.rs", &format!("impl Reader {{\nfn rows(&mut self, list: &[Row]) {{\n{body}\n}}\n}}\n")).len()
    }

    #[test]
    fn a_reader_that_stops_at_a_limit_is_reported() {
        for body in [
            "if self.rows.len() >= MAX_ROWS { return; }\nself.rows.push(row);",
            "for row in list { if self.rows.len() == limits::MAX_ROWS { break; } self.rows.push(row); }",
            "'all: for s in list { for r in s { if out.len() >= Self::ROW_LIMIT { break 'all } out.push(r); } }",
            "if !self.on || self.rows.len() >= MAX_ROWS || depth > 4 {\n// The rest.\nreturn;\n}",
            "if (self.rows.len() >= MAX_ROWS || done) && self.on { return; }",
            "for row in list.iter().take(MAX_ROWS) { self.rows.push(row.clone()); }",
            "for (i, row) in list.iter().take(MAX_ROWS).enumerate() { self.set(i, row); }",
            "self.rows = list.iter().take(MAX_ROWS).cloned().collect();",
            "let mut out = Vec::with_capacity(MAX_ROWS);\nfor row in list.iter().take(MAX_ROWS) { out.push(row); }",
            "self.rows = list.iter().take(\nMAX_ROWS,\n).cloned().collect();",
            "let rows = list\n.iter()\n.take(MAX_ROWS)\n.map(|r| (r.a, r.b))\n.collect::<Vec<_>>();",
        ] {
            assert_eq!(count(body), 1, "{body}");
        }
    }

    #[test]
    fn a_reader_that_says_what_it_left_out_is_not_reported() {
        for body in [
            "if self.rows.len() >= MAX_ROWS { self.cut = true; return; }",
            "if self.rows.len() >= MAX_ROWS { return Err(TOO_MANY); }",
            "if self.rows.len() >= MAX_ROWS { return; }\nif list.len() > 1 { self.warnings.push(ROWS); }",
            "self.rows_left_out |= list.len() > 9;\nfor row in list.iter().take(MAX_ROWS) { self.rows.push(row.clone()); }",
            "let more = list.len() > MAX_ROWS;\nself.rows = list.iter().take(MAX_ROWS).cloned().collect();\nself.more(more);",
            "self.more(MAX_ROWS <= list.len());\nself.rows = list.iter().take(MAX_ROWS).cloned().collect();",
        ] {
            assert_eq!(count(body), 0, "{body}");
        }
        // A name that only holds the letters of such a word says nothing.
        assert_eq!(count("self.execute(footnotes);\nif self.rows.len() >= MAX_ROWS { return; }"), 1);
        assert_eq!(count("if self.rows.len() >= MAX_NOTES { return; }"), 1);
        // The `=>` of a match arm compares nothing.
        let arm = |value: &str| {
            count(&format!("let cap = match kind {{ Full => {value}, _ => 4 }};\nself.rows = list.iter().take(MAX_ROWS).cloned().collect();"))
        };
        assert_eq!((arm("MAX_ROWS"), arm("MAX_ROWS > list.len()")), (1, 0));
        // A shift compares nothing.
        for size in ["MAX_ROWS >> 1", "MAX_ROWS << 1", "1 << MAX_ROWS", "size >> MAX_ROWS"] {
            let body = format!("let mut out = Vec::with_capacity({size});\nfor row in list.iter().take(MAX_ROWS) {{ out.push(row); }}");
            assert_eq!(count(&body), 1, "{size}");
        }
    }

    #[test]
    fn a_limit_that_leaves_nothing_of_the_list_out_is_not_reported() {
        for body in [
            "if self.rows.len() >= MAX_ROWS { self.flush(); }",
            "let rows = 'out: loop { if self.rows.len() >= MAX_ROWS { break 'out rows; } self.rows.push(row); };",
            "if self.rows.len() >= MAX_ROWS { self.flush(); } else if done { return; }",
            "if self.full(self.rows.len() >= MAX_ROWS) && done { return; }",
            "if !(self.rows.len() >= MAX_ROWS) { return; }",
            "if self.rows.len() >= width { return; }",
            "if self.rows.len() < MAX_ROWS { return; }",
            "if self.rows.len() == ROWS { return; }",
            "let full = self.rows.len() >= MAX_ROWS;\nif list.is_empty() { return; }",
            "match self.rows.len() == MAX_ROWS { true => {} _ => { return; } }",
            "let near = list.iter().take(MAX_ROWS).any(|r| r.near(at));",
            "for row in list.iter().rev().take(MAX_ROWS) { self.look(row); }",
            "let name: String = name.chars().take(MAX_NAME).collect();",
            "for row in list.iter().take(count) { self.rows.push(row.clone()); }",
        ] {
            assert_eq!(count(body), 0, "{body}");
        }
    }

    #[test]
    fn only_the_readers_of_files_are_read() {
        let src = "fn rows(out: &mut Vec<Row>) {\nif out.len() >= MAX_ROWS { return; }\n}\n";
        for path in [
            "crates/pdf/src/import_text.rs",
            "crates/cad/src/import/entity.rs",
            "crates/engine/src/cmd/fileio/cdr.rs",
            "crates/freehand/src/model.rs",
        ] {
            assert_eq!(hits_in(path, src).len(), 1, "{path}");
        }
        for path in ["crates/pdf/src/export/nodes.rs", "crates/render/src/lib.rs", "crates/svg/src/import/tests.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in("crates/pdf/src/import.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_covers_the_block_and_takes_a_reason() {
        let src = "fn rows(out: &mut Vec<Row>) {\nlet n = 1;\nif out.len() >= MAX_ROWS {\n    return;\n}\nout.push(n);\n}\n";
        let found = hits_in("crates/x/src/import.rs", src);
        assert_eq!(found.iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(3, 5)]);
        assert!(found[0].note.contains("`rows`"), "{}", found[0].note);
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[6].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("silent-cut") && failed.contains("warning"), "{failed}");
        let allowed = src.replace("if out", "// test-lint: allow silent-cut the rows after these are never shown\nif out");
        assert_ne!(src, allowed);
        assert_eq!(hits_in("crates/x/src/import.rs", &allowed), []);

        let src = "fn rows(list: Vec<Row>) -> Vec<Row> {\n    list.into_iter().take(MAX_ROWS)\n        .collect()\n}\n";
        let found = hits_in("crates/x/src/import.rs", src);
        assert_eq!(found.iter().map(|h| (h.line, h.last)).collect::<Vec<_>>(), [(2, 3)]);

        let src = "fn rows(list: &[Row], out: &mut Vec<Row>) {\n    for row in list.iter().take(MAX_ROWS) {\n        out.push(row);\n    }\n    out.sort();\n}\n";
        let found = hits_in("crates/x/src/import.rs", src);
        assert!(touches(&found[0], Some(&[3].into())) && !touches(&found[0], Some(&[5].into())), "the body of the loop");
    }
}
