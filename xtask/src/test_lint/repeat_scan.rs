//! The `repeat-scan-in-loop` rule: a loop that searches the list it builds for an equal entry.
//!
//! `if !kept.contains(&id) { kept.push(id); }` in a loop looks at every entry kept so far for each
//! item. For 100,000 objects that is 5 billion entries, and twice as many objects take four times as
//! long. A `HashSet` next to the list tells in one step whether an entry is new.
//!
//! In code that ships, the rule reports a loop that adds to `list` with `push`, `push_back`, `insert` or
//! `extend` when one of these says whether an item is new:
//!
//! - `!list.contains(&item)`, for a list that the loop adds to with `push` or `push_back`;
//! - `!list.iter().any(…)` with a closure that uses `==` and no `!=`, or `list.iter().all(…)` with one
//!   that uses `!=` and no `==`;
//! - `if list.contains(&item) { continue; }`, and the same with `any`.
//!
//! It leaves out the lists and loops that `name-scan-in-loop` leaves out ([`super::name_scan`]), the
//! searches by name that rule reports, a closure that also compares with `<` or `>`, which a set cannot
//! answer, and the lists of messages (`warnings`, `skipped_notes`), which hold each text once. A search
//! in a function that the loop calls, one in the head of a `for` or the closure of a `for_each`, and a
//! search with `find` or `position` are not found, and neither is a search in a closure
//! that has a name and that a walk calls.

use super::flow::{Span, arguments, receiver};
use super::loops::{checked_open, is_word};
use super::name_scan::{GROWS, Scan, compares_name, scans, searched, text};
use super::os_paths::is_group;
use super::thread_spawn::ends_with_word;
use super::{
    File, Hit, Rule, closure_body_start, closure_params_end, enclosing_open, is_assignment, is_ident, matching, name_at, skip_turbofish, skip_ws,
    statement_start, words,
};

/// The ends of the names of lists of messages.
const MESSAGES: [&str; 2] = ["warnings", "notes"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let scan = |m: &[u8], at: usize, name: &str| {
        let (list, grows) = match name {
            // `insert` and `extend` are also methods of a set.
            "contains" => (text(m, receiver(m, at)), &["push", "push_back"][..]),
            "any" | "all" if compares_equal(m, at, name) && !compares_name(m, at) => (searched(m, at)?, GROWS),
            _ => return None,
        };
        let plain = !list.is_empty() && list.bytes().all(|c| is_ident(c) || c == b'.');
        let scan = Scan { list, grows };
        (plain && !MESSAGES.iter().any(|end| scan.list.ends_with(end)) && skips_repeats(m, at, name, &scan)).then_some(scan)
    };
    scans(file, module_cfgs, Rule::RepeatScanInLoop, "for an equal entry ", &scan)
}

/// Whether the search `name` at `at` keeps an item that the list has out of it: a new item goes on to
/// the code that adds it, or a known one ends the pass.
fn skips_repeats(m: &[u8], at: usize, name: &str, scan: &Scan) -> bool {
    let (from, to) = receiver(m, at);
    let Some((negated, loose)) = is_negated(m, from, at + name.len()) else { return false };
    let new = negated != (name == "all");
    let Some(ends) = ending_block(m, from, to) else { return new && !loose };
    // `if !ids.contains(&id) { continue; }` keeps the known ones, and a block that adds the item itself
    // can end with a `continue` too.
    let block = text(m, ends);
    let adds = scan.grows.iter().any(|grow| block.contains(&format!("{}.{grow}(", scan.list)));
    if adds { new && !loose } else { !new }
}

/// Whether the condition around the search from `from`, whose name ends at `end`, asks for the opposite of the search:
/// `!list.contains(&item)`, `!(list.contains(&item) || full)` or `list.contains(&item) == false`. `None` when it compares
/// the search with something else than `true` or `false`. The second value tells whether the condition can also hold
/// whatever the search finds, as `!(list.contains(&item) && full)` does. An `&&` that is negated twice still needs both.
pub(super) fn is_negated(m: &[u8], mut from: usize, end: usize) -> Option<(bool, bool)> {
    let mut last = matching(m, skip_turbofish(m, skip_ws(m, end)))?;
    let mut negated = false;
    // Whether the search is negated as an operand of each `&&` around it.
    let mut ands = vec![];
    // The part of the group from `from` that has the search.
    let mut inner = from;
    loop {
        if inner > from && is_in_and(m, (from, last), inner) {
            ands.push(negated);
        }
        let mut head = m[..from].trim_ascii_end();
        while let Some(before) = head.strip_suffix(b"!") {
            negated = !negated;
            head = before.trim_ascii_end();
        }
        let next = skip_ws(m, last + 1);
        if m[next..].starts_with(b"==") || m[next..].starts_with(b"!=") {
            negated ^= bool_after(m, next + 2).filter(|_| starts_operand(head))? != (m[next] == b'=');
        } else if head.ends_with(b"==") || head.ends_with(b"!=") {
            negated ^= bool_before(&head[..head.len() - 2]).filter(|_| ends_operand(m, next))? != head.ends_with(b"==");
        }
        let Some(group) = enclosing_open(m, from).filter(|&open| is_group(m, open)) else {
            return Some((negated, ands.into_iter().any(|inside| inside != negated)));
        };
        (inner, from, last) = (from, group, matching(m, group)?);
    }
}

