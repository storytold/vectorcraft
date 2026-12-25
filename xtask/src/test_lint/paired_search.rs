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
//! - a search or a cut in a function or a closure that the loop calls.

use std::collections::BTreeSet;

use super::flow::{Span, arguments, receiver};
use super::loops::{Loop, loops, shipped};
use super::{
    File, Hit, Rule, arm_binding, calls_at, closure_params_end, contains, enclosing_open, find, inner_binding, is_assignment, is_ident, let_binding,
    let_pattern_end, matching, norm, norm_words, pattern_binds, pattern_names, skip_turbofish, skip_ws, split_args, statement_end, words,
};

const SEARCHES: &[&str] = &["find", "position", "split_once"];

/// The methods that give the characters or the bytes of a text.
const PARTS: &[&str] = &[".chars()", ".char_indices()", ".bytes()", ".as_bytes()", ".iter()"];

/// The methods that give a text without the space around it.
const TRIMS: &[&str] = &[".trim()", ".trim_start()", ".trim_end()"];

/// The methods that take one item of a list or of an iterator.
const ITEMS: &[&str] = &["next", "next_back", "nth", "pop", "pop_front", "pop_back"];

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
        let value = if let Some(binding) = binding {
            let_value(m, binding, to).filter(|&value| !rests(m, value).is_empty())?
        } else {
            let eq = skip_ws(m, end);
            if !is_assignment(m, eq) {
                return None;
            }
            let block = enclosing_open(m, eq).and_then(|open| matching(m, open)).unwrap_or(to);
            let value = (eq + 1, statement_end(m, eq).min(block).min(to));
            // `s = s.trim();` is the same text.
            if without(norm(&m[value.0..value.1]), TRIMS) == text {
                return None;
            }
            value
        };
        let mut pass = Pass { m, around, text, read: vec![] };
        (!pass.gives_own(value, STEPS)).then_some((at, pass.read))
    })
}

/// One pass of a loop.
struct Pass<'a> {
    m: &'a [u8],
    around: &'a Loop,
    /// The text that the pass searches.
    text: &'a str,
    /// The values of the `let`s and the `match`es that were followed.
    read: Vec<usize>,
}

/// What an expression starts from.
enum Root {
    /// A literal, a macro, a closure or nothing.
    Fresh,
    Name(Span),
    /// The function whose name starts here.
    Call(usize),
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
    Value(Span),
}

impl Pass<'_> {
    /// Whether the expression in `span` gives a text that only this pass has, such as `&line[1..]` in
    /// `for line in text.lines()`, and not a part of a text from before the pass.
    fn gives_own(&mut self, span: Span, steps: usize) -> bool {
        let m = self.m;
        let sliced = rests(m, span);
        if !sliced.is_empty() {
            return sliced.into_iter().all(|text| self.gives_own(text, steps));
        }
        match root(m, span) {
            Root::Fresh => true,
            Root::Other => false,
            Root::Name((at, to)) => self.takes_item((at, span.1), steps) || self.is_own(&m[at..to], at, steps),
            Root::Call(at) => self.takes_item((at, span.1), steps) || arguments(m, at).into_iter().all(|argument| self.gives_own(argument, steps)),
        }
    }

    /// Whether each pass has a text `name` of its own at `at`.
    fn is_own(&mut self, name: &[u8], at: usize, steps: usize) -> bool {
        match self.source(name, at) {
            Source::Outside => false,
            Source::Pattern => true,
            Source::Value(value) => {
                self.read.push(value.0);
                steps.checked_sub(1).is_none_or(|steps| self.gives_own(value, steps))
            }
        }
    }

    /// Whether the expression in `span` starts from the text that the pass searches: `parts.next()`
    /// after `let mut parts = s.split(',');`.
    fn from_text(&self, span: Span, steps: usize) -> bool {
        let m = self.m;
        match root(m, span) {
            Root::Fresh | Root::Other => false,
            Root::Name((at, to)) => {
                let path = at + m[at..span.1].iter().take_while(|&&c| is_ident(c) || c == b'.').count();
                if m[at..path].strip_prefix(self.text.as_bytes()).is_some_and(|after| after.first().is_none_or(|&c| c == b'.')) {
                    return true;
                }
                match (self.source(&m[at..to], at), steps.checked_sub(1)) {
                    (Source::Value(value), Some(steps)) => self.from_text(value, steps),
                    _ => false,
                }
            }
            Root::Call(at) => arguments(m, at).into_iter().any(|argument| self.from_text(argument, steps)),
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
        item && !self.from_text((from, to), steps)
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

    /// Where `name` at `at` gets its value.
    fn source(&self, name: &[u8], at: usize) -> Source {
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
            Some((Some(binding), _, inner)) if inner < Some(binding) => let_value(m, body + binding, around.close),
            // `match s.split_once('=') { Some((name, after)) => …`.
            Some((_, Some(arm), inner)) if inner == Some(arm) => scrutinee(m, body + arm),
            // A `for` or a closure in the pass binds it.
            Some((_, _, Some(_))) => None,
            _ => match in_head {
                Some(binding) => let_value(m, binding, around.close),
                None if at < body => return Source::Outside,
                None => None,
            },
        };
        value.map_or(Source::Pattern, Source::Value)
    }
}

/// The value of the `let` at `binding`, up to a block or an `&&` after it, or `to`.
fn let_value(m: &[u8], binding: usize, to: usize) -> Option<Span> {
    let eq = let_pattern_end(m, binding);
    let end = statement_end(m, eq).min(to);
    let value = m.get(eq..end)?.strip_prefix(b"=")?;
    let block = value.iter().position(|&c| c == b'{');
    let and = value.windows(2).position(|two| two == b"&&");
    Some((eq + 1, block.into_iter().chain(and).min().map_or(end, |stop| eq + 1 + stop)))
}

/// What the `match` whose arm has its guard or its `=>` at `arm` looks at.
fn scrutinee(m: &[u8], arm: usize) -> Option<Span> {
    let open = enclosing_open(m, arm)?;
    let keyword = words(m, b"match", 0, open).pop()?;
    Some((keyword + "match".len(), open))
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

/// What the expression in `span` starts from: the name `text` in `&text.lines()`,
/// `match text.find('a')` and `if let Some(at) = text.find('a')`.
fn root(m: &[u8], (from, to): Span) -> Root {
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
        if matches!(m[at], b'&' | b'*' | b'(') {
            at += 1;
            continue;
        }
        let end = at + m[at..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        let next = skip_turbofish(m, skip_ws(m, end));
        match &m[at..end] {
            b"mut" | b"match" => at = end,
            b"if" if m[next..].starts_with(b"let ") => at = let_pattern_end(m, next) + 1,
            b"if" | b"unsafe" | b"loop" => return Root::Other,
            b"" => return Root::Fresh,
            name if name[0].is_ascii_digit() || (m.get(next) == Some(&b'!') && m.get(next + 1) != Some(&b'=')) => return Root::Fresh,
            _ if m.get(next) == Some(&b'(') => {
                // `arguments` reads the last part of `parse::rest(…)`.
                let last = m[at..end].iter().rev().take_while(|&&c| is_ident(c)).count();
                return Root::Call(end - last);
            }
            _ => return Root::Name((at, end)),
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
