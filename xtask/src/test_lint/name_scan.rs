//! The `name-scan-in-loop` rule: a loop that searches a list by name and adds to the same list.
//!
//! `if !sheet.rows.iter().any(|r| r.name == name) { sheet.rows.push(…) }` in a loop over the entries of
//! a file looks at every row added so far for each entry. A file with 100,000 names takes seconds, and
//! twice as many names take four times as long. A `HashSet` of the names, filled before the loop and
//! with each `insert`, finds a name in one step.
//!
//! In code that ships, the rule reads the closure of an `any`, `all`, `find`, `find_map`, `position`
//! or `rposition` on `list.iter()`. It reports one that compares a `name`, `key` or `family`, in a loop
//! that also calls `push`, `push_back`, `insert` or `extend` on that list. It does not report:
//!
//! - a list that each pass of the loop starts afresh;
//! - a list whose length the loop compares with a number or a constant (`list.len() < MAX`);
//! - a search bounded by a constant `take` after only `rev`, `copied`, `cloned`, `enumerate` or
//!   `skip` steps (`list.iter().rev().take(8).any(…)`), when no step after it reads the list again for more
//!   than its length;
//! - a loop over an array, a range or a constant that the code writes out;
//! - a loop that ends when it has added an entry (`list.push(…); break;`).
//!
//! A search in a function that the loop calls is not found. The `repeat-scan-in-loop` rule
//! ([`super::repeat_scan`]) finds a `contains` on a list of names.

use std::collections::BTreeSet;

use super::flow::{Span, arguments, binds, block_expression, plain_let, receiver};
use super::loops::{constant, goes_on, is_word, loops, shipped};
use super::os_paths::is_group;
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, find_all, is_ident, let_binding, matching, name_byte, norm, norm_words, skip_ws,
    statement_end, statement_start, words,
};

pub(super) const SEARCHES: &[&str] = &["any", "all", "find", "find_map", "position", "rposition"];

pub(super) const GROWS: &[&str] = &["push", "push_back", "insert", "extend"];

/// The fields that name an entry.
const NAMES: &[&str] = &["name", "key", "family"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b".iter") {
        return vec![];
    }
    let by_name = |m: &[u8], at: usize, name: &str| {
        let list = searched(m, at).filter(|_| SEARCHES.contains(&name) && compares_name(m, at))?;
        Some(Scan { list, grows: GROWS })
    };
    scans(file, module_cfgs, Rule::NameScanInLoop, "by name ", &by_name)
}

/// A search that reads a list from its start.
pub(super) struct Scan {
    pub(super) list: String,
    /// The methods that add to such a list.
    pub(super) grows: &'static [&'static str],
}

/// Gives the list that a method searches, from the code, the offset of the method and its name.
type FindScan<'a> = &'a dyn Fn(&[u8], usize, &str) -> Option<Scan>;