/// The value of the operand from `at`, when all of it is `true` or `false`, also after a `!`.
fn bool_after(m: &[u8], at: usize) -> Option<bool> {
    let (mut at, mut kept) = (skip_ws(m, at), true);
    while m.get(at) == Some(&b'!') {
        (at, kept) = (skip_ws(m, at + 1), !kept);
    }
    let (start, end) = name_at(m, at);
    bool_literal(&m[start..end]).filter(|_| ends_operand(m, end)).map(|value| value == kept)
}

/// The value of the operand that `head` ends with, when all of it is `true` or `false`, also after a `!`.
fn bool_before(head: &[u8]) -> Option<bool> {
    let head = head.trim_ascii_end();
    let (head, word) = head.split_at(head.iter().rposition(|&c| !is_ident(c)).map_or(0, |i| i + 1));
    let (mut head, mut kept) = (head.trim_ascii_end(), true);
    while let Some(before) = head.strip_suffix(b"!") {
        (head, kept) = (before.trim_ascii_end(), !kept);
    }
    bool_literal(word).filter(|_| starts_operand(head)).map(|value| value == kept)
}

fn bool_literal(word: &[u8]) -> Option<bool> {
    match word {
        b"true" => Some(true),
        b"false" => Some(false),
        _ => None,
    }
}

/// Whether an operand of a comparison can end before `at`: a method call or an operator that binds tighter goes on with it.
fn ends_operand(m: &[u8], at: usize) -> bool {
    let rest = &m[skip_ws(m, at)..];
    matches!(rest.first(), None | Some(b')' | b']' | b'}' | b'{' | b',' | b';'))
        || [&b"&&"[..], b"||", b"=>"].iter().any(|next| rest.starts_with(next))
}

/// Whether an operand of a comparison can start after `head`: at the start of an expression or after an operator that
/// binds looser, and not after one that binds tighter, as in `a | false == b`.
fn starts_operand(head: &[u8]) -> bool {
    let head = head.trim_ascii_end();
    let after_keyword = || ["break", "else", "if", "in", "match", "return", "while"].iter().any(|word| ends_with_word(head, word));
    match head.last() {
        None | Some(b'(' | b'[' | b'{' | b'}' | b',' | b';') => true,
        Some(b'=') => is_assignment(head, head.len() - 1),
        Some(b'|') => head.ends_with(b"||") || ends_closure_params(head),
        _ => head.ends_with(b"&&") || head.ends_with(b"=>") || after_keyword(),
    }
}

/// Whether the `|` that `head` ends with closes the params of a closure: `|item|`.
fn ends_closure_params(head: &[u8]) -> bool {
    let last = head.len() - 1;
    let Some(pipe) = head[..last].iter().rposition(|&c| c == b'|') else { return false };
    let before = head[..pipe].trim_ascii_end();
    let is_value = before.last().is_some_and(|&c| is_ident(c) || matches!(c, b')' | b']')) && !ends_with_word(before, "move");
    !is_value && closure_params_end(head, pipe, head.len()) == Some(last)
}

/// Whether the part at `inner` of the group `m[open..close]` is an operand of an `&&`. An `||` ends the operands of one.
fn is_in_and(m: &[u8], (open, close): Span, inner: usize) -> bool {
    let of_group = |at: &usize, operator: &[u8]| m[*at..].starts_with(operator) && enclosing_open(m, *at) == Some(open);
    let from = (open..inner).rfind(|at| of_group(at, b"||")).unwrap_or(open);
    let to = (inner..close).find(|at| of_group(at, b"||")).unwrap_or(close);
    (from..to).any(|at| of_group(&at, b"&&"))
}

