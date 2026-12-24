//! The `export-date` rule: two exported files that each take their dates from the clock, compared
//! whole.
//!
//! `document.export` writes the time of writing, in whole seconds, into a PDF, an EPS and an AI
//! file, legacy or not, and `vectorcraft_pdf::export` does so for `PdfOptions` without `created`.
//! Two such files of one document differ when a second passes between them. `assert_eq!` then fails,
//! and `assert_ne!` passes although the art is the same.
//!
//! The rule reads the assertions that two values are equal or differ, outside closures. It follows
//! each side through the locals of the test and through the functions and closures of its file, with
//! the format or the options they are given, to the call that writes the file. The text or the bytes
//! of the whole file count, in base64 or decoded.
//!
//! These are not reported:
//!
//! - A side that is anything else than the whole file, such as the pages read back from it or the
//!   file without the lines that hold the dates.
//! - A side the rule cannot follow, such as a `let mut`, a helper of another file or one that
//!   returns early, or options it cannot read.
//! - An SVG, a PNG and the other formats, which hold no date, and two files of two formats.
//! - Every comparison of a test when the test, or a function of its file that it calls, mentions
//!   `created`, `modified`, `metadata`, `output_time`, `SOURCE_DATE_EPOCH` or `cfg`.

use super::document_date::{Code, Source, Span};
use super::{File, Hit, Rule, contains, enclosing_open, is_ident, matching, norm, skip_ws, split_args, words};

/// How many locals and calls one value is followed through.
const FUEL: usize = 12;

/// The format of an AI file with `"aiVersion": "7"`, which is another one than the PDF-compatible
/// `ai`.
const LEGACY: &str = "legacy ai";

/// Calls after the file that give all of it.
const COPIES: &[&[u8]] = &[
    b".unwrap()",
    b"?",
    b".to_vec()",
    b".to_owned()",
    b".to_string()",
    b".into_owned()",
    b".into_bytes()",
    b".as_bytes()",
    b".as_slice()",
    b".as_str()",
];

/// The body of a function or closure the rule reads, with what its call gives it.
struct Frame<'f> {
    code: Code,
    args: Vec<Span>,
    /// The body with the call, and its place there. A test has none.
    caller: Option<(&'f Frame<'f>, usize)>,
}

/// A file with the dates of the clock: its format, and the calls that lead to the one that writes it.
struct Dated {
    format: String,
    path: Vec<usize>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if ![&b"document.export"[..], b"export(", b"export_pdf"].iter().any(|word| contains(file.src, word)) {
        return vec![];
    }
    let Some(source) = Source::new(file) else { return vec![] };
    let exports = Exports { source, in_pdf: file.path.starts_with("crates/pdf/") };
    let source = &exports.source;
    let mut hits: Vec<Hit> = vec![];
    for t in &file.tests {
        let code = Code { params: (t.open, t.open), body: (t.open + 1, t.close) };
        let test = Frame { code, args: vec![], caller: None };
        let pairs = [("==", "fail"), ("!=", "pass")];
        let found: Vec<_> = pairs
            .into_iter()
            .flat_map(|(operator, end)| source.compared(code, operator).into_iter().map(move |pair| (end, pair)))
            .filter_map(|(end, (at, a, b))| Some((end, at, exports.dated(&test, a, at, FUEL)?, exports.dated(&test, b, at, FUEL)?)))
            .filter(|(_, _, a, b)| a.format == b.format && a.path != b.path)
            .collect();
        if found.is_empty() || source.reached(code).into_iter().chain([code]).any(|code| exports.unclear(code)) {
            continue;
        }
        for (end, at, a, b) in found {
            let format = if a.format == LEGACY { "legacy AI".to_owned() } else { a.format.to_uppercase() };
            let note = format!("compares two whole {format} exports, which hold the clock's date: it can {end} on the date alone");
            let mut hit = file.hit(at, Rule::ExportDate, &t.name, note);
            hit.gates = source.gates(file, t, a.path.iter().chain(&b.path));
            // One line can hold two comparisons (`assert!(a == b && c == d)`).
            match hits.iter_mut().find(|other| other.line == hit.line) {
                Some(other) => other.gates.extend(hit.gates),
                None => hits.push(hit),
            }
        }
    }
    hits
}

struct Exports<'a> {
    source: Source<'a>,
    /// Whether a bare `export` can be the PDF writer's.
    in_pdf: bool,
}

