//! The `paired-search` rule: a loop over a text that searches the rest of it twice on each pass and
//! uses one result only when it comes before the other.
//!
//! ```text
//! let Some(open) = s.find('{') else { break };
//! if let Some(semi) = s.find(';').filter(|&semi| semi < open) {
//!     s = &s[semi + 1..];
//!     continue;
//! }
//! ```
//!
//! When the text has many `;` and one `{` at its end, or none, the first search reads the whole rest
//! of the text for each `;`: a text twice as long takes four times as long. One search for whichever
//! comes first, `s.find(['{', ';'])`, reads each part of the text once.
//!
//! In code that ships, the rule looks at the `find`, `position` and `split_once` calls on a text that
//! each pass cuts (`s = &s[n..]`, `let rest = text.get(at..)?`). It reports two of them when the loop
//! compares their results (`a < b`, `a.min(b)`), also through `if let`, a `match` on both or a
//! `filter`. It does not report:
//!
//! - a text that each pass gets anew: the rest of a `line` in `for line in text.lines()`, of an item
//!   (`lines.next()`, or `lines[i]` when the loop changes `i`) or of what a function without arguments
//!   gives;
//! - a second search that goes only up to the result of the first (`s[..open].find(';')`), although
//!   the first one still reads the whole rest on each pass;
//! - a search or a cut in a function or a closure that the loop calls;
//! - a cut through a local that a loop inside the pass assigns after the place that reads it.

use std::collections::BTreeSet;
use std::iter::successors;

use super::flow::{Span, arguments, receiver};
use super::loops::{Loop, label, loops, shipped};
use super::{
    File, Hit, Rule, annotation_start, arm_binding, calls_at, closure_params_end, contains, enclosing_open, exclusive_execution, find, inner_binding,
    is_assignment, is_ident, let_binding, let_pattern_end, matching, norm, norm_words, pattern_binds, pattern_names, pattern_places, shadow_binding,
    skip_turbofish, skip_ws, split_args, statement_end, words,
};

const SEARCHES: &[&str] = &["find", "position", "split_once"];

/// The methods that give the characters or the bytes of a text.
const PARTS: &[&str] = &[".chars()", ".char_indices()", ".bytes()", ".as_bytes()", ".iter()"];

/// The methods that give a text without the space around it.
const TRIMS: &[&str] = &[".trim()", ".trim_start()", ".trim_end()"];

/// The methods that take one item of a list or of an iterator.
const ITEMS: &[&str] = &["next", "next_back", "nth", "pop", "pop_front", "pop_back"];

/// The methods whose first argument gives the value when there is no other one.
const FALLBACKS: &[&str] = &["or", "or_else", "unwrap_or", "unwrap_or_else", "map_or", "map_or_else"];

/// How many locals a text is followed through.
const STEPS: usize = 8;

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !SEARCHES.iter().any(|s| contains(&file.m, s.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut hits: Vec<Hit> = vec![];
    // The innermost loop first: a pair belongs to the loop that runs it most often.
    for around in loops(m).iter().rev() {
        let (from, to) = around.repeated();
        let searches: Vec<(usize, String)> = calls_at(m, from, to)
            .into_iter()
            .filter(|(_, name, method)| *method && SEARCHES.contains(&name.as_str()))
            .filter_map(|(at, ..)| Some((at, searched(m, at)?)))
            .collect();
        for (i, (first, text)) in searches.iter().enumerate() {
            let pair = searches[i + 1..].iter().filter(|(_, other)| other == text);
            let Some((second, order)) = pair.filter_map(|(second, _)| Some((second, compared(m, *first, *second, around)?))).next() else {
                continue;
            };
            let Some((cut, read)) = cut_at(m, text, around) else { continue };
            if hits.iter().any(|h| h.line == file.lines.of(*first)) {
                continue;
            }
            let mut hit =
                file.hit(*first, Rule::PairedSearch, "", format!("each pass searches the rest of `{text}` twice and uses the nearer result"));
            hit.last = file.lines.of(*second);
            hit.gates.extend([around.start, order, cut].into_iter().chain(read).map(|at| file.lines.of(at)));
            hits.push(hit);
        }
    }
    hits
}

/// The name of the text that the search at `at` goes through.
fn searched(m: &[u8], at: usize) -> Option<String> {
    let (from, to) = receiver(m, at);
    let text = without(norm(&m[from..to]), PARTS);
    (!text.is_empty() && text.bytes().all(|c| is_ident(c) || c == b'.')).then_some(text)
}

/// `text` without the calls of `methods` at its end.
fn without(mut text: String, methods: &[&str]) -> String {
    while let Some(whole) = methods.iter().find_map(|method| text.strip_suffix(method)) {
        text = whole.to_owned();
    }
    text
}

/// Where each pass of the loop cuts the start off `text`, and the places that show it is a text from
/// before the pass: the loop assigns to it, or binds it to a slice without an end.
fn cut_at(m: &[u8], text: &str, around: &Loop) -> Option<(usize, Vec<usize>)> {
    let (from, to) = around.repeated();
    let last = text.rsplit('.').next().unwrap_or(text);
    words(m, last.as_bytes(), from, to).into_iter().find_map(|at| {
        let end = at + last.len();
        let path = m[..end].iter().rev().take_while(|&&c| is_ident(c) || c == b'.').count();
        if &m[end - path..end] != text.as_bytes() {
            return None;
        }
        // `let rest = &text[at..];` and `let Some(rest) = text.get(at..) else { … }`.
        let binding = words(m, b"let", from, at).pop().filter(|&binding| at < let_pattern_end(m, binding));
        // Where the call that `without_same` leaves out is.
        let mut left_out = (0, 0);
        let value = if let Some(binding) = binding {
            let_value(m, binding, last.as_bytes(), to, &[]).filter(|&(value, _)| !rests(m, value).is_empty())?
        } else {
            let (_, (value, path)) = assigned_value(m, (end - path, end), to, &[])?;
            // `s = s.trim();` is the same text.
            if without(norm(&m[value.0..value.1]), TRIMS) == text {
                return None;
            }
            let kept = without_same(m, value, text);
            left_out = (kept.1, value.1);
            (kept, path)
        };
        let mut pass = Pass { m, around, text, read: vec![] };
        // The closure in `lines.next().map_or(s, |_| &s[at..])` cuts the text too.
        let mut slices = rests(m, left_out).into_iter();
        let cut = slices.any(|of| pass.starts_from_text(of, &[], STEPS, &mut vec![]) && !pass.gives_own(of, &[], STEPS));
        (cut || !pass.gives_own(value.0, &value.1, STEPS)).then(|| (at, pass.read.into_iter().map(|(from, _)| from).collect()))
    })
}

/// The value in `value` that is assigned to `text`, without a call at its end that keeps `text` as it is
/// when there is no other one: `lines.next()` in `s = lines.next().unwrap_or(s)`, also with a `.trim()`
/// after it.
fn without_same(m: &[u8], value: Span, text: &str) -> Span {
    let mut kept = m[value.0..value.1].trim_ascii_end();
    while let Some(whole) = TRIMS.iter().find_map(|trim| kept.strip_suffix(trim.as_bytes())) {
        kept = whole.trim_ascii_end();
    }
    let end = value.0 + kept.len();
    let keeps = |(at, name, _): &(usize, String, bool)| {
        call_end(m, *at) == Some(end) && fallback(m, *at, name).is_some_and(|(from, to)| without(norm(&m[from..to]), TRIMS) == text)
    };
    let mut calls = calls_at(m, value.0, value.1).into_iter().filter(|(_, name, method)| *method && FALLBACKS.contains(&name.as_str()));
    calls.find(keeps).map_or(value, |(at, ..)| (value.0, receiver(m, at).1))
}

/// An expression, and the elements that are taken from the tuple it gives, the outermost first: `pair`
/// with 0 and 1 for `pair.0.1`.
type Place = (Span, Vec<usize>);

/// One pass of a loop.
struct Pass<'a> {
    m: &'a [u8],
    around: &'a Loop,
    /// The text that the pass searches.
    text: &'a str,
    /// Where the values of the `let`s and the `match`es start that were followed, and the elements that
    /// were taken from each.
    read: Vec<(usize, Vec<usize>)>,
}

/// What an expression starts from.
enum Root {
    /// A literal, a macro, a closure or nothing.
    Fresh,
    /// A name, and the elements that are taken from it: `pair` with 0 and 1 for `pair.0.1`.
    Name(Span, Vec<usize>),
    /// The function whose name starts here.
    Call(usize),
    /// The elements of a tuple: any of them can be the text.
    Tuple(Vec<Span>),
    /// Where a tuple opens, and the one element that is taken from it: `line` in `(line, s).0`, and
    /// `inner` with 1 in `(inner, s).0.1`.
    Element(usize, Place),
    /// An `if`, a block or a list, which the rule does not follow.
    Other,
}

