//! The `document-date` rule: two documents that each take their creation date from the clock,
//! compared whole.
//!
//! `file.new` without a `created` value dates the document with the current time in whole seconds,
//! and documents are equal only when their dates are. A test that makes two documents and compares
//! them fails when a second passes between the two commands. `"created": null` (no date), or one
//! number for both, makes them equal at any time.
//!
//! The rule reads the comparisons `assert_eq!(a, b)` and `assert!(a == b)` of whole documents
//! (`s.doc().unwrap().doc`, `app.session.active().unwrap().doc`, a local that holds a copy of one,
//! or a call that gives one), and the ones at the top of a function of the file that takes both
//! sessions or documents. It reports a comparison only when it finds, for both sides, the local
//! that runs `file.new` with a `json!` object (or `null`) that names no date, or the call of a
//! closure or function of the file that does so and gives back the session or the document.
//!
//! These are not reported:
//!
//! - A side the rule cannot follow, such as a helper of another file, one declared inside the
//!   test, one that returns early or one passed as a parameter, or a second name for a session
//!   (`let left = &left;`).
//! - A comparison inside a closure or an `async` block, and two documents that one session makes
//!   one after the other.
//! - A session followed by any `file.new` that can fail or whose parameters the rule cannot read.
//! - Every comparison of a test when the test, or a function of its file that it calls, mentions
//!   `created`, `metadata` or `cfg`, replays a journal (which holds the date), changes a document
//!   directly (`doc_mut`), or opens, closes or activates one.

use std::collections::{HashMap, HashSet};

use super::{
    File, Hit, Rule, TestFn, blank, calls_at, closure_body_end, contains, enclosing_open, find_all, in_stringify, inner_binding, is_assignment,
    is_ident, item_at, let_binding, let_pattern_end, macro_calls, mask_parts, matching, norm, skip_ws, split_args, statement_end, statement_start,
    top_level_at, words,
};

pub(super) type Span = (usize, usize);

/// How many locals and calls one operand is followed through.
const FUEL: usize = 8;

/// How many functions a test's sessions are followed into to find where they are compared.
const HELPERS: usize = 2;

/// Where a document comes from: the calls that lead to the place that makes it, or a parameter of the
/// function.
#[derive(Debug, PartialEq, Eq)]
enum Origin {
    Made(Vec<usize>),
    Parameter(usize),
}

impl Origin {
    /// The document that the call at `at` gives back, when the function it calls makes it.
    fn called_at(self, at: usize) -> Option<Origin> {
        match self {
            Origin::Made(path) => Some(Origin::Made([at].into_iter().chain(path).collect())),
            Origin::Parameter(_) => None,
        }
    }
}

/// A function or closure: its parameter list (inside the brackets) and its body. The body of a
/// function or of a closure with a block is inside the braces.
#[derive(Clone, Copy)]
pub(super) struct Code {
    pub(super) params: Span,
    pub(super) body: Span,
}

pub(super) struct Source<'a> {
    pub(super) m: &'a [u8],
    /// The file with its comments blanked and its literals kept.
    pub(super) text: Vec<u8>,
    /// The functions by name, each with the span in which that name alone can call it.
    pub(super) functions: HashMap<String, Vec<(Code, Span)>>,
    /// Every name in a `use`: a call by it can run a function of another file.
    imported: HashSet<String>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    if !contains(file.src, b"\"file.new\"") {
        return vec![];
    }
    let Some(source) = Source::new(file) else { return vec![] };
    let mut hits: Vec<Hit> = vec![];
    for t in &file.tests {
        let test = Code { params: (t.open, t.open), body: (t.open + 1, t.close) };
        let found = source.comparisons(test, HELPERS);
        if found.is_empty() || source.reached(test).into_iter().any(|code| source.unclear(code)) {
            continue;
        }
        for (at, a, b, helpers) in found {
            let (Origin::Made(a), Origin::Made(b)) = (a, b) else { continue };
            if a == b {
                continue;
            }
            let (first, last) = (file.lines.of(a[0].min(b[0])), file.lines.of(a[0].max(b[0])));
            let made = if first == last { format!("line {first}") } else { format!("lines {first} and {last}") };
            let note = format!("compares two whole documents whose creation dates come from the clock (made on {made})");
            let mut hit = file.hit(at, Rule::DocumentDate, &t.name, note);
            // The function that makes a document or compares the two can be what changed.
            hit.gates = source.gates(file, t, a.iter().chain(&b).chain(&helpers));
            // One line can hold two comparisons (`assert!(a == b && c == d)`).
            match hits.iter_mut().find(|other| other.line == hit.line) {
                Some(other) => other.gates.extend(hit.gates),
                None => hits.push(hit),
            }
        }
    }
    hits
}

/// A comparison: its place, its two sides, and its places in the functions it is made through.
type Comparison = (usize, Origin, Origin, Vec<usize>);