impl Exports<'_> {
    /// Whether the date in a file that `code` writes can come from somewhere else than the clock, or
    /// some builds leave out a part of `code`.
    fn unclear(&self, code: Code) -> bool {
        ["created", "modified", "metadata", "output_time", "SOURCE_DATE_EPOCH", "cfg"].iter().any(|word| {
            // `created: None` is the clock's date too.
            let clock = |at: &usize| norm(&self.source.m[*at..code.body.1.min(at + 40)]).starts_with("created:None");
            !words(&self.source.text, word.as_bytes(), code.body.0, code.body.1).iter().all(clock)
        })
    }

    /// The file that `span`, read at `at`, is all of.
    fn dated(&self, frame: &Frame, span: Span, at: usize, fuel: usize) -> Option<Dated> {
        let fuel = fuel.checked_sub(1)?;
        let m = self.source.m;
        let (from, to) = self.whole(span);
        let text = norm(&m[from..to]);
        if is_name(&text) {
            let (frame, span, at) = self.follow(frame, &text, at)?;
            return self.dated(frame, span, at, fuel);
        }
        let close = to.checked_sub(1).filter(|&close| close > from && m[close] == b')')?;
        let open = enclosing_open(m, close).filter(|&open| open > from && matching(m, open) == Some(close))?;
        let args = arguments(m, open, close);
        let head = norm(&m[from..open]);
        if head.ends_with(".execute") || head.ends_with(".run") {
            let [command, params] = args[..] else { return None };
            let own = match self.string(frame, command, from, fuel)?.as_str() {
                "document.export" => None,
                "document.exportPdf" => Some("pdf"),
                "document.exportEps" => Some("eps"),
                _ => return None,
            };
            let format = self.format(frame, params, from, own, fuel)?;
            return ["pdf", "eps", "ai", LEGACY].contains(&format.as_str()).then(|| Dated { format, path: vec![from] });
        }
        if !head.bytes().all(|c| is_ident(c) || c == b':') {
            return None;
        }
        // A function or closure of the file comes before one of the same name elsewhere.
        if let Some(code) = self.source.callee(frame.code, &head, from) {
            let called = Frame { code, args, caller: Some((frame, from)) };
            let tail = self.source.tail(code)?;
            let mut dated = self.dated(&called, tail, tail.0, fuel)?;
            // A function that gives back a file it was given writes no other one.
            if dated.path.first().is_some_and(|at| (code.body.0..code.body.1).contains(at)) {
                dated.path.insert(0, from);
            }
            return Some(dated);
        }
        let name = head.rsplit("::").next().unwrap_or_default();
        if head == name && self.source.functions.contains_key(name) {
            return None;
        }
        if name == "base64_decode" || ["String::from_utf8", "String::from_utf8_lossy"].iter().any(|text| head.ends_with(text)) {
            let [bytes] = args[..] else { return None };
            return self.dated(frame, bytes, from, fuel);
        }
        let writes = name == "export_pdf" || head == "vectorcraft_pdf::export" || self.in_pdf && matches!(&head[..], "export" | "crate::export");
        let [_, options] = args[..] else { return None };
        (writes && self.undated(frame, options, from, fuel)?).then(|| Dated { format: "pdf".into(), path: vec![from] })
    }

    /// `span` without what is around the value and the calls that give all of it.
    fn whole(&self, span: Span) -> Span {
        let m = self.source.m;
        let (mut from, mut to) = span;
        loop {
            (from, to) = self.source.bare((from, to));
            let text = &m[from..to];
            if let Some(rest) = COPIES.iter().find_map(|copy| text.strip_suffix(*copy)) {
                to = from + rest.len();
                continue;
            }
            // `.expect("…")` and `["dataBase64"]`, whose literals are blank in masked text.
            let Some(open) = to.checked_sub(1).filter(|&close| close > from).and_then(|close| enclosing_open(m, close)) else { return (from, to) };
            let head = m[from..open.max(from)].trim_ascii_end();
            if open > from && m[open] == b'(' && head.ends_with(b".expect") {
                to = from + head.len() - ".expect".len();
            } else if open > from && self.source.text[open..to] == *b"[\"dataBase64\"]" {
                to = open;
            } else {
                return (from, to);
            }
        }
    }

    /// Where the value of the local or parameter `name`, read at `at`, is written. A `let mut` can
    /// change before it is compared.
    fn follow<'f>(&self, frame: &'f Frame<'f>, name: &str, at: usize) -> Option<(&'f Frame<'f>, Span, usize)> {
        let m = self.source.m;
        if let Some(bound) = self.source.local(frame.code, name, at) {
            let equals = bound + m[bound..frame.code.body.1].iter().position(|&c| c == b'=')?;
            if self.source.assigned(frame.code, name) || !words(m, b"mut", bound, equals).is_empty() {
                return None;
            }
            let (value, None) = self.source.value(bound, name)? else { return None };
            return Some((frame, value, bound));
        }
        let index = self.source.parameter(frame.code, name, at)?;
        let (caller, call) = frame.caller?;
        Some((caller, *frame.args.get(index)?, call))
    }

    /// The text of the string that `span`, read at `at`, is.
    fn string(&self, frame: &Frame, span: Span, at: usize, fuel: usize) -> Option<String> {
        let fuel = fuel.checked_sub(1)?;
        let (from, to) = self.source.bare(span);
        let text = &self.source.text[from..to];
        if let Some(text) = text.strip_prefix(b"\"").and_then(|text| text.strip_suffix(b"\"")) {
            return (!text.contains(&b'"')).then(|| String::from_utf8_lossy(text).into_owned());
        }
        let name = norm(&self.source.m[from..to]);
        let (frame, span, at) = is_name(&name).then(|| self.follow(frame, &name, at))??;
        self.string(frame, span, at, fuel)
    }

    /// The format that the parameters `span` of an export command ask for, or the command's `own`,
    /// when the file's bytes come back.
    fn format(&self, frame: &Frame, span: Span, at: usize, own: Option<&str>, fuel: usize) -> Option<String> {
        let fuel = fuel.checked_sub(1)?;
        let m = self.source.m;
        let (from, to) = self.source.bare(span);
        let text = norm(&m[from..to]);
        if is_name(&text) {
            let (frame, span, at) = self.follow(frame, &text, at)?;
            return self.format(frame, span, at, own, fuel);
        }
        if !text.strip_prefix("serde_json::").unwrap_or(&text).starts_with("json!({") {
            return None;
        }
        let brace = from + m[from..to].iter().position(|&c| c == b'{')?;
        let (mut format, mut legacy) = (None, false);
        for (a, b) in arguments(m, brace, matching(m, brace)?) {
            // Every key is written out, so none can be another `format`.
            let colon = a + m[a..b].iter().position(|&c| c == b':')?;
            match self.source.text[a..colon].trim_ascii() {
                b"\"format\"" => format = Some(self.string(frame, (colon + 1, b), at, fuel)?),
                b"\"path\"" => return None,
                b"\"aiVersion\"" => match self.source.text[colon + 1..b].trim_ascii() {
                    b"null" | b"\"pdf\"" => legacy = false,
                    b"7" | b"\"7\"" => legacy = true,
                    _ => return None,
                },
                key if key.starts_with(b"\"") => {}
                _ => return None,
            }
        }
        // The command takes `PDF` and `.pdf` too.
        let format = own.map(str::to_owned).or(format)?.trim().trim_start_matches('.').to_ascii_lowercase();
        Some(if legacy && format == "ai" { LEGACY.to_owned() } else { format })
    }

    /// Whether the `PdfOptions` that `span`, read at `at`, is have no `created`.
    fn undated(&self, frame: &Frame, span: Span, at: usize, fuel: usize) -> Option<bool> {
        let fuel = fuel.checked_sub(1)?;
        let m = self.source.m;
        let (from, to) = self.source.bare(span);
        let text = norm(&m[from..to]);
        if is_name(&text) {
            let (frame, span, at) = self.follow(frame, &text, at)?;
            return self.undated(frame, span, at, fuel);
        }
        let text = text.strip_prefix("vectorcraft_pdf::").unwrap_or(&text);
        if ["Default::default()", "PdfOptions::default()", "PdfOptions::uncompressed()"].contains(&text) {
            return Some(true);
        }
        if !text.starts_with("PdfOptions{") {
            return None;
        }
        let brace = from + m[from..to].iter().position(|&c| c == b'{')?;
        for (a, b) in arguments(m, brace, matching(m, brace)?) {
            let field = m[a..b].trim_ascii();
            if let Some(base) = field.strip_prefix(b"..") {
                return self.undated(frame, (b - m[a..b].trim_ascii_start().len() + (field.len() - base.len()), b), at, fuel);
            }
            if field.starts_with(b"created") {
                return Some(norm(field) == "created:None");
            }
        }
        Some(true)
    }
}