/// Where a name at some place gets its value.
enum Source {
    /// From before the pass.
    Outside,
    /// From a `for` or a closure in the pass, or from the head of the loop.
    Pattern,
    /// From the expression here.
    Value(Place),
}

impl Pass<'_> {
    /// Whether the expression in `span`, or the element of it at `path`, gives a text that only this
    /// pass has, such as `&line[1..]` in `for line in text.lines()`, and not a part of a text from
    /// before the pass. So does each value that the expression can give instead.
    fn gives_own(&mut self, span: Span, path: &[usize], steps: usize) -> bool {
        self.starts_own(span, path, steps) && fallbacks(self.m, span, path).into_iter().all(|(value, path)| self.gives_own(value, &path, steps))
    }

    /// [`Self::gives_own`] without the [`fallbacks`] of the expression.
    fn starts_own(&mut self, span: Span, path: &[usize], steps: usize) -> bool {
        let m = self.m;
        let root = root(m, span, path);
        if let Root::Tuple(parts) = root {
            return parts.into_iter().all(|part| self.gives_own(part, &[], steps));
        }
        if let Root::Element(open, (part, path)) = root {
            return self.takes_item((open, span.1), steps) || self.gives_own(part, &path, steps);
        }
        let sliced = rests(m, span);
        if !sliced.is_empty() {
            return sliced.into_iter().all(|text| self.gives_own(text, &[], steps));
        }
        match root {
            Root::Fresh => true,
            Root::Other | Root::Tuple(_) | Root::Element(..) => false,
            Root::Name(name, path) => self.takes_item((name.0, span.1), steps) || self.is_own(name, &path, steps),
            Root::Call(at) => {
                self.takes_item((at, span.1), steps) || arguments(m, at).into_iter().all(|argument| self.gives_own(argument, &[], steps))
            }
        }
    }

    /// Whether the name in `name`, or the element of it at `path`, is a text that only this pass has:
    /// every value that it can have there is one.
    fn is_own(&mut self, name: Span, path: &[usize], steps: usize) -> bool {
        self.sources(name, path).into_iter().all(|source| match source {
            Source::Outside => false,
            Source::Pattern => true,
            Source::Value((value, path)) => {
                let key = (value.0, path.clone());
                // A value that was followed before gave a text of this pass, or the answer was no by then.
                if self.read.contains(&key) {
                    return true;
                }
                self.read.push(key);
                steps.checked_sub(1).is_none_or(|steps| self.gives_own(value, &path, steps))
            }
        })
    }

    /// Whether the expression in `span`, or the element of it at `path`, can start from the text that
    /// the pass searches: `parts.next()` after `let mut parts = s.split(',');`. `seen` has the values
    /// that were followed before, as [`Self::read`] has them.
    fn starts_from_text(&self, span: Span, path: &[usize], steps: usize, seen: &mut Vec<(usize, Vec<usize>)>) -> bool {
        let m = self.m;
        if fallbacks(m, span, path).into_iter().any(|(value, path)| self.starts_from_text(value, &path, steps, seen)) {
            return true;
        }
        match root(m, span, path) {
            Root::Fresh | Root::Other => false,
            Root::Tuple(parts) => parts.into_iter().any(|part| self.starts_from_text(part, &[], steps, seen)),
            Root::Element(_, (part, path)) => self.starts_from_text(part, &path, steps, seen),
            Root::Name((at, to), path) => {
                let end = at + m[at..span.1].iter().take_while(|&&c| is_ident(c) || c == b'.').count();
                if m[at..end].strip_prefix(self.text.as_bytes()).is_some_and(|after| after.first().is_none_or(|&c| c == b'.')) {
                    return true;
                }
                let Some(steps) = steps.checked_sub(1) else { return false };
                self.sources((at, to), &path).into_iter().any(|source| {
                    let Source::Value((value, path)) = source else { return false };
                    let key = (value.0, path.clone());
                    if seen.contains(&key) {
                        return false;
                    }
                    seen.push(key);
                    self.starts_from_text(value, &path, steps, seen)
                })
            }
            Root::Call(at) => arguments(m, at).into_iter().any(|argument| self.starts_from_text(argument, &[], steps, seen)),
        }
    }

    /// Whether the expression in `span` takes another item of a list or of an iterator on each pass:
    /// `lines.next()`, or `lines[i]` with an `i` that the pass changes. The parts of the text that the
    /// pass searches are no such items.
    fn takes_item(&self, (from, to): Span, steps: usize) -> bool {
        let m = self.m;
        // Not in the arguments of a call.
        let of_root = |at: usize| receiver(m, at).0 <= from;
        let item = calls_at(m, from, to).into_iter().any(|(at, name, method)| {
            let by_index = || name == "get" && self.moves(skip_ws(m, at + name.len()));
            method && (ITEMS.contains(&name.as_str()) || by_index()) && of_root(at)
        }) || (from..to).any(|open| m[open] == b'[' && self.moves(open) && of_root(open));
        item && !self.starts_from_text((from, to), &[], steps, &mut vec![])
    }

    /// Whether the index in the bracket at `open` is one place, and the pass binds or changes it.
    fn moves(&self, open: usize) -> bool {
        let m = self.m;
        let Some(close) = matching(m, open).filter(|&close| !contains(&m[open..close], b"..")) else { return false };
        let (from, to) = self.around.repeated();
        let assigned = |at: usize| {
            let op = skip_ws(m, at);
            let eq = op + usize::from(m.get(op).is_some_and(|c| b"+-*/%&|^".contains(c)));
            is_assignment(m, eq)
        };
        (open + 1..close).filter(|&at| is_ident(m[at]) && !is_ident(m[at - 1]) && !m[at].is_ascii_digit()).any(|at| {
            let name = &m[at..at + m[at..close].iter().take_while(|&&c| is_ident(c)).count()];
            self.around.binds(m, &String::from_utf8_lossy(name), at) || words(m, name, from, to).into_iter().any(|found| assigned(found + name.len()))
        })
    }

    /// Where the name in `span`, or the element of it at `path`, can get its value in this pass: each
    /// assignment that can run before it, and the place that binds the name unless an assignment always
    /// runs in between.
    fn sources(&self, (at, to): Span, path: &[usize]) -> Vec<Source> {
        let m = self.m;
        let name = &m[at..to];
        let body = self.around.open + 1;
        let mut out = vec![];
        // The parts of the element that an assignment after the one at hand always replaces.
        let mut replaced: Vec<Vec<usize>> = vec![];
        if at > body {
            let text = String::from_utf8_lossy(name);
            let binding = |at: usize| shadow_binding(&m[body..self.around.close], &text, at - body);
            for word in words(m, name, body, at).into_iter().rev() {
                // `pair = …`, and `pair.1 = …` when that is the element, holds it or is a part of it.
                let (mut end, mut elements) = (word + name.len(), vec![]);
                while let Some((index, after)) = index_at(m, end, self.around.close) {
                    elements.push(index);
                    end = after;
                }
                let is_part = elements.len() > path.len() && elements.starts_with(path);
                let left = if is_part { Some(&path[..0]) } else { path.strip_prefix(elements.as_slice()) };
                let Some(left) = left.filter(|_| !is_field(m, word)) else { continue };
                let Some(((start, end), value)) = assigned_value(m, (word, end), self.around.close, left) else { continue };
                // The assignment that holds `at`, one to another local of the name, one in the other
                // branch of an `if` or of a `match` that no loop inside the pass repeats, one in a block
                // that leaves the pass, and one in a closure that has not run give it nothing.
                if end > at || binding(word) != binding(at) || exclusive_execution(m, body, &[word], &[at], true) {
                    continue;
                }
                if self.leaves(start, at) || self.waits(start, at) {
                    continue;
                }
                let number = || is_number(m, value.0) || self.starts_as_number(name, at, &elements);
                if !is_part || !(replaced.iter().any(|part| elements.starts_with(part)) || number()) {
                    let left = parts_after(&replaced, if is_part { &elements } else { path });
                    out.extend(remaining(m, value, &left).into_iter().map(Source::Value));
                }
                let alone = m[..start].trim_ascii_end().strip_suffix(b"*").unwrap_or(&m[..start]).trim_ascii_end();
                let block = enclosing_open(m, start).filter(|&open| m[open] == b'{').and_then(|open| matching(m, open));
                if matches!(alone.last(), Some(b'{' | b'}' | b';')) && block.is_some_and(|close| at < close) {
                    if !is_part {
                        return out;
                    }
                    replaced.push(elements);
                }
            }
        }
        match self.source(name, at, path) {
            Source::Value(value) => out.extend(remaining(m, value, &parts_after(&replaced, path)).into_iter().map(Source::Value)),
            source => out.push(source),
        }
        out
    }

    /// Whether the statement at `from` is in a closure that a `let` before `at` names, and the pass does
    /// not name the closure again before `at`: `let update = || { pair.1 = s; };`.
    fn waits(&self, from: usize, at: usize) -> bool {
        let m = self.m;
        words(m, b"let", self.around.open + 1, from).into_iter().any(|binding| {
            let eq = let_pattern_end(m, binding);
            let end = statement_end(m, eq);
            if eq >= from || end <= from || end > at {
                return false;
            }
            let pipe = after_move(m, skip_ws(m, eq + 1));
            if m[pipe] != b'|' || closure_params_end(m, pipe, from).is_none() {
                return false;
            }
            let pattern = binding + "let".len();
            let names = pattern_names(&norm_words(&m[pattern..annotation_start(m, pattern, eq)])).collect::<Vec<_>>();
            names.iter().all(|name| words(m, name.as_bytes(), end, at).is_empty())
        })
    }

    /// Whether the element at `path` of the name `name` at `at` has a number or a `bool` where the name is
    /// bound, as the first one in `let mut pair = (0, line);`, so that it is never a text.
    fn starts_as_number(&self, name: &[u8], at: usize, path: &[usize]) -> bool {
        matches!(self.source(name, at, path), Source::Value((value, left)) if left.is_empty() && is_number(self.m, value))
    }

    /// Whether the pass ends between the statement at `from` and `at`: a block around the statement that
    /// ends before `at` goes on to a `return`, or to a `continue` or `break` of the loop itself or of
    /// one around it. A statement in a closure is not followed.
    fn leaves(&self, from: usize, at: usize) -> bool {
        let (m, around) = (self.m, self.around);
        let mut blocks: Vec<(usize, Span)> = vec![];
        let mut inner = from;
        while let Some(open) = enclosing_open(m, inner).filter(|&open| open > around.open) {
            let head = m[..open].trim_ascii_end();
            let head = &head[head.iter().rposition(|&c| matches!(c, b'{' | b'}' | b';')).map_or(0, |end| end + 1)..];
            // A `return` in `|n| { … }` or `|n| -> bool { … }` ends the closure.
            if m[open] != b'{' || head.ends_with(b"|") || contains(head, b"->") {
                return false;
            }
            if let Some(close) = matching(m, open).filter(|&close| close < at) {
                blocks.push((inner, (open, close)));
            }
            inner = open;
        }
        // A `break` in a loop inside the pass only leaves that loop, unless it has the label of another.
        let of_pass = |end: usize| {
            let all = loops(m);
            match label(m, skip_ws(m, end)) {
                Some(name) => all.iter().any(|l| l.start <= around.start && around.close <= l.close && l.label(m) == Some(name)),
                None => all.iter().rfind(|l| l.repeats(end)).is_some_and(|l| l.start == around.start),
            }
        };
        blocks.into_iter().any(|(inner, (open, close))| {
            [&b"return"[..], b"continue", b"break"].into_iter().any(|word| {
                words(m, word, inner, close).into_iter().any(|end| {
                    let statement = matches!(m[..end].trim_ascii_end().last(), Some(b'{' | b'}' | b';'));
                    statement && enclosing_open(m, end) == Some(open) && (word == b"return" || of_pass(end + word.len()))
                })
            })
        })
    }

    /// Where the name `name` at `at` is bound, and the value that its element at `path` gets there.
    fn source(&self, name: &[u8], at: usize, path: &[usize]) -> Source {
        let (m, around) = (self.m, self.around);
        let body = around.open + 1;
        // In the condition of a `while`, only the `let`s before the one that holds `at` bind names.
        let mut head = words(m, b"let", around.start, around.open.min(at));
        if at < body {
            head.pop();
        } else if !around.binds(m, &String::from_utf8_lossy(name), at) {
            return Source::Outside;
        }
        let in_head = head.into_iter().rfind(|&binding| pattern_binds(m, name, binding + "let".len(), let_pattern_end(m, binding)));
        let code = &m[body..around.close];
        let inside = at.checked_sub(body).map(|at| {
            let text = String::from_utf8_lossy(name);
            (let_binding(code, name, at), arm_binding(code, &text, at), inner_binding(code, &text, at))
        });
        let value = match inside {
            Some((Some(binding), _, inner)) if inner < Some(binding) => let_value(m, body + binding, name, around.close, path),
            // `match s.split_once('=') { Some((name, after)) => …`.
            Some((_, Some(arm), inner)) if inner == Some(arm) => scrutinee(m, body + arm, name, path),
            // A `for` or a closure in the pass binds it.
            Some((_, _, Some(_))) => None,
            _ => match in_head {
                Some(binding) => let_value(m, binding, name, around.close, path),
                None if at < body => return Source::Outside,
                None => None,
            },
        };
        value.map_or(Source::Pattern, Source::Value)
    }
}