impl<'a> Source<'a> {
    /// `file` without the closures and functions of a test that it never runs.
    pub(super) fn new(file: &'a File) -> Option<Source<'a>> {
        let m = &file.exec[..];
        let src = std::str::from_utf8(file.src).ok()?;
        let mut functions: HashMap<String, Vec<(Code, Span)>> = HashMap::new();
        for f in words(m, b"fn", 0, m.len()) {
            let Some((name, _, open, close)) = item_at(m, f) else { continue };
            let params = (f..open).find(|&p| m[p] == b'(').and_then(|list| Some((list + 1, matching(m, list)?)));
            let Some(params) = params else { continue };
            let scope = match enclosing_open(m, f) {
                None => (0, m.len()),
                Some(block) => {
                    let head = &m[statement_start(m, 0, block)..block];
                    let method = [&b"impl"[..], b"trait"].iter().any(|word| !words(head, word, 0, head.len()).is_empty());
                    if method { (0, 0) } else { (block, matching(m, block).unwrap_or(m.len())) }
                }
            };
            let code = Code { params, body: (open + 1, close) };
            functions.entry(String::from_utf8_lossy(name).into_owned()).or_default().push((code, scope));
        }
        let imports = words(m, b"use", 0, m.len()).into_iter().map(|at| &m[at + "use".len()..statement_end(m, at)]);
        let names = imports.flat_map(|import| import.split(|&c| !is_ident(c)));
        let imported = names.map(|name| String::from_utf8_lossy(name).into_owned()).collect();
        Some(Source { m, text: mask_parts(src, true, false), functions, imported })
    }

    /// Whether the date in `code` can come from somewhere else than `file.new`, the session can hold
    /// a document that `file.new` did not make, or some builds leave out a part of `code`.
    fn unclear(&self, code: Code) -> bool {
        let (from, to) = code.body;
        let text = &self.text[from..to];
        let named = |word: &[u8]| !words(text, word, 0, text.len()).is_empty();
        let switches =
            |name: &str| ["open", "load", "restore", "close", "activate", "set_active", "revert"].iter().any(|start| name.starts_with(start));
        ["created", "metadata"].iter().any(|word| named(word.as_bytes()))
            || !words(&self.text, b"created", code.params.0, code.params.1).is_empty()
            || calls_at(self.m, from, to).iter().any(|(_, name, _)| switches(name))
            || ["cfg", "replay", "add_document", "static", "swap", "replace"].iter().any(|word| !words(self.m, word.as_bytes(), from, to).is_empty())
            || ["doc_mut", "active_mut"].iter().any(|word| {
                // The interaction of a document holds no date.
                let after = |at: &usize| self.m[at + word.len()..].starts_with(b"().unwrap().interaction.");
                !words(self.m, word.as_bytes(), from, to).iter().all(after)
            })
            || contains(text, b"\"document.")
            || find_all(text, b"\"file.").any(|at| !text[at..].starts_with(b"\"file.new\""))
    }

    /// The comparisons of whole documents that `code` makes, itself or through up to `helpers`
    /// functions that call each other.
    fn comparisons(&self, code: Code, helpers: usize) -> Vec<Comparison> {
        if self.unclear(code) {
            return vec![];
        }
        let m = self.m;
        let (from, to) = code.body;
        let mut out = vec![];
        for (at, a, b) in self.compared(code, "==") {
            if let (Some(a), Some(b)) = (self.document(code, a, at, FUEL), self.document(code, b, at, FUEL)) {
                out.push((at, a, b, vec![]));
            }
        }
        let Some(helpers) = helpers.checked_sub(1) else { return out };
        for (at, name, method) in calls_at(m, from, to) {
            let Some(helper) = self.only(&name, at).filter(|helper| !method && helper.body != code.body) else { continue };
            let open = skip_ws(m, at + name.len());
            let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { continue };
            let args = split_args(m, open + 1, close);
            if args.len() < 2 || self.in_closure(code, at) || m[..at].trim_ascii_end().ends_with(b"::") || self.bound(code, &name, at) {
                continue;
            }
            if in_stringify(m, from, to, at) {
                continue;
            }
            for (inner, a, b, mut places) in self.comparisons(helper, helpers) {
                let (Origin::Parameter(a), Origin::Parameter(b)) = (a, b) else { continue };
                // One in a block of its own or after a `return` may not run on this call.
                let left = words(m, b"return", helper.body.0, inner).into_iter().any(|exit| !self.in_closure(helper, exit));
                if left || enclosing_open(m, inner) != helper.body.0.checked_sub(1) {
                    continue;
                }
                let side = |i: usize| {
                    let &span = args.get(i)?;
                    self.document(code, span, span.0, FUEL).or_else(|| self.session(code, span, span.0, FUEL))
                };
                if let (Some(a), Some(b)) = (side(a), side(b)) {
                    places.push(inner);
                    out.push((at, a, b, places));
                }
            }
        }
        out
    }

    /// The lines of `t` and of the functions that hold `places`.
    pub(super) fn gates<'p>(&self, file: &File, t: &TestFn, places: impl Iterator<Item = &'p usize>) -> Vec<usize> {
        let places: Vec<usize> = places.copied().collect();
        let holds = |body: Span| places.iter().any(|p| (body.0..body.1).contains(p));
        let functions = self.functions.values().flatten().filter(|(code, _)| holds(code.body)).map(|(code, _)| (code.params.0, code.body.1));
        functions.chain([(t.attr, t.close)]).flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to)).collect()
    }

    /// The two sides of each assertion of `code` that they are equal (`operator` is `==`) or that
    /// they differ (`!=`), outside its closures.
    pub(super) fn compared(&self, code: Code, operator: &str) -> Vec<(usize, Span, Span)> {
        let m = self.m;
        let (from, to) = code.body;
        let mut out = vec![];
        for call in macro_calls(m, from, to) {
            if self.in_closure(code, call.at) || in_stringify(m, from, to, call.at) {
                continue;
            }
            match (call.name.as_str(), operator) {
                ("assert_eq" | "debug_assert_eq" | "prop_assert_eq", "==") | ("assert_ne" | "debug_assert_ne" | "prop_assert_ne", "!=") => {
                    if let [a, b, ..] = call.args[..] {
                        out.push((call.at, a, b));
                    }
                }
                ("assert" | "debug_assert" | "prop_assert", _) => {
                    let Some(&(start, end)) = call.args.first() else { continue };
                    let Ok(condition) = std::str::from_utf8(&m[start..end]) else { continue };
                    if !top_level_at(condition, "||").is_empty() {
                        continue;
                    }
                    // Every part of the conjunction has to hold.
                    let mut part = start;
                    for stop in top_level_at(condition, "&&").into_iter().map(|p| start + p).chain([end]) {
                        if let [equals] = top_level_at(&condition[part - start..stop - start], operator)[..] {
                            out.push((call.at, (part, part + equals), (part + equals + 2, stop)));
                        }
                        part = stop + 2;
                    }
                }
                _ => {}
            }
        }
        out
    }

    /// Whether `at` is in a closure or an `async` block of `code`, which may not run.
    pub(super) fn in_closure(&self, code: Code, at: usize) -> bool {
        let m = self.m;
        let mut block = enclosing_open(m, at).filter(|&open| open > code.body.0);
        while let Some(open) = block {
            let head = m[code.body.0..open].trim_ascii_end();
            let head = head.strip_suffix(b"move").map_or(head, |head| head.trim_ascii_end());
            if m[open] == b'{' && head.ends_with(b"async") {
                return true;
            }
            block = enclosing_open(m, open).filter(|&open| open > code.body.0);
        }
        (code.body.0..at).filter(|&pipe| m[pipe] == b'|').any(|pipe| {
            let head = m[code.body.0..pipe].trim_ascii_end();
            let opens = head.last().is_none_or(|c| b"([{,=;&".contains(c)) || head.ends_with(b"move") || head.ends_with(b"async");
            opens && closure_body_end(m, pipe, code.body.1).is_some_and(|end| at <= end)
        })
    }

    /// The function that `name` calls at `at`, when the file has one of that name.
    pub(super) fn only(&self, name: &str, at: usize) -> Option<Code> {
        let [(code, scope)] = self.functions.get(name)?[..] else { return None };
        (scope.0 <= at && at < scope.1 && !self.imported.contains(name)).then_some(code)
    }

    /// The functions and methods of the file with the names that `test` calls, itself or through
    /// another one.
    pub(super) fn reached(&self, test: Code) -> Vec<Code> {
        let (mut seen, mut found, mut next) = (HashSet::new(), vec![], vec![test]);
        while let Some(code) = next.pop() {
            for (_, name, _) in calls_at(self.m, code.body.0, code.body.1) {
                for &(called, _) in self.functions.get(&name).into_iter().flatten() {
                    if seen.insert(called.body) {
                        found.push(called);
                        next.push(called);
                    }
                }
            }
        }
        found
    }

    /// `span` without the references, dereferences, brackets and copies around the value.
    pub(super) fn bare(&self, (mut from, mut to): Span) -> Span {
        let m = self.m;
        loop {
            from = skip_ws(m, from).min(to);
            to = from + m[from..to].trim_ascii_end().len();
            let text = &m[from..to];
            if text.starts_with(b"&") || text.starts_with(b"*") {
                from += 1;
            } else if text.starts_with(b"mut ") {
                from += 4;
            } else if let Some(rest) = [&b".clone()"[..], b".as_ref()"].iter().find_map(|copy| text.strip_suffix(*copy)) {
                to = from + rest.len();
            } else if text.starts_with(b"(") && matching(m, from) == Some(to - 1) && split_args(m, from + 1, to - 1).len() == 1 {
                (from, to) = (from + 1, to - 1);
            } else {
                return (from, to);
            }
        }
    }

    /// The `let` of `name` in scope at `at`, unless another binding or an assignment can change
    /// what it holds.
    pub(super) fn local(&self, code: Code, name: &str, at: usize) -> Option<usize> {
        let (from, to) = code.body;
        let body = &self.m[from..to];
        let bound = let_binding(body, name.as_bytes(), at.checked_sub(from)?)?;
        (inner_binding(body, name, at - from).is_none_or(|inner| inner < bound)).then_some(from + bound)
    }

    /// Whether a `let`, a pattern or a parameter of `code` gives `name` a meaning at `at`.
    pub(super) fn bound(&self, code: Code, name: &str, at: usize) -> bool {
        let (from, to) = code.body;
        let body = &self.m[from..to];
        let inside =
            at.checked_sub(from).is_some_and(|at| let_binding(body, name.as_bytes(), at).is_some() || inner_binding(body, name, at).is_some());
        inside || !words(self.m, name.as_bytes(), code.params.0, code.params.1).is_empty()
    }

    /// Whether `code` assigns the local `name`, or the session or document of any local.
    pub(super) fn assigned(&self, code: Code, name: &str) -> bool {
        let m = self.m;
        let (from, to) = code.body;
        (from..to).filter(|&eq| is_assignment(m, eq)).any(|eq| {
            let left = &m[statement_start(m, from, eq)..eq];
            let text = norm(left);
            words(left, b"let", 0, left.len()).is_empty()
                && (text.trim_start_matches('*') == name || [".doc", ".session"].iter().any(|end| text.trim_end_matches(')').ends_with(end)))
        })
    }

    /// The index of `name` in the parameters of `code`, when it still is that parameter at `at`.
    pub(super) fn parameter(&self, code: Code, name: &str, at: usize) -> Option<usize> {
        let (from, to) = code.body;
        let body = &self.m[from..to];
        let at = at.checked_sub(from)?;
        if let_binding(body, name.as_bytes(), at).is_some() || inner_binding(body, name, at).is_some() || self.assigned(code, name) {
            return None;
        }
        split_args(self.m, code.params.0, code.params.1).into_iter().position(|(a, b)| {
            let text = norm(&self.m[a..b]);
            text.split(':').next().is_some_and(|pattern| pattern == name)
        })
    }

    /// What the `let` at `at` gives `name`: the span of the value, and the place of `name` in the
    /// tuple that the value is.
    pub(super) fn value(&self, at: usize, name: &str) -> Option<(Span, Option<usize>)> {
        let m = self.m;
        let start = skip_ws(m, at + "let".len());
        let equals = let_pattern_end(m, start);
        if m.get(equals) != Some(&b'=') {
            return None;
        }
        let value = self.bare((equals + 1, statement_end(m, equals)));
        let is_name = |(a, b): Span| {
            let pattern = m[a..b].trim_ascii();
            pattern.strip_prefix(b"mut ").unwrap_or(pattern).trim_ascii() == name.as_bytes()
        };
        if m[start] != b'(' {
            let end = (start..equals).find(|&p| m[p] == b':').unwrap_or(equals);
            return is_name((start, end)).then_some((value, None));
        }
        let index = split_args(m, start + 1, matching(m, start)?).into_iter().position(is_name)?;
        if m.get(value.0) == Some(&b'(') && matching(m, value.0) == Some(value.1 - 1) {
            return Some((self.bare(*split_args(m, value.0 + 1, value.1 - 1).get(index)?), None));
        }
        Some((value, Some(index)))
    }

    /// The document that `span` is, read at `at`.
    fn document(&self, code: Code, span: Span, at: usize, fuel: usize) -> Option<Origin> {
        let fuel = fuel.checked_sub(1)?;
        let m = self.m;
        let (from, to) = self.bare(span);
        let text = norm(&m[from..to]);
        if let Some(state) = text.strip_suffix(".doc") {
            if state.bytes().all(is_ident) {
                // `let x = s.doc().unwrap();`, then `x.doc`.
                let bound = self.local(code, state, at).filter(|_| !self.assigned(code, state))?;
                let (value, None) = self.value(bound, state)? else { return None };
                return self.state(code, value, bound, fuel);
            }
            return self.state(code, (from, to - "doc".len()), at, fuel);
        }
        if !text.is_empty() && text.bytes().all(is_ident) {
            let Some(bound) = self.local(code, &text, at) else {
                return self.parameter(code, &text, at).map(Origin::Parameter);
            };
            if self.assigned(code, &text) {
                return None;
            }
            let (value, None) = self.value(bound, &text)? else { return None };
            return self.document(code, value, bound, fuel);
        }
        let name = self.called((from, to))?;
        let maker = self.callable(code, &name, from)?;
        let tail = self.tail(maker)?;
        self.document(maker, tail, tail.0, fuel)?.called_at(from)
    }

    /// The session whose state (`s.doc().unwrap()`) `span` reads.
    fn state(&self, code: Code, span: Span, at: usize, fuel: usize) -> Option<Origin> {
        let (from, to) = self.bare(span);
        // The `.` before `doc` can be left over, on a line of its own.
        let text = norm(&self.m[from..to]);
        let text = text.strip_suffix('.').unwrap_or(&text);
        let name = &text[..text.bytes().take_while(|&c| is_ident(c)).count()];
        let rest = text[name.len()..].strip_prefix(".session").unwrap_or(&text[name.len()..]);
        let rest = [".doc()", ".active()"].iter().find_map(|read| rest.strip_prefix(read))?;
        // The message is blank in masked text.
        let read = [".unwrap()", "?", ".expect(\"\")"].contains(&rest);
        read.then(|| self.session(code, (from, from + name.len()), at, fuel)).flatten()
    }

    /// The session or app that `span` is, read at `at`, when its document has the clock's date.
    fn session(&self, code: Code, span: Span, at: usize, fuel: usize) -> Option<Origin> {
        let fuel = fuel.checked_sub(1)?;
        let (from, to) = self.bare(span);
        let name = norm(&self.m[from..to]);
        if name.is_empty() || !name.bytes().all(is_ident) {
            return self.given_session(code, (from, to), None, fuel);
        }
        let Some(bound) = self.local(code, &name, at) else {
            return self.parameter(code, &name, at).map(Origin::Parameter);
        };
        if self.assigned(code, &name) {
            return None;
        }
        let (value, index) = self.value(bound, &name)?;
        let made = self.runs_file_new(code, &name, bound, at)?;
        made.map(|command| Origin::Made(vec![command])).or_else(|| self.given_session(code, value, index, fuel))
    }

    /// The session that the function or closure called by `span` gives back (as the element `index`
    /// of a tuple when there is one), when it makes a document of the clock's date in it.
    fn given_session(&self, code: Code, span: Span, index: Option<usize>, fuel: usize) -> Option<Origin> {
        let fuel = fuel.checked_sub(1)?;
        let m = self.m;
        let maker = self.callable(code, &self.called(span)?, span.0)?;
        let tail = self.tail(maker)?;
        let origin = match index {
            Some(index) if m[tail.0] == b'(' => {
                let close = matching(m, tail.0).filter(|&close| close + 1 == tail.1)?;
                let element = *split_args(m, tail.0 + 1, close).get(index)?;
                self.session(maker, element, element.0, fuel)
            }
            Some(index) => self.given_session(maker, tail, Some(index), fuel),
            None => self.session(maker, tail, tail.0, fuel),
        };
        origin?.called_at(span.0)
    }

    /// The last `file.new` that the local `name`, bound at `bound`, runs in the block of its `let`
    /// before `at`. The outer `None` means that a `file.new` there can fail or can hold a date.
    fn runs_file_new(&self, code: Code, name: &str, bound: usize, at: usize) -> Option<Option<usize>> {
        let m = self.m;
        let block = enclosing_open(m, bound);
        let mut last = None;
        for command in find_all(&self.text[bound..at.min(code.body.1)], b"\"file.new\"").map(|p| bound + p) {
            let open = enclosing_open(m, command).filter(|&open| m[open] == b'(')?;
            let close = matching(m, open)?;
            // A command that fails (`unwrap_err`) makes no document.
            let rest = &m[skip_ws(m, close + 1)..];
            if ![&b".unwrap()"[..], b".expect(", b"?"].iter().any(|check| rest.starts_with(check)) {
                return None;
            }
            let args = split_args(m, open + 1, close);
            let index = args.iter().position(|&(a, b)| a <= command && command < b)?;
            let &(start, end) = args.get(index + 1)?;
            let params = norm(&m[start..end]);
            let params = params.trim_start_matches('&');
            let params = params.strip_prefix("serde_json::").unwrap_or(params);
            if params != "json!(null)" {
                // Every key is written out, so one that names the date is seen.
                let brace = (start..end).find(|&p| m[p] == b'{').filter(|_| params.starts_with("json!({"))?;
                let mut fields = split_args(m, brace + 1, matching(m, brace)?).into_iter().map(|(a, b)| m[a..b].trim_ascii());
                if !fields.all(|field| field.is_empty() || field.starts_with(b"\"")) {
                    return None;
                }
            }
            // `s.execute`, `let made = s.execute`, but not `skip && 0 == s.execute`, which may not run.
            let start = statement_start(m, bound, open).max(bound);
            let value = (start..open).find(|&p| is_assignment(m, p)).map_or(start, |equals| equals + 1);
            let call = norm(&m[value..open]);
            let method = [".execute", ".run", ".session.execute"].iter().any(|run| call.strip_suffix(run) == Some(name));
            if method && enclosing_open(m, open) == block {
                last = Some(command);
            }
        }
        Some(last)
    }

    /// The name of the free function or closure whose call is all of `span`.
    pub(super) fn called(&self, (from, to): Span) -> Option<String> {
        let m = self.m;
        let name = m[from..to].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_ws(m, from + name);
        (name > 0 && m.get(open) == Some(&b'(') && matching(m, open).is_some_and(|close| close + 1 == to))
            .then(|| String::from_utf8_lossy(&m[from..from + name]).into_owned())
    }

    /// The closure or function that `name` calls at `at` in `code`, when its text says enough.
    fn callable(&self, code: Code, name: &str, at: usize) -> Option<Code> {
        self.callee(code, name, at).filter(|&found| !self.unclear(found))
    }

    /// The closure or function of the file that `name` calls at `at` in `code`, unless it returns
    /// early.
    pub(super) fn callee(&self, code: Code, name: &str, at: usize) -> Option<Code> {
        let m = self.m;
        let found = match self.local(code, name, at) {
            Some(_) if self.assigned(code, name) => return None,
            Some(bound) => {
                let ((from, to), None) = self.value(bound, name)? else { return None };
                let from = if m[from..to].starts_with(b"move ") { skip_ws(m, from + 4) } else { from };
                let end = (m.get(from) == Some(&b'|')).then(|| (from + 1..to).find(|&p| m[p] == b'|')).flatten()?;
                let mut start = skip_ws(m, end + 1);
                if m[start..].starts_with(b"->") {
                    // A closure with a return type has a block.
                    start += m[start..to].iter().position(|&c| c == b'{')?;
                }
                let block = m[start] == b'{' && matching(m, start).is_some_and(|close| close + 1 == to);
                Code { params: (from + 1, end), body: if block { (start + 1, to - 1) } else { (start, to) } }
            }
            None if self.bound(code, name, at) => return None,
            None => self.only(name, at)?,
        };
        words(m, b"return", found.body.0, found.body.1).is_empty().then_some(found)
    }

    /// The value at the end of a body.
    pub(super) fn tail(&self, code: Code) -> Option<Span> {
        let (from, to) = code.body;
        let mut rest = self.m[from..to].to_vec();
        let mut at = 0;
        while at < rest.len() {
            if matches!(rest[at], b'(' | b'[' | b'{') {
                let close = matching(&rest, at)?;
                blank(&mut rest, at + 1, close);
                at = close;
            }
            at += 1;
        }
        let start = rest.iter().rposition(|&c| matches!(c, b';' | b'}')).map_or(0, |p| p + 1);
        let span = self.bare((from + start, to));
        (span.0 < span.1).then_some(span)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// A session whose document has the clock's date.
    const SESSION: &str = "fn session() -> Session {\n    let mut s = Session::new();\n    \
         s.execute(\"file.new\", &json!({\"width\": 800, \"height\": 600})).unwrap();\n    s\n}\n";

    fn notes(src: &str) -> Vec<String> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "document-date").map(|h| h.note).collect()
    }

    /// How many hits a test with `body` has, next to `session`.
    fn in_test(body: &str) -> usize {
        notes(&format!("{SESSION}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    const TWO: &str = "let mut a = session();\nlet mut b = session();\nrect(&mut a);\nrect(&mut b);\n";

    #[test]
    fn two_sessions_with_the_clocks_date_are_found_and_a_fixed_date_passes() {
        let src = format!("{SESSION}#[test]\nfn t() {{\n{TWO}assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);\n}}\n");
        assert_eq!(notes(&src), ["compares two whole documents whose creation dates come from the clock (made on lines 8 and 9)"]);
        for date in ["null", "0", "1_577_836_800"] {
            let dated = src.replace("\"height\": 600", &format!("\"height\": 600, \"created\": {date}"));
            assert_ne!(dated, src);
            assert!(notes(&dated).is_empty(), "{date}");
        }
    }

    #[test]
    fn every_way_to_compare_two_documents_is_read() {
        for compare in [
            "assert_eq!(*a.doc().unwrap().doc, *b.doc().unwrap().doc, \"the same\");",
            "assert!(a.doc().unwrap().doc == b.doc().unwrap().doc);",
            "assert!(steps(&a) == 1 && *a.doc().unwrap().doc == *b.doc().unwrap().doc);",
            "assert_eq!(a.active().expect(\"a document\").doc, b.active().unwrap().doc);",
            "let want = b.doc().unwrap().doc.clone();\nassert_eq!(a.doc().unwrap().doc, want);",
            "let (x, y) = (a.doc().unwrap(), b.doc().unwrap());\nassert_eq!(x.doc, y.doc);",
            "for _ in 0..2 {\nassert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);\n}",
        ] {
            assert_eq!(in_test(&format!("{TWO}{compare}")), 1, "{compare}");
        }
        for compare in [
            "assert_eq!(a.doc().unwrap().doc.layers, b.doc().unwrap().doc.layers);",
            "assert_eq!(a.doc().unwrap().selection, b.doc().unwrap().selection);",
            "assert_ne!(a.doc().unwrap().doc, b.doc().unwrap().doc);",
            "assert!(a.doc().unwrap().doc != b.doc().unwrap().doc);",
            "assert!(other || a.doc().unwrap().doc == b.doc().unwrap().doc);",
            "assert_eq!(tree(&a.doc().unwrap().doc), tree(&b.doc().unwrap().doc));",
            "let before = a.doc().unwrap().doc.clone();\nassert_eq!(a.doc().unwrap().doc, before);",
        ] {
            assert_eq!(in_test(&format!("{TWO}{compare}")), 0, "{compare}");
        }
    }

    /// The shapes of the tests that failed when a second passed between their two documents.
    #[test]
    fn the_ways_a_test_makes_two_documents_are_read() {
        let same = "assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);";
        for body in [
            format!("let setup = || {{\nlet mut s = session();\nrect(&mut s);\ns\n}};\nlet mut a = setup();\nlet b = setup();\n{same}"),
            format!("let (mut a, mut b) = (session(), session());\n{same}"),
            format!("let make = |wide: bool| (session(), wide);\nlet (a, _) = make(true);\nlet (b, _) = make(false);\n{same}"),
            format!("let pair = || (session(), session());\nlet (a, b) = pair();\n{same}"),
            format!(
                "let (mut a, mut b) = empty();\na.execute(\"file.new\", &json!({{}})).unwrap();\n\
                 b.execute(\"file.new\", &json!({{}})).unwrap();\n{same}"
            ),
            format!(
                "let mut a = Session::new();\nlet made = a.execute(\"file.new\", &json!({{\"width\": 9}})).unwrap();\n\
                 let mut b = Session::new();\nb.execute(\"file.new\", &json!(null)).unwrap();\n{same}"
            ),
            "let run = |preview: bool| {\nlet mut s = session();\nif preview {\nshow(&mut s);\n}\nlet edited = s.doc().unwrap().doc.clone();\n\
             undo(&mut s);\nedited\n};\nassert_eq!(run(true), run(false));"
                .to_owned(),
        ] {
            assert_eq!(in_test(&body), 1, "{body}");
        }
        let app = "fn app() -> App {\n    let mut app = App::new();\n    app.run(\"file.new\", json!({\"width\": 200})).unwrap();\n    app\n}\n\
                   fn rectangle() -> (App, u64) {\n    let mut a = app();\n    let id = draw(&mut a);\n    (a, id)\n}\n#[test]\nfn t() {\n    \
                   let (mut a, _) = rectangle();\n    let (mut want, _) = rectangle();\n    \
                   assert_eq!(a.session.active().unwrap().doc, want.session.active().unwrap().doc);\n}\n";
        assert_eq!(notes(app).len(), 1);
    }

    #[test]
    fn a_function_that_compares_its_two_sessions_is_followed() {
        let test = "#[test]\nfn t() {\n    let (mut full, mut fast) = (session(), session());\n    same(&mut full, &mut fast, &step);\n}\n";
        let same =
            |body: &str| format!("{SESSION}fn same(full: &mut Session, fast: &mut Session, step: &dyn Fn(&mut Session)) {{\n{body}\n}}\n{test}");
        let compare = "assert_eq!(*full.doc().unwrap().doc, *fast.doc().unwrap().doc);";
        assert_eq!(notes(&same(compare)).len(), 1);
        assert_eq!(notes(&same(&format!("step(full);\n{compare}"))).len(), 1);
        assert_eq!(notes(&same(&format!("if whole(full) {{\n{compare}\n}}"))).len(), 0, "it may not run");
        assert_eq!(notes(&same(&format!("if skipped(step) {{\nreturn;\n}}\n{compare}"))).len(), 0, "it may return first");
        assert_eq!(notes(&same(&format!("{compare}\nif skipped(step) {{\nreturn;\n}}\nstep(full);"))).len(), 1, "it returns after the comparison");
        let closure = "let size = |wide: bool| {\nif wide {\nreturn 9;\n}\n4\n};\ncheck(size(true));";
        assert_eq!(notes(&same(&format!("{closure}\n{compare}"))).len(), 1, "the closure returns, not the function");
        let call = "same(&mut full, &mut fast, &step)";
        let named = same(compare).replace(call, &format!("let _ = stringify!({call})"));
        assert_ne!(named, same(compare));
        assert!(notes(&named).is_empty(), "stringify! does not run the call");
        assert_eq!(notes(&same("assert_eq!(full.doc().unwrap().selection, fast.doc().unwrap().selection);")).len(), 0);
        let one = same(compare).replace("same(&mut full, &mut fast, ", "same(&mut full, &mut full, ");
        assert!(notes(&one).is_empty(), "one session with itself");
        let elsewhere = same(compare).replace("    same(&mut full", "    other::same(&mut full");
        assert!(notes(&elsewhere).is_empty(), "a function of another module");
    }

    /// Documents that hold one date, or that the rule cannot follow.
    #[test]
    fn documents_of_one_date_and_unknown_ones_pass() {
        let same = "assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);";
        for body in [
            // A replayed journal holds the date of its `file.new`.
            format!("let mut a = session();\nlet mut b = Session::new();\nfor (id, p) in &a.journal {{\nb.replay(id, p).unwrap();\n}}\n{same}"),
            format!("let a = session();\nlet mut b = session();\ndoc(&mut b).metadata.created = doc(&a).metadata.created;\n{same}"),
            format!("let a = session();\nlet mut b = session();\nb.doc_mut().unwrap().doc = a.doc().unwrap().doc.clone();\n{same}"),
            format!("let a = session();\nlet mut b = session();\nb = a.clone();\n{same}"),
            format!("let a = session();\nlet b = a.clone();\n{same}"),
            format!("let a = session();\nlet b = elsewhere();\n{same}"),
            format!("let pair = || {{\nlet s = session();\n(s.clone(), s)\n}};\nlet (a, b) = pair();\n{same}"),
            format!("let a = session();\nlet b = session();\nlet _same = || {same}"),
            format!("let a = session();\nlet b = session();\n#[cfg(any())]\n{same}"),
            format!(
                "let mut a = keep();\na.execute(\"file.new\", &json!({{\"width\": 0}})).unwrap_err();\nlet mut b = keep();\n\
                 b.execute(\"file.new\", &json!({{\"width\": 0}})).unwrap_err();\n{same}"
            ),
            format!(
                "let mut a = session();\na.execute(\"file.new\", &fixed()).unwrap();\nlet mut b = session();\n\
                 b.execute(\"file.new\", &fixed()).unwrap();\n{same}"
            ),
            format!("let a = session();\nlet b = session();\nlet check = || {same}\ndrop(check);"),
            format!("let a = session();\nlet b = session();\nlet check = async || {{\n{same}\n}};\ndrop(check);"),
            "let a = session();\nlet b = session();\nlet source = stringify!(assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc));".into(),
            format!("let a = session();\nlet b = session();\nlet check = async move {{\n{same}\n}};\ndrop(check);"),
            format!("let mut make: fn() -> Session = || session();\nmake = fixed;\nlet a = make();\nlet b = make();\n{same}"),
            format!("let a = session();\nlet mut b = session();\nlet state = b.doc_mut().unwrap();\nstate.doc = kept(&a);\n{same}"),
            format!(
                "let s = keep();\nlet mut a = s.clone();\nlog(&mut a, \"file.new\", json!({{\"width\": 9}})).unwrap();\nlet mut b = s.clone();\n\
                 log(&mut b, \"file.new\", json!({{\"width\": 9}})).unwrap();\n{same}"
            ),
            format!("let mut a = session();\nlet mut b = session();\na.set_active(0);\nb.set_active(0);\n{same}"),
            format!(
                "let mut a = Session::new();\na.execute(\"file.new\", &json!(size)).unwrap();\nlet mut b = Session::new();\n\
                 b.execute(\"file.new\", &json!({{key: 1}})).unwrap();\n{same}"
            ),
            format!("let mut a = session();\nlet mut b = session();\nfor s in [&mut a, &mut b] {{\nopen(s, \"file.open\");\n}}\n{same}"),
            format!(
                "let mut a = Session::new();\na.execute(\"file.new\", &size).unwrap();\nlet mut b = Session::new();\n\
                 b.execute(\"file.new\", &size).unwrap();\n{same}"
            ),
            format!("let make = || {{\nif cached() {{\nreturn kept();\n}}\nsession()\n}};\nlet a = make();\nlet b = make();\n{same}"),
            "let pairs = |a: &Session, b: &Session| assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);".to_owned(),
            // The second `file.new` may not run, and without it both sides are one document.
            "let mut s = session();\nlet before = s.doc().unwrap().doc.clone();\n\
             let _ = again && true == s.execute(\"file.new\", &json!({})).unwrap().is_null();\nassert_eq!(before, s.doc().unwrap().doc);"
                .to_owned(),
        ] {
            assert_eq!(in_test(&body), 0, "{body}");
        }
        let two = format!("mod a {{\n{SESSION}}}\n{SESSION}#[test]\nfn t() {{\n{TWO}{same}\n}}\n");
        assert!(notes(&two).is_empty(), "two functions of one name");
        let test = format!("#[test]\nfn t() {{\n{TWO}{same}\n}}\n");
        for (src, hits) in [
            (format!("use super::*;\n{SESSION}mod tests {{\nuse super::*;\n{test}}}\n"), 1),
            (format!("use crate::fixtures::session;\nmod other {{\n{SESSION}}}\n{test}"), 0),
            (format!("use crate::fixtures::*;\nmod other {{\n{SESSION}}}\n{test}"), 0),
            (format!("use crate::fixtures::*;\nimpl Kept {{\n{SESSION}}}\n{test}"), 0),
        ] {
            assert_eq!(notes(&src).len(), hits, "{src}");
        }
    }

    /// A change of the fixture alone reports the comparison that depends on it.
    #[test]
    fn a_changed_fixture_reports_the_comparison() {
        let src = format!(
            "fn rect(s: &mut Session) {{ draw(s); }}\n{SESSION}#[test]\nfn t() {{\n{TWO}assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);\n}}\n"
        );
        let hits = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "document-date").unwrap();
        assert_eq!(hit.line, 13);
        assert!(touches(hit, Some(&[4].into())), "the line of file.new");
        assert!(touches(hit, Some(&[9].into())), "the first session");
        assert!(!touches(hit, Some(&[1].into())), "a function that makes no document");
        let both = format!(
            "{SESSION}{}#[test]\nfn t() {{\nlet (a, b) = (session(), session());\nlet (c, d) = (other(), other());\n\
             assert!(a.doc().unwrap().doc == b.doc().unwrap().doc && c.doc().unwrap().doc == d.doc().unwrap().doc);\n}}\n",
            SESSION.replace("fn session", "fn other")
        );
        let hits = lint_file("crates/x/src/tests.rs", &both, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "document-date").unwrap();
        assert!(touches(hit, Some(&[3].into())), "the first pair's file.new");
        assert!(touches(hit, Some(&[8].into())), "the second pair's file.new");
    }

    #[test]
    fn a_reason_allows_the_comparison_and_a_bare_hit_fails_the_run() {
        let src = format!("{SESSION}#[test]\nfn t() {{\n{TWO}assert_eq!(a.doc().unwrap().doc, b.doc().unwrap().doc);\n}}\n");
        let failed = finish(&lint_file("crates/x/src/tests.rs", &src, &Ctx::default()), 0, 1, "main").unwrap_err();
        assert!(failed.contains("document-date") && failed.contains("\"created\": null"), "{failed}");
        let allowed = src.replace("assert_eq!(a", "// test-lint: allow document-date the clock is held\nassert_eq!(a");
        assert_ne!(src, allowed);
        assert!(notes(&allowed).is_empty());
    }
}