/// The searches of a list in a loop that adds to it, as `scan` finds them. `how` goes into the note.
pub(super) fn scans(file: &File, module_cfgs: &[String], rule: Rule, how: &str, scan: FindScan) -> Vec<Hit> {
    if !GROWS.iter().any(|g| contains(&file.m, g.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = loops(m);
    let mut hits = vec![];
    for around in &all {
        let (from, to) = around.repeated();
        if around.is_fixed(m) {
            continue;
        }
        let calls = calls_at(m, from, to);
        for (at, name, method) in &calls {
            let Some(Scan { list, grows }) = scan(m, *at, name).filter(|_| *method) else { continue };
            let root = list.split('.').next().unwrap_or_default();
            if around.starts_afresh(m, root, *at) {
                continue;
            }
            let grows = calls.iter().find(|(at, name, method)| {
                *method && grows.contains(&name.as_str()) && text(m, receiver(m, *at)) == list && goes_on(m, statement_end(m, *at), around, &all)
            });
            let Some(&(grows, ..)) = grows.filter(|_| !is_limited(m, &list, (from, to))) else { continue };
            // The outermost loop is first, and one hit is enough for a search.
            let line = file.lines.of(*at);
            if hits.iter().any(|h: &Hit| h.line == line) {
                continue;
            }
            let mut hit = file.hit(*at, rule, "", format!("each pass searches `{list}` {how}and the loop adds to it"));
            hit.gates.extend([file.lines.of(around.start), file.lines.of(grows)]);
            // A changed line can take the limit away: `list.len() < count`.
            hit.gates.extend(find_all(&m[from..to], format!("{list}.len()").as_bytes()).map(|at| file.lines.of(from + at)));
            hits.push(hit);
        }
    }
    hits
}

/// The list that the search at `at` goes through: `sheet.rows` in `sheet.rows.iter().rev().any(…)`.
/// `None` when a constant `take` bounds the search after only the steps listed above.
pub(super) fn searched(m: &[u8], at: usize) -> Option<String> {
    let (from, to) = receiver(m, at);
    // With a space between two words, so that the keywords in a closure can be read.
    let chain = norm_words(&m[from..to]);
    let (head, rest) = chain.split_once('(')?;
    let (list, iter) = head.rsplit_once('.')?;
    let mut steps = rest.strip_prefix(')')?;
    if !matches!(iter, "iter" | "iter_mut") || list.is_empty() || !list.bytes().all(|c| is_ident(c) || c == b'.') {
        return None;
    }
    while let Some((step, _)) = steps.split_once('(') {
        let open = step.len();
        let Some(close) = matching(steps.as_bytes(), open) else { break };
        let count = &steps[open + 1..close];
        // `.take(1).flat_map(|_| list.iter())` goes through the whole list again.
        // `list.len()` takes one step, but a range or a `take` up to it takes one for each entry.
        let reads = |at: usize| {
            let asked = &steps[at + list.len()..];
            let length = (at, at + list.len() + ".len()".len());
            !asked.starts_with(".is_empty()") && (!asked.starts_with(".len()") || counts_turns(steps.as_bytes(), length, &mut BTreeSet::new()))
        };
        let again = || words(steps.as_bytes(), list.as_bytes(), close + 1, steps.len()).into_iter().any(reads);
        let few = constant(count) && count.bytes().all(|c| is_ident(c) || c == b':') && !steps.contains(".chain(") && !again();
        match step {
            ".take" if few => return None,
            ".rev" | ".copied" | ".cloned" | ".enumerate" | ".skip" => steps = &steps[close + 1..],
            _ => break,
        }
    }
    Some(list.to_owned())
}

/// Whether the value `m[at..end]`, in a closure of the chain `m`, tells how often something is done: it is in the end of
/// a range (`0..list.len()`), or in the argument of `take` or `repeat_n`. A `take` of the chain itself only leaves out
/// entries, and the `min` of the value and a constant is a fixed number. A block gives on the value of its last expression,
/// and a local of the block the one of its `let`. An index or a slice (`kept[..n]`) is not followed, and neither is a range
/// that [`only_contains`] holds for. `followed` has the place of each `let` whose local was looked at.
fn counts_turns(m: &[u8], (mut at, mut end): Span, followed: &mut BTreeSet<usize>) -> bool {
    while let Some(open) = enclosing_open(m, at).filter(|&open| matches!(m[open], b'(' | b'{')) {
        if has_fixed_limit(m, open, end) {
            return false;
        }
        let own = |&i: &usize| enclosing_open(m, i) == Some(open);
        let ends = |i: &usize| matches!(m[*i], b',' | b';' | b'|') || m[..=*i].ends_with(b"=>");
        let from = (open + 1..at).rev().find(|i| ends(i) && own(i)).unwrap_or(open);
        let in_closure = m[from] == b'|' || enclosing_open(m, open).is_some();
        let head = &m[..open];
        let word = head.len() - head.iter().rev().take_while(|&&c| is_ident(c)).count();
        let in_range = (from..at).any(|i| m[i..at].starts_with(b"..") && own(&i));
        if in_range && only_contains(m, open, (at, end)) {
            return false;
        }
        if in_closure && (in_range || matches!(&head[word..], b"take" | b"repeat_n")) {
            return true;
        }
        if m[from] == b'|' {
            return false;
        }
        let Some(close) = matching(m, open) else { return false };
        (at, end) = if m[open] == b'(' {
            (open, close + 1)
        } else if let Some(value) = value_of_block(m, (open, close), end) {
            value
        } else {
            return local_counts_turns(m, (open, close), (at, end), followed);
        };
    }
    false
}

/// Whether the code only calls `contains` on the range whose end is the value `m[at..end]`, in the brackets from `open`.
/// That compares a number with both ends and goes through nothing: `(0..n).contains(&i)`, or `r.contains(&i)` after
/// `let r = 0..n;`.
fn only_contains(m: &[u8], mut open: usize, (at, mut end): Span) -> bool {
    let asks = |end: usize| m[end..].starts_with(b".contains(");
    let groups = |open: usize| is_group(m, open) || m[..open].ends_with(b"=>");
    // `match 0..n { r => … }` has another value than the range.
    let is_range = |end: usize, close: usize| !m[end..close].contains(&b'{');
    while let Some(close) = matching(m, open).filter(|_| m[open] == b'(' && groups(open)) {
        if !is_range(end, close) {
            return false;
        }
        end = close + 1;
        if asks(end) {
            return true;
        }
        // The range alone in the group, as in `(&(0..n))` and `let r = (0..n);`.
        let Some(around) = enclosing_open(m, open).filter(|_| matches!(m.get(end), Some(b')' | b';'))) else { return false };
        open = around;
    }
    let block = matching(m, open).filter(|_| m[open] == b'{' && is_range(end, statement_end(m, end))).map(|close| (open, close));
    let uses = block.and_then(|block| Some((block, local_at(m, open, at)?))).map(|(block, local)| (uses_of(m, block, &local, end), local.1.len()));
    uses.is_some_and(|(uses, len)| uses.into_iter().all(|at| asks(at + len)))
}

/// Whether the value that ends at `end`, in the brackets from `open`, goes into a `min` with a constant:
/// `list.len().min(8)` or `8.min(list.len())`.
fn has_fixed_limit(m: &[u8], open: usize, end: usize) -> bool {
    let is_fixed = |code: &[u8]| std::str::from_utf8(code).is_ok_and(constant);
    let limit = end + ".min".len();
    if m[end..].starts_with(b".min(") && matching(m, limit).is_some_and(|close| is_fixed(&m[limit + 1..close])) {
        return true;
    }
    m[..open].strip_suffix(b".min").is_some_and(|other| {
        // `8` of `0..8`, and not the `0` of `window.0`.
        let from = other.len() - other.iter().rev().take_while(|&&c| name_byte(c) || matches!(c, b':' | b'.')).count();
        let name = (from..other.len()).rfind(|&i| other[i..].starts_with(b"..")).map_or(from, |range| range + "..".len());
        is_fixed(&other[name..])
    })
}

/// The whole expression with the block `open..close`, when the code that ends at `end` is in the last expression of the
/// block: the `if` with all its branches, or the block alone. `None` for the body of a loop, which gives no value.
fn value_of_block(m: &[u8], (open, close): Span, end: usize) -> Option<Span> {
    let value = block_expression(m, open).filter(|_| statement_end(m, end) > close)?;
    let is_loop = [&b"for"[..], b"loop", b"while"].iter().any(|word| is_word(m, value.0, word));
    (!is_loop).then_some(value)
}

/// Whether the value `m[at..end]` is the one that a `let` of the block `open..close` gives a local, and [`counts_turns`]
/// holds for a use of that local.
fn local_counts_turns(m: &[u8], block: Span, (at, end): Span, followed: &mut BTreeSet<usize>) -> bool {
    let local = local_at(m, block.0, at).filter(|&(start, _)| followed.insert(start));
    local.is_some_and(|local| uses_of(m, block, &local, end).into_iter().any(|at| counts_turns(m, (at, at + local.1.len()), followed)))
}

/// Where the `let` starts whose statement has the code at `at`, in the block from `open`, and the name of its local.
fn local_at(m: &[u8], open: usize, at: usize) -> Option<(usize, String)> {
    let start = skip_ws(m, statement_start(m, open, at));
    let (name, _) = is_word(m, start, b"let").then(|| plain_let(m, start)).flatten()?;
    Some((start, name))
}

/// Where the block `open..close` uses the local that [`local_at`] gives, whose value has its end at `end`.
fn uses_of(m: &[u8], (open, close): Span, (start, name): &(usize, String), end: usize) -> Vec<usize> {
    // A later `let` of the name has a value of its own, and the name in its pattern is no use of this one.
    let is_use = |&at: &usize| !binds(m, at) && let_binding(&m[open..], name.as_bytes(), at - open) == Some(start - open);
    words(m, name.as_bytes(), statement_end(m, end), close).into_iter().filter(is_use).collect()
}

/// Whether the code in `span` compares the length of `list` with a limit: `list.len() < 64`,
/// `list.len() == SavedView::MAX`, `MAX > list.len()`.
fn is_limited(m: &[u8], list: &str, (from, to): Span) -> bool {
    const COMPARES: [&str; 5] = ["<=", ">=", "==", "<", ">"];
    let code = norm_words(&m[from..to]);
    let outside = |c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == ':');
    let limit = |s: &str| constant(s) && !matches!(s, "0" | "1");
    code.match_indices(&format!("{list}.len()")).any(|(at, len)| {
        let (before, after) = (&code[..at], &code[at + len.len()..]);
        // `out.len()` is not a part of `layout.len()`.
        if before.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '.') {
            return false;
        }
        let right = COMPARES.iter().find_map(|op| after.strip_prefix(op)).and_then(|s| s.split(outside).next());
        let left = COMPARES.iter().find_map(|op| before.strip_suffix(op)).and_then(|s| s.rsplit(outside).next());
        right.is_some_and(limit) || left.is_some_and(limit)
    })
}