/// The value that the `let` at `binding` gives the element of `name` at `path`, up to a block or an `&&`
/// after it, or `to`.
fn let_value(m: &[u8], binding: usize, name: &[u8], to: usize, path: &[usize]) -> Option<Place> {
    let eq = let_pattern_end(m, binding);
    let end = statement_end(m, eq).min(to);
    m.get(eq..end)?.strip_prefix(b"=")?;
    // A block or an `&&` inside a tuple does not end it.
    let open = skip_ws(m, eq + 1);
    let from = matching(m, open).filter(|&close| m[open] == b'(' && close < end).unwrap_or(eq);
    let after = &m[from + 1..end];
    let block = after.iter().position(|&c| c == b'{');
    let and = after.windows(2).position(|two| two == b"&&");
    let end = block.into_iter().chain(and).min().map_or(end, |stop| from + 1 + stop);
    // The `else` of a `let … else`.
    let value = m[eq + 1..end].trim_ascii_end();
    let value = value.strip_suffix(b"else").filter(|rest| !rest.last().is_some_and(|&c| is_ident(c))).unwrap_or(value);
    let value = (eq + 1, eq + 1 + value.len());
    let pattern = binding + "let".len();
    Some(part_of(m, name, (pattern, annotation_start(m, pattern, eq)), value, path))
}

/// The value that the `match` whose arm has its guard or its `=>` at `arm`, or starts there, gives the
/// element at `path` of `name` in the pattern of the arm.
fn scrutinee(m: &[u8], arm: usize, name: &[u8], path: &[usize]) -> Option<Place> {
    let open = enclosing_open(m, arm)?;
    let keyword = words(m, b"match", 0, open).pop()?;
    let arrow = find(m, b"=>", arm)?;
    let from = arm_start(m, open, arrow);
    let guard = words(m, b"if", from, arrow).first().copied().unwrap_or(arrow);
    Some(part_of(m, name, (from, guard), (keyword + "match".len(), open), path))
}

/// The span of an assignment, and what it gives the element at `path` of the name in `span`: `s` in
/// `rest = s;`, and also for `rest` in `(step, rest) = (1, s);`. `None` where the name is not assigned
/// to.
fn assigned_value(m: &[u8], span: Span, to: usize, path: &[usize]) -> Option<(Span, Place)> {
    let mut target = span;
    let eq = loop {
        let eq = skip_ws(m, target.1);
        if is_assignment(m, eq) {
            break eq;
        }
        // The next tuple around it, but not the arguments of a call and not the pattern of a `let`.
        let open = enclosing_open(m, target.0).filter(|&open| m[open] == b'(')?;
        if m[..open].trim_ascii_end().last().is_some_and(|&c| is_ident(c) || matches!(c, b'!' | b'>' | b')' | b']')) {
            return None;
        }
        target = (open, matching(m, open)? + 1);
    };
    // `let rest = …`, the field `line.rest = …` and the argument `format!("{rest}", rest = …)`.
    let before = m[..target.0].trim_ascii_end();
    if matches!(before.last(), Some(b'.' | b',' | b'(')) || [&b"let"[..], b"mut"].iter().any(|word| before.ends_with(word)) {
        return None;
    }
    let block = enclosing_open(m, eq).and_then(|open| matching(m, open)).unwrap_or(to);
    let end = statement_end(m, eq).min(block).min(to);
    // The value of an arm ends at its `,`.
    let end = split_args(m, eq + 1, end).first().map_or(end, |&(_, comma)| comma);
    Some(((target.0, end), part_of(m, &m[span.0..span.1], target, (eq + 1, end), path)))
}