/// The block of the `if` whose condition has the search in `from..to`, when it ends with `continue`.
fn ending_block(m: &[u8], from: usize, to: usize) -> Option<Span> {
    let mut around = enclosing_open(m, from);
    let mut open = to;
    while let Some(group) = around.filter(|&at| is_group(m, at)) {
        open = matching(m, group)? + 1;
        around = enclosing_open(m, group);
    }
    loop {
        match m.get(open)? {
            b'{' => break,
            b'(' | b'[' => open = matching(m, open)? + 1,
            // A statement or argument list ends before the block.
            b';' | b'}' | b')' | b']' => return None,
            _ => open += 1,
        }
    }
    words(m, b"if", around.unwrap_or(0), from).into_iter().rfind(|at| checked_open(m, at + "if".len()) == Some(open))?;
    let close = matching(m, open)?;
    let body = m[..close].trim_ascii_end();
    let last = statement_start(m, open + 1, body.strip_suffix(b";").unwrap_or(body).len());
    is_word(m, skip_ws(m, last), b"continue").then_some((open, close))
}

/// Whether `any` gets a closure with equality tests, or `all` one with inequality tests, without
/// mixing the two or using ordering comparisons.
fn compares_equal(m: &[u8], at: usize, name: &str) -> bool {
    let [(from, to)] = arguments(m, at)[..] else { return false };
    let from = skip_ws(m, from);
    let pipe = if is_word(m, from, b"move") { skip_ws(m, from + "move".len()) } else { from };
    let Some(end) = closure_params_end(m, pipe, to).filter(|_| m.get(pipe) == Some(&b'|')) else { return false };
    let body = closure_body_start(m, end, to).min(to);
    let test = text(m, (body, to)).replace("=>", " ").replace("->", " ").replace("::<", " ");
    let (uses, avoids) = if name == "all" { ("!=", "==") } else { ("==", "!=") };
    test.contains(uses) && !test.contains(avoids) && !test.contains(['<', '>']) && !test.contains(".abs()")
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/x/src/pick.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "repeat-scan-in-loop").collect()
    }

    fn lines_of(body: &str) -> Vec<usize> {
        hits_in(FILE, &format!("fn pick(items: &[Item]) {{\n{body}\n}}\n")).iter().map(|h| h.line).collect()
    }

    /// A list that takes each id once.
    const PLAIN: &str = "for i in items {\n    if !ids.contains(&i.id) {\n        ids.push(i.id);\n    }\n}";

    #[test]
    fn a_loop_that_searches_for_repeats_is_reported() {
        for (body, line) in [
            (PLAIN, 3),
            // The entries hold more than the value they are compared by.
            ("for i in items {\n    if i.shown && !out.iter().any(|(id, _)| *id == i.id) {\n        out.push((i.id, i.paint()));\n    }\n}", 3),
            ("for i in items {\n    if out.iter().all(|o| o.id != i.id) {\n        out.insert(0, i);\n    }\n}", 3),
            // A known item ends the pass.
            ("for i in items {\n    if out.iter().any(|o| o.id == i.id) {\n        skipped += 1;\n        continue;\n    }\n    out.push(i);\n}", 3),
            ("for i in items {\n    if i.hidden || self.ids.contains(&i.id) {\n        continue\n    }\n    self.ids.push(i.id);\n}", 3),
            ("for i in items {\n    if (i.hidden || ids.contains(&i.id)) && !force {\n        continue;\n    }\n    ids.push(i.id);\n}", 3),
            // Parentheses after the `!` and in front of it.
            ("for i in items {\n    if !(ids.contains(&i.id)) {\n        ids.push(i.id);\n    }\n}", 3),
            ("for i in items {\n    if (!ids.contains(&i.id)) {\n        ids.push(i.id);\n    }\n}", 3),
            ("for i in items {\n    if !(i.hidden || (ids.contains(&i.id))) {\n        ids.push(i.id);\n    }\n}", 3),
            ("for i in items {\n    if !(!ids.contains(&i.id)) {\n        continue;\n    }\n    ids.push(i.id);\n}", 3),
            // The braces of a pattern in the condition.
            ("for i in items {\n    if let Item::Path { id, .. } = i && ids.contains(id) {\n        continue;\n    }\n    ids.push(i.id());\n}", 3),
            // A new item is added and ends the pass.
            ("for i in items {\n    if !ids.contains(&i.id) {\n        ids.push(i.id);\n        continue;\n    }\n    repeats += 1;\n}", 3),
            // The search is in a closure of the pass.
            ("for i in items {\n    let Some(id) = i.owner().filter(|id| !seen.contains(id)) else { continue };\n    seen.push(id);\n}", 3),
            ("for i in items {\n    i.walk(&mut |c| {\n        if !ids.contains(&c.id) {\n            ids.push(c.id);\n        }\n    });\n}", 4),
            ("for i in items {\n    if let Some(id) = i.owner()\n        && !queue.contains(&id)\n    {\n        queue.push_back(id);\n    }\n}", 4),
        ] {
            assert_eq!(lines_of(body), [line], "{body}");
        }
    }

    #[test]
    fn other_searches_are_not_reported() {
        for body in [
            // A set tells whether the item is new.
            "for i in items {\n    if seen.insert(i.id) {\n        ids.push(i.id);\n    }\n}",
            "for i in items {\n    if !seen.contains(&i.id) {\n        seen.insert(i.id);\n    }\n}",
            // The list does not grow, or grows once.
            "for i in items {\n    if !ids.contains(&i.id) {\n        others.push(i.id);\n    }\n}",
            "for i in items {\n    if !ids.contains(&i.id) {\n        ids.push(i.id);\n        break;\n    }\n}",
            "if !ids.contains(&id) {\n    ids.push(id);\n}",
            // The list stays short.
            "for i in items {\n    if ids.len() < MAX_IDS && !ids.contains(&i.id) {\n        ids.push(i.id);\n    }\n}",
            "for i in items {\n    if !ids.iter().take(1).any(|id| *id == i.id) {\n        ids.push(i.id);\n    }\n}",
            "for i in items {\n    if !read.warnings.contains(&i.note) {\n        read.warnings.push(i.note);\n    }\n}",
            "for i in items {\n    if !skipped_notes.iter().any(|n| *n == i.note) {\n        skipped_notes.push(i.note);\n    }\n}",
            // The test is not one that a set answers.
            "for i in items {\n    if !out.iter().any(|o| o.id == i.id && o.page != i.page) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().any(|o| o.page == i.page && o.at < i.at) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !out.iter().any(|o| overlaps(o, i)) {\n        out.push(i);\n    }\n}",
            // The search does not leave the item out.
            "for i in items {\n    let known = ids.contains(&i.id);\n    ids.push(i.id);\n}",
            "for i in items {\n    if ids.contains(&i.id) {\n        repeats += 1;\n    }\n    ids.push(i.id);\n}",
            "for i in items {\n    if ids.contains(&i.id) {\n        continue_editing();\n    }\n    ids.push(i.id);\n}",
            "for i in items {\n    if check((i.hidden || ids.contains(&i.id))) && !force {\n        continue;\n    }\n    ids.push(i.id);\n}",
            "for i in items {\n    if check(|| (i.hidden || ids.contains(&i.id))) && !force {\n        continue;\n    }\n    ids.push(i.id);\n}",
            "for i in items {\n    if out.iter().all(|o| o.id == i.id) {\n        out.push(i);\n    }\n}",
            "for i in items {\n    if !(!ids.contains(&i.id)) {\n        repeats += 1;\n    }\n    ids.push(i.id);\n}",
            // Only a known item is added.
            "for i in items {\n    if !(ids.contains(&i.id)) {\n        continue;\n    }\n    ids.push(i.id);\n}",
            "for i in items {\n    if !ids.contains(&i.id) {\n        continue;\n    }\n    ids.push(i.id);\n}",
        ] {
            assert_eq!(lines_of(body), Vec::<usize>::new(), "{body}");
        }
    }

    /// The closure after a `take` of a few entries goes through the whole list again.
    #[test]
    fn a_range_up_to_the_length_of_the_list_is_a_search_of_all_of_it() {
        for (turns, count) in [
            ("0..ids.len()", 1),
            ("0..ids.len().min(n)", 1),
            ("0..n.min(ids.len())", 1),
            ("0..window.0.min(ids.len())", 1),
            ("0..sizes[0].min(ids.len())", 1),
            // The list does not change how many there can be.
            ("0..8", 0),
            ("0..ids.len().min(8)", 0),
            ("0..(ids.len() - 1).min(Id::MAX)", 0),
            ("0..Id::MAX.min(ids.len())", 0),
        ] {
            let condition = format!("!ids.iter().take(1).flat_map(|_| {turns}).any(|j| kept[j] == i.id)");
            assert_eq!(lines_of(&PLAIN.replace("!ids.contains(&i.id)", &condition)).len(), count, "{turns}");
        }
    }

    #[test]
    fn a_comparison_with_true_or_false_keeps_or_turns_the_answer() {
        for (condition, count) in [
            ("ids.contains(&i.id) == false", 1),
            ("ids.contains(&i.id) != true", 1),
            ("false == ids.contains(&i.id)", 1),
            ("!(ids.contains(&i.id) == true)", 1),
            ("(i.hidden || ids.contains(&i.id)) == false", 1),
            ("!ids.contains(&i.id) != false", 1),
            // These add an item that the list has.
            ("!(ids.contains(&i.id) == false)", 0),
            ("!(false == ids.contains(&i.id))", 0),
            ("!ids.contains(&i.id) == false", 0),
            ("ids.contains(&i.id) == true", 0),
            // They add an item that the list has when the other value is false.
            ("(ids.contains(&i.id) && i.shown) == false", 0),
            ("!(ids.contains(&i.id) && i.shown)", 0),
            ("!(force || i.shown && ids.contains(&i.id))", 0),
            ("!(ids.contains(&i.id) || i.hidden(a && b))", 1),
            ("!(force && full || ids.contains(&i.id))", 1),
            ("!(ids.contains(&i.id) || force && full)", 1),
            // The `&&` is negated twice, and then once more.
            ("!(!(!ids.contains(&i.id) && i.shown))", 1),
            ("!(!(!(ids.contains(&i.id) && i.shown)))", 0),
            // The answer depends on another value.
            ("!(ids.contains(&i.id) == keep)", 0),
            ("keep != ids.contains(&i.id)", 0),
            // A `!` before the other value turns it.
            ("!false == ids.contains(&i.id)", 0),
            ("!true == ids.contains(&i.id)", 1),
            ("!!false == ids.contains(&i.id)", 1),
            ("ids.contains(&i.id) == !false", 0),
            ("ids.contains(&i.id) == ! true", 1),
            ("i.shown && false == ids.contains(&i.id)", 1),
            ("ids.contains(&i.id) == false && i.shown", 1),
            // The word is only a part of the operand, or the search is.
            ("ids.contains(&i.id) == false.then_some(()).is_none()", 0),
            ("ids.contains(&i.id) == false | i.hidden", 0),
            ("i.hidden | false == ids.contains(&i.id)", 0),
            ("i.hidden | i.shown | false == ids.contains(&i.id)", 0),
            ("false == ids.contains(&i.id).not()", 0),
            ("i.hidden ^ ids.contains(&i.id) == false", 0),
        ] {
            let body = PLAIN.replace("!ids.contains(&i.id)", condition);
            assert_eq!(lines_of(&body).len(), count, "{condition}");
        }
        let skipped = "for i in items {\n    if ids.contains(&i.id) == true {\n        continue;\n    }\n    ids.push(i.id);\n}";
        assert_eq!(lines_of(skipped), [3]);
        assert_eq!(lines_of(&skipped.replace("true", "false")), Vec::<usize>::new());
    }

    #[test]
    fn a_search_by_name_is_a_hit_of_one_rule() {
        let src = "fn pick(items: &[Item]) {\n    for i in items {\n        if !out.iter().any(|o| o.name == i.name) {\n            out.push(i);\n        }\n    }\n}\n";
        let rules: Vec<&str> = lint_file(FILE, src, &Ctx::default()).iter().map(|h| h.rule.id()).collect();
        assert_eq!(rules, ["name-scan-in-loop"]);
    }

    #[test]
    fn only_code_that_ships_is_read() {
        let src = format!("fn pick(items: &[Item]) {{\n{PLAIN}\n}}\n");
        for (path, hits) in [(FILE, 1), ("crates/x/src/tests.rs", 0), ("xtask/src/main.rs", 0)] {
            assert_eq!(hits_in(path, &src).len(), hits, "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_names_the_list_and_takes_a_reason() {
        let src = format!("fn pick(items: &[Item]) {{\n\n{PLAIN}\n}}\n");
        let found = hits_in(FILE, &src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(4, "each pass searches `ids` for an equal entry and the loop adds to it")]);
        for (line, touched) in [(2, false), (3, true), (4, true), (5, true)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("repeat-scan-in-loop") && failed.contains("HashSet"), "{failed}");
        let allowed = src.replace("    if !ids", "    // test-lint: allow repeat-scan-in-loop a page has at most 8 of them\n    if !ids");
        assert_ne!(src, allowed);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