fn is_name(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(is_ident) && !text.starts_with(|c: char| c.is_ascii_digit())
}

/// The arguments or fields between the brackets at `open` and `close`.
fn arguments(m: &[u8], open: usize, close: usize) -> Vec<Span> {
    split_args(m, open + 1, close).into_iter().filter(|&(a, b)| skip_ws(m, a) < b).collect()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn notes_at(path: &str, src: &str) -> Vec<String> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "export-date").map(|h| h.note).collect()
    }

    /// How many hits a test with `body` has, next to a function that exports.
    fn in_test(body: &str) -> usize {
        notes_at("crates/x/src/tests.rs", &format!("{EXPORT}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    const EXPORT: &str = "fn export(s: &mut Session, format: &str) -> Vec<u8> {\n    \
         let r = s.execute(\"document.export\", &json!({\"format\": format, \"scale\": 2})).unwrap();\n    \
         vectorcraft_format::base64_decode(r[\"dataBase64\"].as_str().unwrap()).unwrap()\n}\n";

    #[test]
    fn two_exports_with_the_clocks_date_are_found() {
        for (body, end) in [("assert_eq!(a, b);", "fail"), ("assert_ne!(a, b, \"the ring\");", "pass"), ("assert!(a == b);", "fail")] {
            let src = format!("{EXPORT}#[test]\nfn t() {{\nlet a = export(&mut s, \"pdf\");\nlet b = export(&mut s, \"pdf\");\n{body}\n}}\n");
            let note = format!("compares two whole PDF exports, which hold the clock's date: it can {end} on the date alone");
            assert_eq!(notes_at("crates/x/src/tests.rs", &src), [note], "{body}");
        }
        let version = |version: &str| format!("s.execute(\"document.export\", &json!({{\"format\": \"ai\", \"aiVersion\": {version}}})).unwrap()");
        for (first, second, format) in
            [("\"7\"", "7", Some("legacy AI")), ("null", "\"pdf\"", Some("AI")), ("\"7\"", "null", None), ("7", "old", None)]
        {
            let src = format!("#[test]\nfn t() {{\nassert_ne!({}, {});\n}}\n", version(first), version(second));
            let note =
                format.map(|format| format!("compares two whole {format} exports, which hold the clock's date: it can pass on the date alone"));
            assert_eq!(notes_at("crates/x/src/tests.rs", &src), Vec::from_iter(note), "{first}, {second}");
        }
        for body in [
            "assert_eq!(export(&mut s, \"eps\"), export(&mut s, \"eps\"));",
            "assert_eq!(export(&mut s, \"PDF\"), export(&mut s, \".pdf\"));",
            "let a = export(&mut s, \"ai\");\nchange(&mut s);\nassert!(a != export(&mut s, \"ai\"));",
            "let write = |s: &mut Session| String::from_utf8(export(s, \"eps\")).unwrap();\nlet a = write(&mut s);\nlet b = write(&mut s);\n\
             assert_eq!(a.as_bytes(), b.as_bytes());",
            "let write = |s: &mut Session, kind: &str| -> Vec<u8> {\nlet file = export(s, kind);\nfile.to_vec()\n};\n\
             let a = write(&mut s, \"pdf\");\nassert_ne!(a, write(&mut s, \"pdf\"));",
            "let a = s.execute(\"document.export\", &json!({\"format\": \"pdf\"})).unwrap();\n\
             let b = s.execute(\"document.export\", &json!({\"format\": \"pdf\"})).unwrap();\nassert_eq!(a[\"dataBase64\"], b[\"dataBase64\"]);",
            "let a = s.execute(\"document.exportEps\", &json!({})).unwrap();\n\
             let b = s.execute(\"document.exportEps\", &json!({\"thumbnails\": false})).unwrap();\nassert_ne!(a[\"dataBase64\"], b[\"dataBase64\"]);",
            "let a = vectorcraft_pdf::export(&d, &vectorcraft_pdf::PdfOptions::uncompressed()).unwrap();\n\
             let b = vectorcraft_pdf::export(&d, &Default::default()).unwrap();\nassert_eq!(a, b);",
            "let write = |d: &Document| vectorcraft_pdf::export(d, &Default::default()).unwrap();\nassert_eq!(write(&a), write(&b));",
            "let options = PdfOptions { created: None, ..fixed() };\nassert_eq!(export_pdf(&a, &options).unwrap(), export_pdf(&b, &options).unwrap());",
            "let options = PdfOptions { title: None, ..PdfOptions::default() };\n\
             assert_eq!(crate::export_pdf(&a, &options).expect(\"a file\"), crate::export_pdf(&b, &options).expect(\"a file\"));",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        let two = "#[test]\nfn t() {\nassert_eq!(export(&a, &PdfOptions::default()).unwrap(), export(&b, &PdfOptions::default()).unwrap());\n}\n";
        assert_eq!(notes_at("crates/pdf/src/tests.rs", two).len(), 1, "the PDF writer's own export");
        assert_eq!(notes_at("crates/x/src/tests.rs", two).len(), 0, "an unknown export");
    }

    /// Files of one date, files without one, and values the rule cannot follow.
    #[test]
    fn exports_of_one_date_and_unknown_ones_pass() {
        for body in [
            "let a = export(&mut s, \"svg\");\nlet b = export(&mut s, \"svg\");\nassert_eq!(a, b);",
            "let a = export(&mut s, \"pdf\");\nlet b = export(&mut s, \"eps\");\nassert_ne!(a, b);",
            "let a = export(&mut s, \"pdf\");\nlet b = a.clone();\nassert_eq!(a, b);",
            "let a = export(&mut s, \"pdf\");\nassert_eq!(a, written(&s));",
            "let same = |file: &[u8]| file.to_vec();\nlet a = export(&mut s, \"pdf\");\nassert_eq!(a, same(&a));",
            "let a = undated(&export(&mut s, \"pdf\"));\nlet b = undated(&export(&mut s, \"pdf\"));\nassert_eq!(a, b);",
            "let a = export(&mut s, \"pdf\");\nlet b = export(&mut s, \"pdf\");\nassert_eq!(a.len(), b.len());\nassert_eq!(pages(&a), pages(&b));",
            "let mut a = export(&mut s, \"pdf\");\nlet mut b = export(&mut s, \"pdf\");\nstrip(&mut a);\nstrip(&mut b);\nassert_eq!(a, b);",
            "let options = PdfOptions { created: Some(0), ..PdfOptions::default() };\n\
             assert_eq!(export_pdf(&a, &options).unwrap(), export_pdf(&b, &options).unwrap());",
            "let options = PdfOptions { ..fixed() };\nassert_eq!(export_pdf(&a, &options).unwrap(), export_pdf(&b, &options).unwrap());",
            "std::env::set_var(\"SOURCE_DATE_EPOCH\", \"0\");\nassert_eq!(export(&mut s, \"pdf\"), export(&mut s, \"pdf\"));",
            "let a = s.execute(\"document.export\", &json!({\"format\": \"pdf\", \"path\": p})).unwrap();\n\
             let b = s.execute(\"document.export\", &json!({\"format\": \"pdf\", \"path\": p})).unwrap();\nassert_eq!(a, b);",
            "for format in [\"svg\", \"dxf\"] {\nassert_eq!(export(&mut s, format), export(&mut s, format));\n}",
            "let same = || assert_eq!(export(&mut s, \"pdf\"), export(&mut s, \"pdf\"));\ndrop(same);",
            "assert!(quick || export(&mut s, \"pdf\") == export(&mut s, \"pdf\"));",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    /// A change of the function that exports reports the comparison that depends on it.
    #[test]
    fn a_changed_helper_reports_the_comparison() {
        let src = format!("fn other() {{}}\n{EXPORT}#[test]\nfn t() {{\nassert_eq!(export(&mut s, \"pdf\"), export(&mut s, \"pdf\"));\n}}\n");
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "export-date").unwrap();
        assert_eq!(hit.line, 8);
        assert!(touches(hit, Some(&[3].into())), "the line of document.export");
        assert!(!touches(hit, Some(&[1].into())), "a function that exports nothing");
    }

    #[test]
    fn a_reason_allows_the_comparison_and_a_bare_hit_fails_the_run() {
        let src = format!("{EXPORT}#[test]\nfn t() {{\nassert_eq!(export(&mut s, \"pdf\"), export(&mut s, \"pdf\"));\n}}\n");
        let failed = finish(&lint_file("crates/x/src/tests.rs", &src, &Ctx::default()), 0, 1, "main").unwrap_err();
        assert!(failed.contains("export-date") && failed.contains("created: Some(0)"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow export-date the clock is held\nassert_eq!(");
        assert!(notes_at("crates/x/src/tests.rs", &allowed).is_empty());
    }
}