/// The part of the expression in `value` that the element at `path` of `name` gets in the pattern in
/// `pattern`: `s` for `rest` in `(step, rest)` and `(1, s)`, and the element 1 of `pair` for it in
/// `(step, rest)` and `pair`. In any other pattern, such as `Some(rest)`, it is all of the value.
fn part_of(m: &[u8], name: &[u8], pattern: Span, value: Span, path: &[usize]) -> Place {
    let Some(names) = tuple(m, pattern) else {
        let path = if is_whole(m, name, pattern) { path } else { &[] };
        return tuple(m, value).and_then(|parts| element(m, parts, path)).unwrap_or_else(|| (value, path.to_vec()));
    };
    let binds = |&(from, to): &Span| pattern_places(m, name, from, to).into_iter().any(|at| !is_field(m, at) && !in_index(m, at, from));
    let Some(index) = names.iter().position(binds) else { return (value, vec![]) };
    // The elements after a `..` count from the end.
    let skips = names[..index].iter().any(|&(from, to)| m[from..to].trim_ascii() == b"..");
    let Some(values) = tuple(m, value) else {
        if skips {
            return (value, vec![]);
        }
        let (value, mut path) = part_of(m, name, names[index], value, path);
        path.insert(0, index);
        return (value, path);
    };
    let place = if skips { (values.len() + index).checked_sub(names.len()) } else { Some(index) };
    place.and_then(|place| values.get(place)).map_or((value, vec![]), |&value| part_of(m, name, names[index], value, path))
}

/// Whether the pattern in `pattern`, which is no tuple, gives all of the value to `name`: `rest`,
/// `mut rest`, `(rest)` and `rest @ (_, _)`.
fn is_whole(m: &[u8], name: &[u8], (from, to): Span) -> bool {
    let mut pattern = m[from..to].trim_ascii();
    while let Some(after) = [&b"&"[..], b"(", b"mut ", b"ref "].iter().find_map(|&before| pattern.strip_prefix(before)) {
        pattern = after.trim_ascii_start();
    }
    pattern.strip_prefix(name).is_some_and(|after| {
        let after = after.trim_ascii_start();
        after.starts_with(b"@") || after.iter().all(|&c| c == b')' || c.is_ascii_whitespace())
    })
}

/// Whether the name at `at` is the field of something: `rest` in `row.rest`.
fn is_field(m: &[u8], at: usize) -> bool {
    m[..at].trim_ascii_end().ends_with(b".")
}

/// Whether the name at `at` is in an index in the code from `from`: `rest` in `rows[rest]`, but not in
/// the pattern `[rest, ..]`.
fn in_index(m: &[u8], at: usize, from: usize) -> bool {
    let mut opens = successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from);
    opens.any(|open| {
        let before = m[from..open].trim_ascii_end();
        // The pattern `&mut [rest, ..]`.
        let word = before.rsplit(|&c| !is_ident(c)).next().unwrap_or(before);
        m[open] == b'[' && word != b"mut" && before.last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']'))
    })
}

/// Whether the expression in `span` is a `bool`, a length or starts with a number.
fn is_number(m: &[u8], (from, to): Span) -> bool {
    let value = norm(&m[from..to]);
    let number = value.trim_start_matches(['-', '&']).starts_with(|c: char| c.is_ascii_digit());
    number || value.ends_with(".len()") || value == "true" || value == "false"
}

/// The elements of the tuple in `span`, which can have a `&` or parentheses around it: `1` and `s` for
/// `(1, s)`. `None` for anything else, such as `(s)` and `(1, s).1`.
fn tuple(m: &[u8], (from, to): Span) -> Option<Vec<Span>> {
    let open = from + m.get(from..to)?.iter().position(|&c| c != b'&' && !c.is_ascii_whitespace())?;
    let close = matching(m, open).filter(|&close| m[open] == b'(' && close < to)?;
    if !m[close + 1..to].trim_ascii().is_empty() {
        return None;
    }
    let parts = split_args(m, open + 1, close);
    if let [one] = parts[..] { tuple(m, one) } else { Some(parts) }
}

/// The element at `path` of a tuple with the elements `parts`: the first for 0, and the second of the
/// first for 0 and 1. An element that is no tuple, such as a name, keeps the rest of `path`. `None` when
/// `path` is empty or the tuple has no such element.
fn element(m: &[u8], mut parts: Vec<Span>, mut path: &[usize]) -> Option<Place> {
    loop {
        let (&index, left) = path.split_first()?;
        let part = *parts.get(index)?;
        match tuple(m, part) {
            Some(inner) if !left.is_empty() => (parts, path) = (inner, left),
            _ => return Some((part, left.to_vec())),
        }
    }
}

/// The elements in `replaced` that are parts of the element at `path`, as they are counted from there.
fn parts_after(replaced: &[Vec<usize>], path: &[usize]) -> Vec<Vec<usize>> {
    replaced.iter().filter_map(|part| part.strip_prefix(path)).map(<[usize]>::to_vec).collect()
}

/// What is left of `value` when later assignments replace its elements in `replaced`: `line` in
/// `(s, line)` without the element 0. Lengths and other numbers in the tuple are left out too. A value
/// that is no tuple, such as a name or a call, is kept whole.
fn remaining(m: &[u8], value: Place, replaced: &[Vec<usize>]) -> Vec<Place> {
    if replaced.is_empty() {
        return vec![value];
    }
    if replaced.iter().any(Vec::is_empty) {
        return vec![];
    }
    let Some(parts) = tuple(m, value.0).filter(|_| value.1.is_empty()) else { return vec![value] };
    let parts = parts.into_iter().enumerate().filter(|&(_, part)| !is_number(m, part));
    parts.flat_map(|(index, part)| remaining(m, (part, vec![]), &parts_after(replaced, &[index]))).collect()
}

/// The elements that the code in `span`, which follows a name or a tuple, takes from it: 0 and 1 for
/// `.0.1`. Those in `path` come after them when nothing else follows, as `.trim()` would.
fn taken(m: &[u8], (mut after, to): Span, path: &[usize]) -> Vec<usize> {
    let mut out = vec![];
    loop {
        // The parentheses around it end before the `.0`: `((line, s)).0`.
        while after < to && (m[after] == b')' || m[after].is_ascii_whitespace()) {
            after += 1;
        }
        if after >= to {
            out.extend(path);
            return out;
        }
        let Some((index, end)) = index_at(m, after, to) else { return out };
        out.push(index);
        after = end;
    }
}

/// The index in the `.0` at `at`, and where it ends.
fn index_at(m: &[u8], at: usize, to: usize) -> Option<(usize, usize)> {
    let dot = skip_ws(m, at);
    if m.get(dot) != Some(&b'.') {
        return None;
    }
    let from = skip_ws(m, dot + 1);
    let digits = m.get(from..to)?.iter().take_while(|c| c.is_ascii_digit()).count();
    let index = std::str::from_utf8(&m[from..from + digits]).ok()?.parse().ok()?;
    Some((index, from + digits))
}

/// The texts of which the code in `span` takes a slice without an end: `text[at..]`, `text.get(at..)`.
fn rests(m: &[u8], (from, to): Span) -> Vec<Span> {
    let sliced = |open: usize| {
        let start = matching(m, open).and_then(|close| m[open + 1..close].trim_ascii_end().strip_suffix(b".."))?;
        if start.trim_ascii().is_empty() {
            return None;
        }
        let at = if m[open] == b'[' { open } else { m[..open].strip_suffix(b".get")?.len() + 1 };
        Some(receiver(m, at)).filter(|text| text.0 < text.1)
    };
    (from..to).filter(|&i| matches!(m[i], b'[' | b'(')).filter_map(sliced).collect()
}

/// What the expression in `span` gives when it has no other value, and the elements that are taken from
/// it: `s` in `line.get(1..).unwrap_or(s)`, and `s` with 1 in `pair.unwrap_or(s).1`. A constant, a number,
/// a place in a text, the name of a function, a closure with a block and a tuple in a `Some` or an `Ok`
/// are left out.
fn fallbacks(m: &[u8], (from, to): Span, path: &[usize]) -> Vec<Place> {
    // Not in an index, in the arguments of a call or in an element of a tuple.
    let of_whole = |at: usize| {
        let mut opens = successors(enclosing_open(m, at), |&open| enclosing_open(m, open)).take_while(|&open| open >= from);
        opens.all(|open| {
            let alone = m[from..open].iter().all(|&c| matches!(c, b'&' | b'*' | b'(') || c.is_ascii_whitespace());
            alone && m[open] == b'(' && matching(m, open).is_some_and(|close| split_args(m, open + 1, close).len() == 1)
        })
    };
    let mut out = vec![];
    for (at, name, method) in calls_at(m, from, to) {
        if !method || !FALLBACKS.contains(&name.as_str()) || !of_whole(at) {
            continue;
        }
        let Some(mut value) = fallback(m, at, &name) else { continue };
        // `line.find('#').map(|at| at + 1).unwrap_or(limit)`, but not a slice of the text up to there.
        let chain = receiver(m, at);
        let place = calls_at(m, chain.0, chain.1).into_iter().any(|(call, name, method)| {
            let of_chain = enclosing_open(m, call).is_none_or(|open| open < chain.0);
            method && of_chain && matches!(name.as_str(), "find" | "rfind" | "position" | "rposition" | "char_indices")
        });
        if place && rests(m, chain).is_empty() {
            continue;
        }
        let mut path = call_end(m, at).map_or(vec![], |after| taken(m, (after, to), path));
        let wrapped = [&b"Some("[..], b"Ok("].iter().any(|open| m[value.0..value.1].starts_with(open));
        // The elements that a pattern such as `Some((key, rest))` takes from it are not known here.
        if let Some(&inner) = arguments(m, value.0).first().filter(|_| wrapped) {
            if tuple(m, inner).is_some() {
                continue;
            }
            value = inner;
        } else if let Some(place) = tuple(m, value).and_then(|parts| element(m, parts, &path)) {
            (value, path) = place;
        }
        let value = ungrouped(m, value);
        if !is_constant(m, value) && !is_number(m, value) {
            out.push((value, path));
        }
    }
    out
}