/// Whether the closure that the search at `at` gets compares the name of an entry.
pub(super) fn compares_name(m: &[u8], at: usize) -> bool {
    let [(from, to)] = arguments(m, at)[..] else { return false };
    let field = |name: &&str| words(m, name.as_bytes(), from, to).into_iter().any(|at| m[..at].trim_ascii_end().ends_with(b"."));
    let test = norm(&m[from..to]);
    NAMES.iter().any(field) && ["==", "!=", ".eq(", ".eq_ignore_ascii_case("].iter().any(|op| test.contains(op))
}

pub(super) fn text(m: &[u8], (from, to): Span) -> String {
    norm(&m[from..to])
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "name-scan-in-loop").collect()
    }

    fn in_reader(body: &str) -> usize {
        hits_in("crates/x/src/read.rs", &format!("fn read(sheet: &mut Sheet, items: &[Item]) {{\n{body}\n}}\n")).len()
    }

    /// A list that grows by one entry for each new name.
    const PLAIN: &str = "for i in items {\n    if !sheet.rows.iter().any(|r| r.name == i.name) {\n        sheet.rows.push(i.row());\n    }\n}";

    #[test]
    fn a_loop_that_searches_the_list_it_adds_to_is_reported() {
        for body in [
            PLAIN,
            "for i in items {\n    if !sheet.rows.iter().filter(|r| r.shown).take(8).any(|r| r.name == i.name) {\n        sheet.rows.push(i.row());\n    }\n}",
            "for i in items {\n    if !sheet.rows.iter().take(sheet.rows.len() + Row::EXTRA).any(|r| r.name == i.name) {\n        sheet.rows.push(i.row());\n    }\n}",
            "for i in items {\n    if !sheet.rows.iter().take(8).chain(more.iter()).any(|r| r.name == i.name) {\n        sheet.rows.push(i.row());\n    }\n}",
            // The few entries lead back to the whole list.
            "for i in items {\n    if !sheet.rows.iter().take(1).filter(|_| sheet.rows.len() > 1).flat_map(|_| sheet.rows.iter()).any(|r| r.name == i.name) {\n        sheet.rows.push(i.row());\n    }\n}",
            "for i in items {\n    if !sheet.rows.iter().take(1).flat_map(|_| sheet.rows.iter()).any(|r| r.name == i.name) {\n        sheet.rows.push(i.row());\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| 0..out.len()).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| (0..n.min(out.len() - 1)).rev()).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| 0..é8.min(out.len())).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| kept.iter().take(out.len())).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            // The range is walked, also when something else asks what it contains.
            "for i in items {\n    if !out.iter().take(8).filter(|o| (0..out.len()).any(|k| k == o.at)).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| all_of(0..out.len()).contains(&o.at)).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| { let r = 0..out.len(); r.contains(&o.at) && r.rev().any(|k| k == o.at) }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| { let r = match 0..out.len() { all => kept(all) }; r.contains(&o.at) }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| (match 0..out.len() { all => kept(all) }).contains(&o.at)).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            // The closure has a block.
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| { 0..out.len() }).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| 0..{ note(1); out.len() }).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| { let n = if all { out.len() } else { 1 }; 0..n }).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| { let n = out.len(); let n = n + 1; 0..n }).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            // A name compared without its case, and a loop that empties another list.
            "let mut paper: Vec<(i64, Def)> = vec![];\nfor i in items.iter().filter(|i| i.shown) {\n    let Some(name) = i.label() else { continue };\n    if !paper.iter().any(|(_, l)| l.name.eq_ignore_ascii_case(name)) {\n        paper.push((i.at, Def { name: name.to_string() }));\n    }\n}",
            "for (name, size) in std::mem::take(&mut self.waiting) {\n    if !sheet.rows.iter().any(|r| r.name == name) {\n        sheet.rows.push(Row { name, size });\n    }\n}",
            "for Item { name, size } in items {\n    if !out.iter().any(|o| o.name == name) {\n        out.push(Row { name, size });\n    }\n}",
            "while let Some(i) = queue.pop() {\n    match out.iter_mut().find(|o| o.key == i.key) {\n        Some(o) => o.count += 1,\n        None => out.push(i),\n    }\n}",
            "for i in items {\n    let at = out.iter().position(|o| o.family == i.family);\n    if at.is_none() {\n        out.insert(0, i);\n    }\n}",
            "for i in items {\n    if out.iter().all(|o| o.name != i.name) {\n        out.extend(i.parts());\n    }\n}",
            // Each pass borrows the same list.
            "for i in items {\n    let rows = &mut sheet.rows;\n    if !rows.iter().any(|r| r.name == i.name) {\n        rows.push(i.row());\n    }\n}",
            // The inner loop is fixed and the outer one is not.
            "for i in items {\n    for side in [Left, Right] {\n        if !out.iter().any(|o| o.name == i.name) {\n            out.push(i.on(side));\n        }\n    }\n}",
            // The search and the `push` in the condition and the body of a `while`.
            "while out.iter().any(|o| o.name == name) {\n    out.push(next());\n}",
        ] {
            assert_eq!(in_reader(body), 1, "{body}");
        }
    }

    #[test]
    fn a_search_that_stays_short_or_runs_once_is_not_reported() {
        for body in [
            // A set of the names.
            "for i in items {\n    if names.insert(i.name.clone()) {\n        sheet.rows.push(i.row());\n    }\n}",
            "for i in items {\n    if !sheet.rows.iter().any(|r| r.name == i.name) {\n        found.push(i);\n    }\n}",
            "let known = sheet.rows.iter().any(|r| r.name == name);\nfor i in items {\n    sheet.rows.push(i.row());\n}",
            "for i in items {\n    if !out.iter().any(|o| o.at > i.at) {\n        out.push(i);\n    }\n}",
            // Each pass has a list of its own.
            "for i in items {\n    let mut parts = vec![];\n    parts.push(i.part());\n    if parts.iter().any(|p| p.name == i.name) {\n        done(parts);\n    }\n}",
            "for i in items {\n    let rows = &mut i.rows;\n    if !rows.iter().any(|r| r.name == name) {\n        rows.push(row());\n    }\n}",
            "for i in items {\n    if !out.iter().rev().take(8).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).map(|o| (o, out.len())).any(|(o, _)| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).take(out.len()).zip(0..out.len()).any(|(o, _)| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| (0..9).contains(&o.at) && o.at < out.len()).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|_| !out.is_empty()).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| o.at < ats[out.len() - 1]).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            // `contains` compares a number with both ends of the range.
            "for i in items {\n    if !out.iter().take(8).filter(|o| (0..out.len()).contains(&o.at)).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| !(&(0..out.len())).contains(&o.at)).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| match o.at { 0 => false, at => (0..out.len()).contains(&at) }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| { let r = 0..out.len(); r.contains(&o.at) }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| { let n = out.len(); let r = (0..n); r.contains(&o.at) }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            // The length in a block tells nothing about the turns.
            "for i in items {\n    if !out.iter().take(8).filter(|o| { o.at < out.len() }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| { let n = out.len(); o.at < n }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).filter(|o| { for k in 0..9 { note(k, out.len()) } o.shown }).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| { let n = out.len().min(8); 0..n }).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(1).flat_map(|_| { let n = out.len(); let n = n.min(8); 0..n }).any(|j| out[j].name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().take(8).flat_map(|o| layout.iter()).any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            // The list has a limit.
            "for i in items {\n    if out.len() < MAX_ITEMS && !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if out.len() >= Item::MAX {\n        break;\n    }\n    if !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if out.len() == MAX_ITEMS {\n        break;\n    }\n    if !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if MAX_ITEMS > out.len() && !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
            // Both loops end when an entry is added.
            "'files: for f in files {\n    for i in f.items() {\n        if !out.iter().any(|o| o.name == i.name) {\n            out.push(i);\n            break 'files;\n        }\n    }\n}",
            "for side in [Left, Right] {\n    if !out.iter().any(|o| o.name == side.name()) {\n        out.push(side);\n    }\n}",
            "for i in items {\n    if !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n        break;\n    }\n}",
            "loop {\n    let name = next();\n    if !out.iter().any(|o| o.name == name) {\n        out.push(name);\n        return;\n    }\n}",
        ] {
            assert_eq!(in_reader(body), 0, "{body}");
        }
    }

    /// Each local reads the one before it twice, so that following each use again doubles the work at each local.
    #[test]
    fn a_long_chain_of_locals_is_followed_once() {
        let chain: Vec<String> = (1..64).map(|n| format!("let n{n} = n{0} + n{0};", n - 1)).collect();
        for (last, count) in [("o.at < n63", 0), ("(0..n63).contains(&o.at)", 0), ("(0..n63).any(|k| k == o.at)", 1)] {
            let lets = chain.join(" ");
            let body = format!(
                "for i in items {{\n    if !out.iter().take(8).filter(|o| {{ let n0 = out.len(); {lets} {last} }}).any(|o| o.name == i.name) {{\n        \
                 out.push(i);\n    }}\n}}"
            );
            assert_eq!(in_reader(&body), count, "{body}");
        }
    }

    #[test]
    fn a_length_compared_with_a_value_of_the_file_is_no_limit() {
        for test in ["out.len() < items.len()", "out.len() < count", "out.len() > 0", "layout.len() < MAX"] {
            let body = format!("for i in items {{\n    if {test} && !out.iter().any(|o| o.name == i.name) {{\n        out.push(i);\n    }}\n}}");
            assert_eq!(in_reader(&body), 1, "{body}");
        }
        let src = "fn read(items: &[Item], count: usize) {\n    for i in items {\n        if out.len() >= count {\n            break;\n        }\n        if !out.iter().any(|o| o.name == i.name) {\n            out.push(i);\n        }\n    }\n}\n";
        let found = hits_in("crates/x/src/read.rs", src);
        assert!(touches(&found[0], Some(&[3].into())), "the line with the length");
        assert!(!touches(&found[0], Some(&[4].into())), "the line after it");
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = format!("fn read(sheet: &mut Sheet, items: &[Item]) {{\n{PLAIN}\n}}\n");
        for path in ["apps/x/src/main.rs", "crates/x/src/import/build.rs"] {
            assert_eq!(hits_in(path, &src).len(), 1, "{path}");
        }
        for path in ["xtask/src/main.rs", "crates/x/build.rs", "crates/x/examples/bench.rs", "crates/x/src/tests.rs", "crates/x/tests/it/read.rs"] {
            assert!(hits_in(path, &src).is_empty(), "{path}");
        }
        for test in [format!("#[cfg(test)]\nmod tests {{\n{src}}}\n"), format!("#![cfg(test)]\n{src}")] {
            assert!(hits_in("crates/x/src/read.rs", &test).is_empty(), "{test}");
        }
    }

    #[test]
    fn test_code_inside_a_loop_that_ships_is_not_read() {
        for (body, hits) in [
            (
                "for i in items {\n    #[cfg(test)]\n    {\n        if !out.iter().any(|o| o.name == i.name) {\n            out.push(i.clone());\n        }\n    }\n}",
                0,
            ),
            // Only the search, or only the `push`, is test code.
            ("for i in items {\n    #[cfg(test)]\n    assert!(!out.iter().any(|o| o.name == i.name));\n    out.push(i);\n}", 0),
            ("for i in items {\n    if !out.iter().any(|o| o.name == i.name) {\n        #[cfg(all(test, unix))]\n        out.push(i);\n    }\n}", 0),
            ("for i in items {\n    #[cfg(not(test))]\n    if !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}", 1),
            // A limit that only a test build has.
            (
                "for i in items {\n    #[cfg(test)]\n    assert!(out.len() < MAX_ITEMS);\n    if !out.iter().any(|o| o.name == i.name) {\n        out.push(i);\n    }\n}",
                1,
            ),
        ] {
            assert_eq!(in_reader(body), hits, "{body}");
        }
    }

    #[test]
    fn a_module_that_only_test_builds_have_is_not_read() {
        let src = format!("fn read(sheet: &mut Sheet, items: &[Item]) {{\n{PLAIN}\n}}\n");
        let path = "crates/x/src/support.rs";
        // The last one also has a declaration without a `cfg`.
        for (pred, hits) in
            [("test", 0), ("all(test,unix)", 0), ("any(all(test),all(unix,test))", 0), ("not(test)", 1), ("unix", 1), ("any(all(test),all())", 1)]
        {
            let ctx = Ctx { module_cfgs: [(path.to_owned(), vec![pred.to_owned()])].into(), ..Ctx::default() };
            let found = lint_file(path, &src, &ctx).into_iter().filter(|h| h.rule.id() == "name-scan-in-loop").count();
            assert_eq!(found, hits, "{pred}");
        }
    }

    #[test]
    fn the_hit_names_the_list_and_takes_a_reason() {
        let src = format!("fn read(sheet: &mut Sheet, items: &[Item]) {{\n\n{PLAIN}\n}}\n");
        let found = hits_in("crates/x/src/read.rs", &src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(4, "each pass searches `sheet.rows` by name and the loop adds to it")]);
        for line in [3, 4, 5] {
            assert!(touches(&found[0], Some(&[line].into())), "line {line}: the loop, the search or the `push`");
        }
        assert!(!touches(&found[0], Some(&[2].into())), "the line above the loop");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("name-scan-in-loop") && failed.contains("HashSet"), "{failed}");
        let allowed = src.replace("    if !sheet", "    // test-lint: allow name-scan-in-loop a sheet has at most 32 of them\n    if !sheet");
        assert_ne!(src, allowed);
        assert!(hits_in("crates/x/src/read.rs", &allowed).is_empty());
    }
}
