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
//! `filter`. It does not follow a search into a function or a closure that the loop calls.

use std::collections::BTreeSet;

use super::flow::{Span, arguments, receiver};
use super::loops::{Loop, loops, ships};
use super::{
    File, Hit, Rule, calls_at, closure_params_end, contains, enclosing_open, find, is_assignment, is_ident, let_pattern_end, matching, norm,
    norm_words, pattern_names, skip_turbofish, skip_ws, split_args, statement_end, words,
};

const SEARCHES: &[&str] = &["find", "position", "split_once"];

/// The methods that give the characters or the bytes of a text.
const PARTS: &[&str] = &[".chars()", ".char_indices()", ".bytes()", ".as_bytes()", ".iter()"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if file.path.starts_with("xtask/") || !SEARCHES.iter().any(|s| contains(m, s.as_bytes())) {
        return vec![];
    }
    let mut hits: Vec<Hit> = vec![];
    // The innermost loop first: a pair belongs to the loop that runs it most often.
    for around in loops(m).iter().rev() {
        let (from, to) = around.repeated();
        if !ships(file, from) {
            continue;
        }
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
            let Some(cut) = cut_at(m, text, around) else { continue };
            if hits.iter().any(|h| h.line == file.lines.of(*first)) {
                continue;
            }
            let mut hit =
                file.hit(*first, Rule::PairedSearch, "", format!("each pass searches the rest of `{text}` twice and uses the nearer result"));
            hit.last = file.lines.of(*second);
            hit.gates.extend([around.start, order, cut].map(|at| file.lines.of(at)));
            hits.push(hit);
        }
    }
    hits
}

/// The name of the text that the search at `at` goes through.
fn searched(m: &[u8], at: usize) -> Option<String> {
    let (from, to) = receiver(m, at);
    let mut text = norm(&m[from..to]);
    while let Some(whole) = PARTS.iter().find_map(|part| text.strip_suffix(part)) {
        text = whole.to_owned();
    }
    (!text.is_empty() && text.bytes().all(|c| is_ident(c) || c == b'.')).then_some(text)
}

/// Where each pass of the loop cuts the start off `text`: it assigns to it, or binds it to a slice
/// without an end.
fn cut_at(m: &[u8], text: &str, around: &Loop) -> Option<usize> {
    let (from, to) = around.repeated();
    let last = text.rsplit('.').next().unwrap_or(text);
    words(m, last.as_bytes(), from, to).into_iter().find(|&at| {
        let end = at + last.len();
        let path = m[..end].iter().rev().take_while(|&&c| is_ident(c) || c == b'.').count();
        if &m[end - path..end] != text.as_bytes() {
            return false;
        }
        // `let rest = &text[at..];` and `let Some(rest) = text.get(at..) else { … }`.
        if let Some(binding) = words(m, b"let", from, at).pop() {
            let eq = let_pattern_end(m, binding);
            if at < eq {
                let value = norm(&m[eq..statement_end(m, eq).min(to)]);
                return value.split('{').next().is_some_and(|value| value.contains("..]") || value.contains("..)"));
            }
        }
        is_assignment(m, skip_ws(m, end))
    })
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
        ] {
            assert_eq!(in_reader(body), 1, "{body}");
        }
    }

    #[test]
    fn searches_that_end_near_or_are_both_used_are_not_reported() {
        for body in [
            // One search for whichever comes first.
            "loop {\n    let Some(at) = s.find(['{', ';']) else { break };\n    s = &s[at + 1..];\n}",
            // The second search goes only up to the first.
            "loop {\n    let Some(open) = s.find('{') else { break };\n    if let Some(semi) = s[..open].find(';') {\n        s = &s[semi + 1..];\n        continue;\n    }\n    s = &s[open..];\n}",
            // Both are used, whichever comes first.
            "loop {\n    let Some(open) = s.find('{') else { break };\n    let Some(close) = s.find('}') else { break };\n    block(open, close);\n    s = &s[close + 1..];\n}",
            // Each pass has a text of its own, which it does not cut from a longer one.
            "for line in s.lines() {\n    let a = line.find('a').unwrap_or(0);\n    let b = line.find('b').unwrap_or(0);\n    keep(a.min(b));\n}",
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
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("paired-search") && failed.contains("find_any"), "{failed}");
        let allowed = src.replace("    let Some(open)", "    // test-lint: allow paired-search a line has at most 80 characters\n    let Some(open)");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