/// What the call of `name` at `at`, one of the [`FALLBACKS`], gives when there is no other value: its first
/// argument, or the value of the closure there. `None` for the name of a function and for a closure with
/// a block.
fn fallback(m: &[u8], at: usize, name: &str) -> Option<Span> {
    let (from, to) = ungrouped(m, *arguments(m, at).first()?);
    if !name.ends_with("_else") {
        return Some((from, to));
    }
    let pipe = after_move(m, from);
    let close = closure_params_end(m, pipe, to).filter(|_| m[pipe] == b'|')?;
    let (from, to) = ungrouped(m, (close + 1, to));
    (!m[from..to].starts_with(b"{") && !m[from..to].starts_with(b"->")).then_some((from, to))
}

/// Where the parameters of the closure at `at` start, after its `move`.
fn after_move(m: &[u8], at: usize) -> usize {
    if m[at..].starts_with(b"move") { skip_ws(m, at + "move".len()) } else { at }
}

/// The expression in `span` without a `&` before it and the parentheses around it: `EMPTY` for `(EMPTY)`.
/// A tuple keeps its parentheses, also one with a single element, such as `(EMPTY,)`.
fn ungrouped(m: &[u8], (mut from, mut to): Span) -> Span {
    loop {
        from = skip_ws(m, from).min(to);
        to = from + m[from..to].trim_ascii_end().len();
        if m[from..to].starts_with(b"&") {
            from += 1;
            continue;
        }
        let inner = matching(m, from).filter(|&close| m[from] == b'(' && close + 1 == to).map(|close| (from + 1, close));
        let grouped = |&(start, end): &Span| split_args(m, start, end).len() == 1 && !m[start..end].trim_ascii_end().ends_with(b",");
        let Some(inner) = inner.filter(grouped) else { return (from, to) };
        (from, to) = inner;
    }
}

/// Whether the expression in `span` is `None`, `EMPTY`, `Row::EMPTY`, a list, a text literal or what
/// `pending.take()` gives.
fn is_constant(m: &[u8], (from, to): Span) -> bool {
    let value = norm(&m[from..to]);
    let value = value.trim_start_matches('&');
    let last = value.rsplit("::").next().unwrap_or(value);
    let named = last.starts_with(|c: char| c.is_ascii_uppercase()) && last.bytes().all(is_ident);
    // The mask keeps the quotes and the prefix of `b""` and `r#""#`.
    named || value.starts_with('[') || value.ends_with(['"', '#']) || value.ends_with(".take()")
}

/// What the expression in `span` starts from: the name `text` in `&text.lines()`,
/// `match text.find('a')` and `if let Some(at) = text.find('a')`. `path` has the elements that are taken
/// from the value of the expression.
fn root(m: &[u8], (from, to): Span, mut path: &[usize]) -> Root {
    let mut at = from;
    loop {
        at = skip_ws(m, at);
        // The value of a `let` ends at the `{` of a block.
        if m.get(at).is_some_and(|c| matches!(c, b'{' | b'[')) {
            return Root::Other;
        }
        if at >= to {
            return Root::Fresh;
        }
        if m[at] == b'('
            && let Some(close) = matching(m, at)
        {
            let parts = split_args(m, at + 1, close);
            if parts.len() > 1 {
                let path = taken(m, (close + 1, to), path);
                return element(m, parts.clone(), &path).map_or(Root::Tuple(parts), |part| Root::Element(at, part));
            }
        }
        if matches!(m[at], b'&' | b'*' | b'(') {
            at += 1;
            continue;
        }
        let end = at + m[at..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        let next = skip_turbofish(m, skip_ws(m, end));
        match &m[at..end] {
            b"mut" => at = end,
            // The value comes from the arms, whose elements can be in another order.
            b"match" => {
                path = &[];
                at = end;
            }
            b"if" if m[next..].starts_with(b"let ") => {
                path = &[];
                at = let_pattern_end(m, next) + 1;
            }
            b"if" | b"unsafe" | b"loop" => return Root::Other,
            b"" => return Root::Fresh,
            name if name[0].is_ascii_digit() || (m.get(next) == Some(&b'!') && m.get(next + 1) != Some(&b'=')) => return Root::Fresh,
            _ if m.get(next) == Some(&b'(') => {
                // `arguments` reads the last part of `parse::rest(…)`.
                let last = m[at..end].iter().rev().take_while(|&&c| is_ident(c)).count();
                return Root::Call(end - last);
            }
            _ => return Root::Name((at, end), taken(m, (end, to), path)),
        }
    }
}

fn receiver_start(m: &[u8], at: usize) -> usize {
    receiver(m, at).0
}

/// Where the loop compares the results of the searches at `first` and `second`.
fn compared(m: &[u8], first: usize, second: usize, around: &Loop) -> Option<usize> {
    let (a, b) = (names(m, first, around.close), names(m, second, around.close));
    let span = around.repeated();
    // `[s.find('a'), s.find('b')].into_iter().flatten().min()`.
    let list = |at: usize| (0..3).scan(at, |at, _| enclosing_open(m, *at).inspect(|open| *at = *open)).find(|&open| m[open] == b'[');
    let nearest = list(first).filter(|&open| list(second) == Some(open)).and_then(|open| matching(m, open)).and_then(|close| {
        // An array around the whole loop ends after it.
        let after = m.get(close + 1..statement_end(m, close + 1).min(span.1))?;
        let call = [&b".min()"[..], b".max()"].iter().find_map(|call| find(after, call, 0))?;
        Some(close + 1 + call)
    });
    // `s.find('a') < s.find('b')`.
    let direct = call_end(m, first).filter(|&end| {
        // The second search can be an argument of the first.
        let between = m.get(end..receiver_start(m, second)).map(norm);
        matches!(between.as_deref(), Some("<" | ">" | "<=" | ">="))
    });
    let mut pairs = a.iter().flat_map(|a| b.iter().map(move |b| (a, b))).filter(|(a, b)| a != b);
    nearest.or(direct).or_else(|| pairs.find_map(|(a, b)| ordered(m, a, b, span).or_else(|| ordered(m, b, a, span))))
}

/// Where the code in `span` orders the values `a` and `b`: `a < b`, `a.min(b)`.
fn ordered(m: &[u8], a: &str, b: &str, (from, to): Span) -> Option<usize> {
    words(m, a.as_bytes(), from, to).into_iter().find(|&at| {
        let rest = norm(&m[at + a.len()..to.min(at + a.len() + 80)]);
        let rest = rest.strip_prefix(".len()").unwrap_or(&rest);
        let other = [".min(", ".max(", "<=", ">=", "<", ">"].iter().find_map(|op| rest.strip_prefix(op));
        other.is_some_and(|other| {
            let other = other.trim_start_matches(['*', '&', '(']);
            other.strip_prefix(b).is_some_and(|after| !after.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '(' || c == ':'))
        })
    })
}

/// Just past the `)` of the call whose name starts at `at`.
fn call_end(m: &[u8], at: usize) -> Option<usize> {
    let name = m[at..].iter().take_while(|&&c| is_ident(c)).count();
    matching(m, skip_turbofish(m, skip_ws(m, at + name))).map(|close| close + 1)
}

/// The names that the loop, which ends at `to`, gives to the result of the search at `at`.
fn names(m: &[u8], at: usize, to: usize) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let start = receiver_start(m, at);
    let Some(mut end) = call_end(m, at) else { return out };
    // The parameters of the closures after it: `.filter(|&semi| semi < open)`.
    loop {
        let dot = skip_ws(m, end);
        if m.get(dot) == Some(&b'?') {
            end = dot + 1;
            continue;
        }
        if m.get(dot) != Some(&b'.') {
            break;
        }
        let method = skip_ws(m, dot + 1);
        for (from, to) in arguments(m, method) {
            let pipe = skip_ws(m, from);
            if m.get(pipe) == Some(&b'|')
                && let Some(close) = closure_params_end(m, pipe, to)
            {
                out.extend(pattern_names(&norm_words(&m[pipe..=close])));
            }
        }
        match call_end(m, method) {
            Some(after) => end = after,
            None => break,
        }
    }
    // The pattern of the `let` or the `match` it is the value of, or of its place in a tuple.
    let open = enclosing_open(m, start).filter(|&open| {
        let before = m[..open].trim_ascii_end();
        m[open] == b'(' && (before.ends_with(b"match") || !before.last().is_some_and(|&c| is_ident(c) || c == b'!'))
    });
    let tuple = open.and_then(|open| {
        let close = matching(m, open)?;
        let index = split_args(m, open + 1, close).iter().position(|&(from, to)| from <= start && start < to)?;
        Some((open, close + 1, index))
    });
    let (value, value_end, index) = tuple.map_or((start, end, None), |(open, close, index)| (open, close, Some(index)));
    let before = m[..value].trim_ascii_end();
    if before.ends_with(b"=") {
        let eq = before.len() - 1;
        if let Some(binding) = words(m, b"let", eq.saturating_sub(200), eq).pop()
            && let_pattern_end(m, binding) == eq
        {
            out.extend(part(m, (binding + "let".len(), eq), index));
        }
    } else if before.ends_with(b"match") {
        let open = skip_ws(m, value_end);
        if m.get(open) == Some(&b'{')
            && let Some(close) = matching(m, open).filter(|&close| close <= to)
        {
            for arrow in (open..close).filter(|&j| m[j..].starts_with(b"=>") && enclosing_open(m, j) == Some(open)) {
                let from = arm_start(m, open, arrow);
                let guard = words(m, b"if", from, arrow).first().copied().unwrap_or(arrow);
                out.extend(part(m, (from, guard), index));
            }
        }
    }
    out
}

/// Where the pattern of the arm whose `=>` is at `arrow` starts, in the `match` that opens at `open`.
fn arm_start(m: &[u8], open: usize, arrow: usize) -> usize {
    let mut from = open + 1;
    let mut i = open + 1;
    while i < arrow {
        match m[i] {
            b'(' | b'[' | b'{' => {
                // The body of the arm before it, which needs no comma.
                let body = m[i] == b'{' && m[..i].trim_ascii_end().ends_with(b"=>");
                i = matching(m, i).map_or(arrow, |close| close + 1);
                if body {
                    from = i;
                }
            }
            b',' => {
                i += 1;
                from = i;
            }
            _ => i += 1,
        }
    }
    from
}

/// The names that the pattern in `span` binds, or those of its element `index` when it is a tuple.
fn part(m: &[u8], (from, to): Span, index: Option<usize>) -> Vec<String> {
    let Some(index) = index else { return pattern_names(&norm_words(&m[from..to])).collect() };
    let open = skip_ws(m, from);
    let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return vec![] };
    split_args(m, open + 1, close).get(index).map(|&(from, to)| pattern_names(&norm_words(&m[from..to])).collect()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/read.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "paired-search").collect()
    }

    fn in_reader(body: &str) -> usize {
        hits(&format!("fn read(mut s: &str) {{\n{body}\n}}\n")).len()
    }

    /// Rules in braces, and statements that end at a `;` before the next brace.
    const PLAIN: &str = "loop {\n    let Some(open) = s.find('{') else { break };\n    if let Some(semi) = s.find(';').filter(|&semi| semi < open) {\n        s = &s[semi + 1..];\n        continue;\n    }\n    s = rule(&s[open..]);\n}";

    #[test]
    fn two_searches_of_the_rest_with_the_nearer_result_used_are_reported() {
        for body in [
            PLAIN,
            "while !s.is_empty() {\n    let a = s.find('a').unwrap_or(s.len());\n    let b = s.find('b').unwrap_or(s.len());\n    s = &s[a.min(b)..];\n}",
            "while let Some(rest) = text.get(at..) {\n    let end = match (rest.find('['), rest.find('>')) {\n        (Some(open), Some(gt)) if open < gt => open,\n        (_, Some(gt)) => gt,\n        _ => return,\n    };\n    at += end;\n}",
            "loop {\n    let rest = &text[at..];\n    let (open, gt) = (rest.find('['), rest.find('>'));\n    if gt < open {\n        return;\n    }\n    at += 1;\n}",
            "loop {\n    let Some((name, after)) = s.split_once('=') else { break };\n    let Some((line, _)) = s.split_once('|') else { break };\n    if name.len() < line.len() {\n        keep(name);\n    }\n    s = after;\n}",
            "loop {\n    let Some(end) = [s.find('a'), s.find('b')].into_iter().flatten().min() else { break };\n    s = &s[end..];\n}",
            "while !b.is_empty() {\n    let lf = b.iter().position(|&c| c == LF);\n    let cr = b.iter().position(|&c| c == CR);\n    if cr < lf {\n        lines += 1;\n    }\n    b = &b[1..];\n}",
            "loop {\n    if s.find('a') < s.find('b') {\n        first();\n    }\n    s = &s[1..];\n}",
            // The rest through other locals, through a split and from the condition of a `while`.
            "loop {\n    let b = text.as_bytes();\n    let line = &b[at..];\n    let rest = &line[1..];\n    let lf = rest.iter().position(|&c| c == LF).unwrap_or(0);\n    let cr = rest.iter().position(|&c| c == CR).unwrap_or(0);\n    at += lf.min(cr);\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let (_, after) = s.split_at(a.min(b));\n    s = after.trim_start();\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    s = s.trim_start().strip_prefix(',').unwrap_or(\"\");\n}",
            "while let Some(all) = text.get(at..) {\n    let rest = &all[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    at += a.min(b);\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let (_, after) = s.split_at(a.min(b));\n    let after: &str = after.trim_start();\n    s = after;\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    match s.split_once('=') {\n        Some((_, after)) => s = after,\n        None => break,\n    }\n}",
            "loop {\n    let (_, tail) = s.split_at(1);\n    let rest = &tail[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    s = &rest[a.min(b)..];\n}",
            "loop {\n    let src = text.as_str();\n    let rest = &src[at..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    at += a.min(b) + 1;\n}",
            // A slice that ends where the text does, the rest of an iterator, and a function that gets the text.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    s = &s[a.min(b) + 1..s.len()];\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let mut chars = s.chars();\n    chars.nth(a.min(b));\n    s = chars.as_str();\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    s = after(s, a.min(b));\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    s = skip(1, s);\n    keep(a.min(b));\n}",
            // The rest from an `if`, and a part of the text itself.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    s = if let Some(after) = s.strip_prefix(',') { after } else { \"\" };\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let after = if a < 1 { s } else { skip(s) };\n    s = after;\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    s = s.splitn(2, ',').nth(1).unwrap_or(\"\");\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut parts = s.splitn(2, ',');\n    parts.next();\n    s = parts.next().unwrap_or(\"\");\n}",
            // One entry of a list, whose index the loop does not change.
            "loop {\n    let rest = &texts[row][at..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    at += a.min(b) + 1;\n}",
            // The same entry on each pass.
            "while let Some(p) = stack.last_mut() {\n    let a = p.rest.find('a').unwrap_or(0);\n    let b = p.rest.find('b').unwrap_or(0);\n    p.rest = &p.rest[a.min(b)..];\n}",
            // The condition of a `while` binds the name again.
            "while let Some(rest) = rest.get(1..) {\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // A local that gets the rest after its `let`: in an `if`, in both branches, from itself.
            "while !s.is_empty() {\n    let a = s.find('a').unwrap_or(s.len());\n    let b = s.find('b').unwrap_or(s.len());\n    let mut after = \"\";\n    if a.min(b) < s.len() {\n        after = &s[a.min(b) + 1..];\n    }\n    s = after;\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let after;\n    if a < b {\n        after = &s[a + 1..];\n    } else {\n        after = &s[b + 1..];\n    }\n    s = after;\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut after = skip(s);\n    after = after.trim_start();\n    s = after;\n}",
            // A part of a tuple: in a `let`, an assignment and a `match`, and the whole tuple.
            "while !s.is_empty() {\n    let a = s.find('a').unwrap_or(s.len() - 1);\n    let b = s.find('b').unwrap_or(s.len() - 1);\n    let (step, rest) = (1, s);\n    s = &rest[a.min(b) + step..];\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let (.., (rest, _)) = (1, 2, (s, 3));\n    s = &rest[a.min(b)..];\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    (_, s) = s.split_at(a.min(b));\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let (mut step, mut rest) = (0, \"\");\n    (step, rest) = (1, s);\n    s = &rest[a.min(b) + step..];\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    match (1, s) {\n        (step, rest) => s = &rest[a.min(b) + step..],\n    }\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let pair = (1, s);\n    s = &pair.1[a.min(b)..];\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let (Some(n), rest) = (next(), s) else { break };\n    s = &rest[a.min(b) + n..];\n}",
            // The other part of the tuple is the one that only this pass has.
            "for line in text.lines() {\n    let rest = &(line, s).1[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = &((s, line), line).0.0[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = ((s, line), line);\n    let rest = &pair.0.0[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The same through the name of the inner tuple, also when its other part was followed before.
            "for line in text.lines() {\n    let inner = (s, line);\n    let pair = (inner, 0);\n    let rest = &pair.0.0[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let inner = (s, line);\n    let (old, _) = inner;\n    let rest = &old[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let inner = (s, line);\n    let pair = (inner, 0);\n    let rest = &longer(pair.0.1, pair.0.0)[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The arm of the `match` gives the parts in another order.
            "for line in text.lines() {\n    let inner = (s, line);\n    let turned = match inner {\n        (old, new) => (new, old),\n    };\n    let rest = &turned.1[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The tuple from its own elements, one element that gets another text, and a label with the name.
            "for line in text.lines() {\n    let mut pair = (s, line);\n    pair = (line, pair.0);\n    let rest = &pair.1[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut inner = (0, line);\n    if done {\n        inner.1 = s;\n    }\n    let (_, new) = inner;\n    let rest = &new[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = (line, old);\n    (row.s, s) = pair;\n    let rest = &s[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = (parse(line), s);\n    let (Row { tail: first, .. }, tail) = pair;\n    let rest = &tail[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The first name is the field of another struct, or an index.
            "for line in text.lines() {\n    (Row { rest: row.rest, .. }, rest) = (line, s);\n    let tail = &rest[1..];\n    let a = tail.find('a').unwrap_or(0);\n    let b = tail.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    (rows[rest], rest) = (line, s);\n    let tail = &rest[1..];\n    let a = tail.find('a').unwrap_or(0);\n    let b = tail.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The whole tuple after one element, or a part of one, gets the text.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut pair = (0, \"\");\n    pair.1 = s;\n    s = longest(pair);\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut pair = (0, (0, \"\"));\n    pair.1.1 = s;\n    s = longest(pair.1);\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut pair = (0, \"\");\n    pair.1 = s;\n    if done {\n        pair.1 = \"\";\n    }\n    s = longest(pair);\n}",
            // The text from before the pass takes the place of one that is not there.
            "while !s.is_empty() {\n    let a = s.find('a').unwrap_or(s.len() - 1);\n    let b = s.find('b').unwrap_or(s.len() - 1);\n    let inner = (s, fresh());\n    let pair = (inner, 0);\n    s = &pair.0.1.unwrap_or(s)[a.min(b) + 1..];\n}",
            "for line in text.lines() {\n    let rest = line.get(1..).unwrap_or(s);\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let row = parse(line);\n    let rest = &row.unwrap_or((line, s)).1[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    s = &lines.next().unwrap_or_else(|| s)[a.min(b)..];\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut parts = fresh().unwrap_or(s.split(','));\n    s = parts.next().unwrap_or(\"\");\n}",
            // The closure for a line that is there cuts the text, and the other value is the same text.
            "while !s.is_empty() {\n    let a = s.find('a').unwrap_or(s.len() - 1);\n    let b = s.find('b').unwrap_or(s.len() - 1);\n    s = lines.next().map_or(s, |_| &s[a.min(b) + 1..]);\n}",
            "while !s.is_empty() {\n    let a = s.find('a').unwrap_or(s.len() - 1);\n    let b = s.find('b').unwrap_or(s.len() - 1);\n    s = lines.next().map_or_else(|| s, |_| &s[a.min(b) + 1..]);\n}",
            // A closure that has run, and the element that no later assignment replaces.
            "for line in text.lines() {\n    let mut pair = (0, line);\n    let mut update = || { pair.1 = s; };\n    update();\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (line, s);\n    pair.0 = line;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (0, (\"\", line));\n    pair.1 = (line, s);\n    pair.1.0 = line;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a').unwrap_or(0);\n    let b = rest.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The `break` leaves only the inner loop, and the assignment before it is kept.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let mut after = \"\";\n    while more() {\n        after = &s[a.min(b) + 1..];\n        break;\n    }\n    s = after;\n}",
            // So do the `break` of a labeled block and the `return` of a closure.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let mut after = \"\";\n    'found: {\n        if a < b {\n            after = &s[a + 1..];\n            break 'found;\n        }\n        note();\n    }\n    s = after;\n}",
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let mut after = \"\";\n    items.iter().any(|n| {\n        if *n > a.min(b) {\n            after = &s[*n..];\n            return true;\n        }\n        false\n    });\n    s = after;\n}",
            // The next pass of the inner loop takes the other branch.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    keep(a.min(b));\n    let mut after = \"\";\n    for i in 0..2 {\n        if i == 0 {\n            after = &s[1..];\n        } else {\n            s = after;\n        }\n    }\n}",
            // Parentheses around one expression are no tuple.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = s.find('b').unwrap_or(0);\n    let rest = (s);\n    s = &(rest)[a.min(b)..];\n}",
            // A loop over the rest of a line, inside the loop that gives the lines.
            "for mut s in text.lines() {\n    loop {\n        let a = s.find('a').unwrap_or(0);\n        let b = s.find('b').unwrap_or(0);\n        s = &s[a.min(b)..];\n    }\n}",
        ] {
            assert_eq!(in_reader(body), 1, "{body}");
        }
    }

    #[test]
    fn searches_that_end_near_or_are_both_used_are_not_reported() {
        for body in [
            // One search for whichever comes first.
            "loop {\n    let Some(at) = s.find(['{', ';']) else { break };\n    s = &s[at + 1..];\n}",
            // The second search goes only up to the first, which the rule does not report.
            "loop {\n    let Some(open) = s.find('{') else { break };\n    if let Some(semi) = s[..open].find(';') {\n        s = &s[semi + 1..];\n        continue;\n    }\n    s = &s[open..];\n}",
            // Both are used, whichever comes first.
            "loop {\n    let Some(open) = s.find('{') else { break };\n    let Some(close) = s.find('}') else { break };\n    block(open, close);\n    s = &s[close + 1..];\n}",
            // Each pass has a text of its own, which it does not cut from a longer one.
            "for line in s.lines() {\n    let a = line.find('a').unwrap_or(0);\n    let b = line.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
            // The rest of a text that only this pass has.
            "for line in text.lines() {\n    let rest = line.get(1..).unwrap_or(\"\");\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "while let Some(line) = lines.next() {\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    s = &line[1..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n}",
            "for mut s in text.lines() {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = &s[1..];\n    emit(s);\n}",
            "for line in reader.lines() {\n    let Ok(line) = line else { continue };\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "loop {\n    let line = match lines.next() {\n        Some(line) => line,\n        None => break,\n    };\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for i in 0..n {\n    let line: &str = &lines[i];\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "while row < n {\n    let rest = &lines[row][1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n    row += 1;\n}",
            "loop {\n    let line = if let Some(line) = lines.next() { line } else { break };\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // A local that gets a part of the line after its `let`, or whose `let` is outside the loop.
            "for line in text.lines() {\n    let mut rest = \"\";\n    if line.len() > 1 {\n        rest = &line[1..];\n    }\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    rest = line;\n    s = &rest[1..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n}",
            // The other branch assigns a text from before the pass.
            "for line in text.lines() {\n    let mut rest = line;\n    if done {\n        rest = s;\n    } else {\n        s = &rest[1..];\n    }\n    *count += 1;\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    emit(rest);\n}",
            // A branch that leaves the pass does.
            "for line in text.lines() {\n    let mut rest = line;\n    if done {\n        rest = s;\n        emit(rest);\n        continue;\n    }\n    s = &rest[1..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n}",
            "'lines: for line in text.lines() {\n    let mut rest = line;\n    while more() {\n        rest = s;\n        emit(rest);\n        continue 'lines;\n    }\n    s = &rest[1..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n}",
            // The line is one part of a tuple, and the text from before the pass is the other.
            "for line in text.lines() {\n    let (old, rest) = (s, line);\n    s = &rest[1..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    emit(old);\n}",
            "for line in text.lines() {\n    let (rest, Some(n)) = (line, s.find(',')) else { continue };\n    s = &rest[n..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = (line, s.len());\n    s = &pair.0[1..];\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n}",
            // A tuple of which only the part of this pass is taken.
            "for line in text.lines() {\n    let rest = &(line, s).0[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = &((line, s)).0[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = &((s, line), s).0.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = (&s[1..], line).1;\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "while more() {\n    let line = (&mut lines, s).0.next().unwrap_or(\"\");\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = ((s, line), s);\n    let rest = &pair.0.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // The part of this pass from a tuple that has a name of its own.
            "for line in text.lines() {\n    let inner = (s, fresh());\n    let pair = (inner, 0);\n    let rest = &pair.0.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let inner = (s, line);\n    let rest = &(inner, 0).0.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let inner = (s, line);\n    let pair = &inner;\n    let rest = &(pair).1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = (0, (s, line));\n    let mut inner = pair.1;\n    let rest = &inner.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let inner = (s, line);\n    let (_, new) = inner;\n    let rest = &new[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let pair = ((s, line), 0);\n    match pair.0 {\n        (_, new) => {\n            let rest = &new[1..];\n            let a = rest.find('a');\n            let b = rest.find('b');\n            keep(a.min(b));\n        }\n    }\n}",
            // The tuple from its own elements, and the other element that gets a text from before the pass.
            "for line in text.lines() {\n    let mut pair = (line, s);\n    pair = (s, pair.0);\n    let rest = &pair.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (s, s);\n    pair.1 = line;\n    pair.0 = s;\n    let rest = &pair.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (0, line);\n    pair.0 = at;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (0, \"\");\n    pair.1 = s;\n    emit(pair);\n    pair.1 = line;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // The first name is the field of another struct.
            "for line in text.lines() {\n    (Row { rest: row.rest, .. }, rest) = (s, line);\n    let tail = &rest[1..];\n    let a = tail.find('a');\n    let b = tail.find('b');\n    keep(a.min(b));\n}",
            // What takes the place of a text that is not there is from this pass, a constant or an index.
            "for line in text.lines() {\n    let row = parse(line);\n    let rest = &row.unwrap_or((s, line)).1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = line.get(1..).or(None).unwrap_or(Row::EMPTY);\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = line.get(1..).map_or_else(String::new, keep);\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = &line[line.find(',').unwrap_or(n)..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in data.split(LF) {\n    let rest = line.get(1..).unwrap_or(&[]);\n    let a = rest.iter().position(is_a);\n    let b = rest.iter().position(is_b);\n    keep(a.min(b));\n}",
            "for line in data.split(LF) {\n    let rest = line.get(1..).unwrap_or(b\"\");\n    let a = rest.iter().position(is_a);\n    let b = rest.iter().position(is_b);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = &clean(line, line.find('#').unwrap_or(limit), line.rfind('#').map_or(text.len(), end))[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let Some((_, rest)) = line.split_once('=').or(Some((old, line))) else { continue };\n    let tail = &rest[1..];\n    let a = tail.find('a');\n    let b = tail.find('b');\n    keep(a.min(b));\n}",
            // The same text when there is no other line.
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().unwrap_or(s);\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().unwrap_or(s).trim();\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().map_or(s, str::trim);\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().unwrap_or_else(move || s);\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().unwrap_or_else(|_| (s));\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().unwrap_or(s.trim());\n}",
            // The closure cuts the other line.
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().map_or(s, |line| &line[1..]);\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().map_or(s, |s| &s[1..]);\n}",
            "loop {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = lines.next().map_or(s, |line| strip(line, &marks[1..]));\n}",
            // A closure that has not run.
            "for line in text.lines() {\n    let mut pair = (0, line);\n    let _update = || { pair.1 = s; };\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut tail = line;\n    let _update = move || tail = s;\n    let rest = &tail[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // A later assignment replaces the text from before the pass in a tuple.
            "for line in text.lines() {\n    let mut pair = (0, (\"\", line));\n    pair.1 = (s, line);\n    pair.1.0 = line;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (s, 0);\n    pair.0 = line;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let mut pair = (line, 0);\n    pair = (s, s.len());\n    pair.0 = line;\n    let rest = &longest(pair)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // A constant in parentheses.
            "for line in text.lines() {\n    let rest = line.get(1..).unwrap_or((EMPTY));\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let Some(tail) = line.get(1..).or(Some((EMPTY))) else { continue };\n    let rest = &tail[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // An empty list or a constant in a tuple or a `Some`, a line that was put back, and a place.
            "for line in data.split(LF) {\n    let (_, tail) = line.split_at_checked(4).unwrap_or((s, &[]));\n    let rest = &tail[1..];\n    let a = rest.iter().position(is_a);\n    let b = rest.iter().position(is_b);\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let Some(tail) = line.get(1..).or(Some(EMPTY)) else { continue };\n    let rest = &tail[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "loop {\n    let Some(line) = lines.next().or_else(|| pending.take()) else { break };\n    let rest = &line[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let rest = &cut(line, line.find('#').map(|at| at + 1).unwrap_or(limit))[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // A length in the tuple that gets another number, and a slice pattern.
            "for line in text.lines() {\n    let mut row = (line.len(), line);\n    row.0 = width;\n    let rest = &longest(row)[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            "for line in text.lines() {\n    let (&mut [first, ..], old) = (split(line), s);\n    let rest = &first[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n    emit(old);\n}",
            // A name for the whole tuple in a pattern.
            "for line in text.lines() {\n    let pair @ (_, _) = (s, line);\n    let rest = &pair.1[1..];\n    let a = rest.find('a');\n    let b = rest.find('b');\n    keep(a.min(b));\n}",
            // The same text, without the space around it.
            "for mut s in text.lines() {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = s.trim();\n    emit(s);\n}",
            "while more() {\n    let a = s.find('a');\n    let b = s.find('b');\n    keep(a.min(b));\n    s = s.trim();\n}",
            "loop {\n    let all = &s[..];\n    let a = all.find('a');\n    let b = all.find('b');\n    keep(a.min(b));\n}",
            // Test code in a loop that ships.
            "loop {\n    #[cfg(test)]\n    {\n        let a = s.find('a');\n        let b = s.find('b');\n        keep(a.min(b));\n    }\n    s = &s[1..];\n}",
            "loop {\n    let a = s.find('a');\n    #[cfg(test)]\n    assert!(a < s.find('b'));\n    s = &s[1..];\n}",
            // The searches run once.
            "let a = s.find('a').unwrap_or(0);\nlet b = s.find('b').unwrap_or(0);\ns = &s[a.min(b)..];\nloop {\n    step();\n}",
            // A search inside another one, and searches in a block inside an array.
            "for x in items {\n    let at = b.iter().position(|r| b.iter().position(|o| o.up == r.id).is_none());\n    keep(at);\n}",
            "let all = [loop {\n    let a = s.find('a');\n    let c = s.find('b');\n    keep(a, c);\n    s = &s[1..];\n}];",
            // Two texts.
            "loop {\n    let a = s.find('a').unwrap_or(0);\n    let b = t.find('a').unwrap_or(0);\n    s = &s[a.min(b)..];\n    t = &t[1..];\n}",
        ] {
            assert_eq!(in_reader(body), 0, "{body}");
        }
        let test = format!("#[cfg(test)]\nmod tests {{\nfn read(mut s: &str) {{\n{PLAIN}\n}}\n}}\n");
        assert!(hits(&test).is_empty(), "test code");
    }

    #[test]
    fn a_module_that_only_test_builds_have_is_not_read() {
        let src = format!("fn read(mut s: &str) {{\n{PLAIN}\n}}\n");
        let path = "crates/x/src/support.rs";
        // The last one also has a declaration without a `cfg`.
        for (pred, hits) in [("test", 0), ("all(test,unix)", 0), ("not(test)", 1), ("any(all(test),all())", 1)] {
            let ctx = Ctx { module_cfgs: [(path.to_owned(), vec![pred.to_owned()])].into(), ..Ctx::default() };
            let found = lint_file(path, &src, &ctx).into_iter().filter(|h| h.rule.id() == "paired-search").count();
            assert_eq!(found, hits, "{pred}");
        }
    }

    #[test]
    fn the_hit_covers_both_searches_and_takes_a_reason() {
        let src = format!("fn read(mut s: &str) {{\n{PLAIN}\n}}\n");
        let found = hits(&src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(3, "each pass searches the rest of `s` twice and uses the nearer result")]);
        for line in [2, 3, 4, 5] {
            assert!(touches(&found[0], Some(&[line].into())), "line {line}: the loop, a search or the cut");
        }
        assert!(!touches(&found[0], Some(&[6].into())), "the line after the cut");
        let apart = hits(
            "fn read(mut s: &str) {\n    loop {\n        let a = s.find('a');\n        let b = s.find('b');\n        note();\n        if a < b {\n            return;\n        }\n        s = &s[1..];\n    }\n}\n",
        );
        assert!(touches(&apart[0], Some(&[6].into())), "the line that compares the results");
        assert!(!touches(&apart[0], Some(&[5].into())), "the line before it");
        let followed = hits(
            "fn read(all: &str) {\n    loop {\n        let text = all;\n        note();\n        let rest = &text[at..];\n        let a = rest.find('a');\n        let b = rest.find('b');\n        at += step(a.min(b));\n    }\n}\n",
        );
        assert!(touches(&followed[0], Some(&[3].into())), "the line that gives the text");
        assert!(!touches(&followed[0], Some(&[4].into())), "the line after it");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("paired-search") && failed.contains("find_any"), "{failed}");
        let allowed = src.replace("    let Some(open)", "    // test-lint: allow paired-search a line has at most 80 characters\n    let Some(open)");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
