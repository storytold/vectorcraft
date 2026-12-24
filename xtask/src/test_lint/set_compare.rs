//! The `set-compare` rule: a list compared as a set, which hides an item that is there twice.
//!
//! `assert_eq!(names.iter().collect::<HashSet<_>>(), want.iter().collect())` passes when the code
//! under test gives a name twice. A sorted `Vec` on both sides fails, and so does an assertion of
//! the list's length next to the comparison of the sets.
//!
//! The rule reads `assert_eq!` calls in which one operand ends by collecting into a set
//! (`.collect::<BTreeSet<_>>()`) and the other is written as a collection for the comparison
//! (`.collect()`, `.into()`, `BTreeSet::from(…)`, or a local that starts as one).
//!
//! These are not reported:
//!
//! - A list whose length or count the test also asserts, and the length of a set
//!   (`….collect::<HashSet<_>>().len()`), which is how a test counts distinct items. The assertion
//!   has to state the number (`got.len() % 2`, `got.len() as u8` and a comparison of the length with
//!   itself do not) of the same local, which nothing changes between the two reads, not even an
//!   operand of either assertion. One that runs only when the number is right
//!   (`if got.len() == 2 { assert_eq!(got.len(), 2); }`) does not count.
//! - Items that cannot repeat: map keys, a numbered list, a result of set operations and a local
//!   that is a set. One such list is enough, on either side: the source does not show which operand
//!   the code under test gave.
//! - A comparison with a value the test does not build, such as the set the code under test returns.
//! - A set collected into a local before the assertion: some lists repeat items by design (the
//!   colors of a mesh's vertices), and the local states that the set is meant.

use super::{
    File, Hit, MacroCall, Rule, TestFn, enclosing_open, integer_literal, is_assert_macro, is_assignment, is_ident, let_binding, let_pattern_end,
    macro_calls, matching, norm, runs_with_assertion_within, shadow_binding, skip_turbofish, skip_ws, split_args, statement_end, statement_start,
    top_level_at, words,
};

type Span = (usize, usize);

/// Steps of an iterator chain whose items are all different.
const DISTINCT: &[&str] =
    &[".keys()", ".into_keys()", ".enumerate()", ".union(", ".intersection(", ".difference(", ".symmetric_difference(", "Set<", "Set::"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.exec;
    let mut hits = vec![];
    for t in &file.tests {
        let asserts: Vec<_> = macro_calls(m, t.open, t.close).into_iter().filter(|c| is_assert_macro(&c.name)).collect();
        // Each assertion with the values it states, and what it compares them with.
        let checks: Vec<(&MacroCall, Vec<Stated>)> = asserts.iter().map(|a| (a, stated(m, a))).collect();
        for a in asserts.iter().filter(|a| a.name.ends_with("assert_eq")) {
            let [left, right, ..] = a.args[..] else { continue };
            let found = [(left, right), (right, left)].into_iter().any(|(set, other)| {
                let Some(list) = collected_list(&norm(&m[set.0..set.1])) else { return false };
                let Some(other) = built(m, t, other, a.at) else { return false };
                // Either operand can be the one under test.
                let sees = |list: &str| {
                    distinct(m, t, list, a.at)
                        || checks.iter().any(|(check, values)| {
                            counts(values, list, &|read, (count, against)| {
                                !restates(file, t, list, against, (check, a)) && same_state(file, t, read, (check, count), (a, list))
                            })
                        })
                };
                !sees(&list) && !collected(&other).is_some_and(sees)
            });
            if found {
                let mut hit = file.hit(a.at, Rule::SetCompare, &t.name, "compares lists as sets, so an item that is there twice passes".into());
                hit.last = file.lines.of(right.1);
                hits.push(hit);
            }
        }
    }
    hits
}

/// The iterator chain (without whitespace) that `operand` collects into a set as its last step.
fn collected_list(operand: &str) -> Option<String> {
    const COLLECT: &str = ".collect::<";
    let operand = operand.trim_start_matches(['&', '*']);
    let at = *top_level_at(operand, COLLECT).last()?;
    let kind = operand[at + COLLECT.len()..].strip_suffix(">()")?;
    let (name, _) = kind.split_once('<')?;
    // The turbofish is the last thing in the operand, not the start of a longer chain.
    let balanced = kind.bytes().try_fold(0usize, |depth, c| match c {
        b'<' => Some(depth + 1),
        b'>' => depth.checked_sub(1),
        _ => Some(depth),
    });
    (name.ends_with("Set") && balanced == Some(0)).then(|| operand[..at].to_owned())
}

/// The list an iterator chain reads: what comes before its first `.iter()` or `.into_iter()`.
fn head(chain: &str) -> &str {
    let at = [".iter()", ".into_iter()"].iter().filter_map(|step| top_level_at(chain, step).first().copied()).min();
    chain[..at.unwrap_or(chain.len())].trim_start_matches(['&', '*'])
}

/// Whether the items of `chain`, read at `at`, cannot repeat.
fn distinct(m: &[u8], t: &TestFn, chain: &str, at: usize) -> bool {
    let step = DISTINCT.iter().flat_map(|step| top_level_at(chain, step).into_iter().map(|at| at + step.len())).max();
    let set = || local(m, t, head(chain), at).is_some_and(|text| text.contains("Set<") || starts_as_set(&text)).then(|| head(chain).len());
    step.or_else(set).is_some_and(|from| keeps_items(&chain[from..]))
}

/// Whether the value of a `let` statement without whitespace is one call of a set's constructor
/// (`HashSet::from([1, 2])`, `BTreeSet::new()`).
fn starts_as_set(statement: &str) -> bool {
    let Some((_, value)) = statement.split_once('=') else { return false };
    let Some(&open) = top_level_at(value, "(").last() else { return false };
    let call = &value[..open];
    matching(value.as_bytes(), open) == Some(value.len() - 1) && !call.contains('.') && call.split("::").any(|part| part.ends_with("Set"))
}

/// Whether the iterator steps `steps` give different items for different items: they add none, and
/// map one only to another form of itself (`.map(String::as_str)`, `.map(|k| k.to_string())`).
fn keeps_items(steps: &str) -> bool {
    const SAME: &[&str] = &["", ".as_str()", ".as_ref()", ".as_bytes()", ".clone()", ".into()", ".to_owned()", ".to_string()"];
    let maps = top_level_at(steps, ".map(").into_iter().all(|at| {
        let open = at + ".map".len();
        let Some(close) = matching(steps.as_bytes(), open) else { return false };
        let f = steps[open + 1..close].trim_end_matches(',');
        match f.strip_prefix('|').and_then(|f| f.split_once('|')) {
            Some((name, body)) => {
                let name = name.trim_start_matches('&');
                body.trim_start_matches(['&', '*']).strip_prefix(name).is_some_and(|rest| SAME.contains(&rest))
            }
            None => SAME.contains(&format!(".{}()", f.rsplit("::").next().unwrap_or(f)).as_str()) || f.ends_with("String::from"),
        }
    });
    maps && [".chain(", ".flatten()", ".flat_map(", ".filter_map(", ".map_while(", ".scan(", ".cycle()"]
        .iter()
        .all(|step| top_level_at(steps, step).is_empty())
}

/// A value that an assertion states, and the value it compares that one with. The second is empty
/// when the operands do not show it (`(got.len(), kind) == made()`).
type Stated = (String, String);

/// The values (without whitespace) that the assertion `a` states to be equal to something: the
/// operands of `assert_eq!`, and the sides of each `==` that `assert!` requires. A bound
/// (`list.len() > 0`) states no value.
fn stated(m: &[u8], a: &MacroCall) -> Vec<Stated> {
    if a.name.ends_with("assert_eq") {
        let [left, right, ..] = a.args[..] else { return vec![] };
        return pairs(&norm(&m[left.0..left.1]), &norm(&m[right.0..right.1]));
    }
    let Some(&(from, to)) = a.args.first().filter(|_| a.name.ends_with("assert")) else { return vec![] };
    required(&norm(&m[from..to]))
}

/// The values that `condition` (without whitespace) needs to be equal to something.
fn required(condition: &str) -> Vec<Stated> {
    let mut condition = condition;
    while condition.starts_with('(') && matching(condition.as_bytes(), 0) == Some(condition.len() - 1) {
        condition = &condition[1..condition.len() - 1];
    }
    // One side of an `||` can fail.
    if !top_level_at(condition, "||").is_empty() {
        return vec![];
    }
    if let Some(&and) = top_level_at(condition, "&&").iter().find(|&&at| at > 0) {
        return [&condition[..and], &condition[and + 2..]].into_iter().flat_map(required).collect();
    }
    top_level_at(condition, "==").first().map_or_else(Vec::new, |&at| pairs(&condition[..at], &condition[at + 2..]))
}

/// The values of two operands that an assertion requires to be equal, each with the one beside it.
fn pairs(left: &str, right: &str) -> Vec<Stated> {
    let (left, right) = (values(left), values(right));
    let beside = |own: &[String], other: &[String]| -> Vec<Stated> {
        let other = |i: usize| if own.len() == other.len() { other[i].clone() } else { String::new() };
        own.iter().enumerate().map(|(i, value)| (value.clone(), other(i))).collect()
    };
    [beside(&left, &right), beside(&right, &left)].concat()
}

/// The values that the operand `e` (without whitespace) holds: the items of a tuple, an array or a
/// `Some`, or `e` itself.
fn values(e: &str) -> Vec<String> {
    let e = e.trim_start_matches(['&', '*']);
    let group = ["Some", "vec!"].iter().find_map(|name| e.strip_prefix(name)).unwrap_or(e);
    let b = group.as_bytes();
    if matches!(b.first(), Some(b'(' | b'[')) && matching(b, 0) == Some(b.len() - 1) {
        return split_args(b, 1, b.len() - 1).into_iter().flat_map(|(from, to)| values(&group[from..to])).collect();
    }
    vec![e.to_owned()]
}

/// Integer types that hold every length. A list has at most `isize::MAX` items.
const WIDE: &[&str] = &["usize", "isize", "u64", "i64", "u128", "i128"];

/// Whether the stated `value` gives the number `count` (`got.len()`): the number itself, a cast of
/// it to a type that holds every length, or a sum, difference or product of it with integers.
/// `got.len() % 2` does not, and neither does `got.len() as u8`.
fn gives_number(value: &str, count: &str) -> bool {
    let is_count = |part: &str| {
        // `as u64` without its spaces. No type in [`WIDE`] has `as` in its name.
        let mut casts = part.strip_prefix(count).into_iter().flat_map(|rest| rest.split("as"));
        casts.next() == Some("") && casts.all(|kind| WIDE.contains(&kind))
    };
    let mut parts = vec![];
    let mut start = 0;
    let mut ends: Vec<usize> = ["+", "-", "*"].iter().flat_map(|op| top_level_at(value, op)).collect();
    ends.sort_unstable();
    for end in ends.into_iter().chain([value.len()]) {
        parts.push(&value[start..end]);
        start = end + 1;
    }
    parts.iter().filter(|part| is_count(part)).count() == 1
        && parts.iter().all(|part| is_count(part) || integer_literal(part).is_some_and(|n| n != 0))
}

/// Whether `against`, which the assertion `check` compares the number of items of `chain` with, is
/// that number read from the list itself: `got.len()`, or a local that starts as it. The test
/// mentions the list between the two reads when it can change it, and the local again when it
/// updates it or states its value. The assertion can state the value too
/// (`assert!(got.len() == n && n == 2)`). `compared` is the comparison of the sets.
fn restates(file: &File, t: &TestFn, chain: &str, against: &str, (check, compared): (&MacroCall, &MacroCall)) -> bool {
    let m = &file.exec;
    let head = head(chain);
    let number = |value: &str| {
        gives_number(value, &format!("{chain}.count()"))
            || one_each(chain) && [format!("{head}.len()"), format!("{head}.iter().count()")].iter().any(|count| gives_number(value, count))
    };
    if number(against) {
        return true;
    }
    let start = t.open + 1;
    let body = &m[start..t.close];
    let at = check.at - start;
    let saved = |name: &str| {
        // Anything can change what a call or a field gives.
        let made = local(m, t, name, check.at).filter(|_| head.bytes().all(is_ident));
        if !made.is_some_and(|made| made.split_once('=').is_some_and(|(_, value)| number(value))) {
            return false;
        }
        let bound = let_binding(body, name.as_bytes(), at);
        let Some(from) = bound.filter(|_| bound == shadow_binding(body, name, at)) else { return false };
        let mentioned = |name: &str, from: usize, to: usize| !words(body, name.as_bytes(), from, to).is_empty();
        // `let k = got.len();` changes nothing, and neither does the comparison of the sets.
        let sets = (compared.at - start, compared.args.last().map_or(compared.at, |arg| arg.1) - start);
        let only_read = |used: usize| {
            if sets.0 < used && used < sets.1 {
                return !changes(file, t, head, at, sets, true);
            }
            let first = skip_ws(m, statement_start(m, t.open, start + used));
            norm(&m[first..statement_end(m, first)]).strip_prefix("let").and_then(|made| made.split_once('=')).is_some_and(|(_, value)| number(value))
        };
        let (made, end) = (statement_end(body, from), check.args.last().map_or(at, |arg| arg.1 - start));
        // A loop around the assertion alone can change the list after it.
        enclosing_open(body, from) == enclosing_open(body, at)
            && !mentioned(name, made, at)
            && !mentioned(name, end, body.len())
            && words(body, head.as_bytes(), made, at).into_iter().all(only_read)
    };
    if !saved(against) {
        return false;
    }
    // The locals that hold the number, and what else the assertion compares them with.
    let values = stated(m, check);
    let mut names = vec![against];
    let mut next = 0;
    while let Some(&name) = names.get(next) {
        next += 1;
        for (_, other) in values.iter().filter(|(value, _)| gives_number(value, name)) {
            if number(other) || names.contains(&other.as_str()) {
                continue;
            }
            if !saved(other) {
                return false;
            }
            names.push(other);
        }
    }
    true
}

/// Whether one of the stated `values` is the number of items `chain` gives. `same` says whether an
/// expression has the value in that assertion, where the number is read, that it has in the
/// comparison, given the number and what the assertion compares it with.
fn counts(values: &[Stated], chain: &str, same: &dyn Fn(&str, (&str, &str)) -> bool) -> bool {
    let head = head(chain);
    let states = |count: &str, read: &str| values.iter().any(|(value, against)| gives_number(value, count) && same(read, (count, against)));
    states(&format!("{chain}.count()"), chain)
        || one_each(chain) && (states(&format!("{head}.len()"), head) || states(&format!("{head}.iter().count()"), head))
}

/// Whether the length of the list is the number of items `chain` gives: no step leaves some out or
/// adds some.
fn one_each(chain: &str) -> bool {
    !["filter", "flat", "take", "skip", "chain", "zip", "step_by", "scan", "map_while"].iter().any(|step| chain.contains(&format!(".{step}")))
}

/// Methods of `Vec`, `VecDeque`, `LinkedList` and slices that change how many items a list holds.
const RESIZES: &[&str] = &[
    "append",
    "clear",
    "clone_from",
    "dedup",
    "dedup_by",
    "dedup_by_key",
    "drain",
    "extend",
    "extend_from_slice",
    "extend_from_within",
    "extract_if",
    "insert",
    "insert_mut",
    "pop",
    "pop_back",
    "pop_back_if",
    "pop_front",
    "pop_front_if",
    "pop_if",
    "push",
    "push_back",
    "push_back_mut",
    "push_front",
    "push_front_mut",
    "push_mut",
    "remove",
    "resize",
    "resize_with",
    "retain",
    "retain_mut",
    "splice",
    "split_off",
    "split_off_first",
    "split_off_last",
    "swap_remove",
    "swap_remove_back",
    "swap_remove_front",
    "truncate",
];

/// Whether `list` reads the same locals in the assertion that states `count`, the number of its
/// items, and in the one that compares the iterator `chain` of it. The test does not change them
/// between the two reads, and it can run the assertion of the number, and not only under an `if` that
/// requires the number already.
fn same_state(file: &File, t: &TestFn, list: &str, (check, count): (&MacroCall, &str), (compared, chain): (&MacroCall, &str)) -> bool {
    let m = &file.exec;
    let start = t.open + 1;
    let body = &m[start..t.close];
    let (check_first, a, b) = (check.at <= compared.at, (check, count), (compared, chain));
    let ((first, first_read), (last, last_read)) = if check_first { (a, b) } else { (b, a) };
    // The message runs only when the assertion fails.
    let end = |a: &MacroCall, args: usize| a.args[..args.min(a.args.len())].last().map_or(a.at, |arg| arg.1) - start;
    let operands = |a: &MacroCall| (a.at - start, end(a, if a.name.ends_with("assert") { 1 } else { 2 }));
    // An operand can change the list after the first assertion reads it (`{ got.push(1); 2 }`), or
    // before the last one does.
    let (from, to) = operands(first);
    let first_at: Vec<usize> = reads(body, first_read, (from, to)).collect();
    let after_first = (first_at.first().copied().unwrap_or(from), to);
    let between = (end(first, usize::MAX), last.at - start);
    let (from, to) = operands(last);
    let last_at: Vec<usize> = reads(body, last_read, (from, to)).collect();
    let before_last = (from, last_at.last().copied().unwrap_or(to));
    // The list with the text of its keys, which `rows["a"]` and `rows["b"]` differ in. An assertion can
    // read both, and one that the other assertion reads too is enough.
    let keyed_at = |&at: &usize| keyed(file, (start + at, start + end_of(body, list, at)));
    let [first_lists, last_lists] = [&first_at, &last_at].map(|found| found.iter().map(keyed_at).collect::<Vec<String>>());
    let lists: Vec<String> = match (first_lists.is_empty(), last_lists.is_empty()) {
        (true, true) => vec![list.to_owned()],
        (true, false) => last_lists,
        (false, true) => first_lists,
        (false, false) => first_lists.into_iter().filter(|list| last_lists.contains(list)).collect(),
    };
    // `if got.len() == 2 { assert_eq!(got.len(), 2); }` never fails. The body of a closure in the
    // condition is not the block of the `if`. One that ends a loop or the test does not let the
    // comparison run without the number, and neither does an `else` that fails or leaves.
    // Neither does an `if` around the comparison that requires the number.
    let blocks = |at: usize| {
        let opens = (start..at).filter(|&open| m[open] == b'{');
        opens.filter_map(move |open| matching(m, open).filter(|&close| at < close).map(|close| (open, close)))
    };
    let requires_number = |open: usize| {
        let head = skip_ws(m, statement_start(m, t.open, open));
        // `else if` starts after the block before it.
        let branch = m[head..open].strip_prefix(b"else").map_or(&m[head..open], <[u8]>::trim_ascii_start);
        let Some(condition) = branch.strip_prefix(b"if").filter(|c| !c.first().is_some_and(|&c| is_ident(c))) else { return false };
        enclosing_open(m, open) == enclosing_open(m, head) && required(&norm(condition)).iter().any(|(value, _)| gives_number(value, count))
    };
    let vacuous = blocks(check.at).any(|(open, close)| {
        requires_number(open)
            && !else_stops(m, close)
            && [&b"break"[..], b"continue", b"return"].iter().all(|exit| words(m, exit, open, close).is_empty())
    });
    if vacuous && !blocks(compared.at).any(|(open, _)| requires_number(open)) {
        return false;
    }
    // Which items a `filter` keeps can change with an item (`got[2].on = true`).
    let whole = ![".filter", ".flat", ".scan(", "_while("].iter().any(|step| list.contains(step));
    let unchanged = |place: &&str| {
        let name = root(place);
        shadow_binding(body, name, last.at - start) == shadow_binding(body, name, first.at - start)
            && ![after_first, between, before_last].into_iter().any(|span| changes(file, t, place, first.at - start, span, whole))
    };
    lists.iter().any(|list| places(&uncast(list)).iter().all(unchanged)) && runs_with_assertion_within(m, start, t.close, check.at, &[], true)
}

/// Whether the `if` whose block closes at `close` has an `else`, and each block after it fails, asserts
/// something or leaves (`else { panic!(…) }`). One that only prints lets the test go on.
fn else_stops(m: &[u8], close: usize) -> bool {
    let mut at = skip_ws(m, close + 1);
    while m[at..].starts_with(b"else") {
        let Some((open, end)) = branch_block(m, at) else { return false };
        let fails = macro_calls(m, open, end).into_iter().filter(|c| is_assert_macro(&c.name) || FAILS.contains(&c.name.as_str())).map(|c| c.at);
        let leaves = [&b"break"[..], b"continue", b"return"].into_iter().flat_map(|exit| words(m, exit, open, end));
        if !fails.chain(leaves).any(|stop| runs_with_assertion_within(m, open + 1, end, stop, &[], false)) {
            return false;
        }
        if norm(&m[at..open]) == "else" {
            return true;
        }
        at = skip_ws(m, end + 1);
    }
    false
}

/// The block of the `else` or `else if` at `at`. Braces in the condition belong to a pattern
/// (`else if let Kind::Point { x } = k {`) or to a closure in brackets.
fn branch_block(m: &[u8], at: usize) -> Option<Span> {
    let mut i = at;
    while i < m.len() {
        match m[i] {
            b'(' | b'[' => i = matching(m, i)?,
            b'{' => {
                let end = matching(m, i)?;
                if !m[skip_ws(m, end + 1)..].first().is_some_and(|c| b"={|&.,?".contains(c)) {
                    return Some((i, end));
                }
                i = end;
            }
            b';' | b'}' => return None,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Macros that always panic.
const FAILS: &[&str] = &["panic", "unreachable", "todo", "unimplemented"];

/// The code in `span` without whitespace, with the text of each literal as `0` and hexadecimal digits:
/// one word that no local has as its name, and no bracket or period inside the quotes.
fn keyed(file: &File, (from, to): Span) -> String {
    let (m, mut out) = (&file.exec, String::new());
    let mut quote = None;
    for at in from..to {
        let c = m[at];
        if quote.is_some_and(|q| q != c) {
            out.push_str(&format!("{:02x}", file.src[at]));
        } else if quote.is_some() {
            quote = None;
            out.push(char::from(c));
        } else if !c.is_ascii_whitespace() {
            out.push(char::from(c));
            // A lifetime (`'a`) has a letter after its quote, and the text of a literal is blank.
            if c == b'"' || c == b'\'' && m.get(at + 1) == Some(&b' ') {
                quote = Some(c);
                out.push('0');
            }
        }
    }
    out
}

/// Where the expression `text`, which is without whitespace and starts at `at` in `body`, ends.
fn end_of(body: &[u8], text: &str, at: usize) -> usize {
    let mut code = (at..body.len()).filter(|&i| !body[i].is_ascii_whitespace());
    code.nth(text.len().saturating_sub(1)).map_or(body.len(), |last| last + 1)
}

/// Where `body[from..to]` has the expression `text`, which is without whitespace.
fn reads<'a>(body: &'a [u8], text: &'a str, (from, to): Span) -> impl Iterator<Item = usize> + 'a {
    let starts = move |at: usize| !body[at].is_ascii_whitespace() && !body[..at].last().is_some_and(|&c| is_ident(c));
    (from..to).filter(move |&at| starts(at) && norm(&body[at..to]).starts_with(text))
}

/// `text`, which is without whitespace, without the casts of its indexes (`got[i as u8 as usize]`),
/// whose names would run into the local's.
fn uncast(text: &str) -> String {
    const CASTS: &[&str] = &["asusize", "asisize", "asu8", "asi8", "asu16", "asi16", "asu32", "asi32", "asu64", "asi64", "asu128", "asi128"];
    CASTS.iter().fold(text.to_owned(), |text, cast| text.replace(cast, ""))
}

/// The local that a place (`s.objects[0]`) starts with.
fn root(place: &str) -> &str {
    place.split(['.', '[']).next().unwrap_or(place)
}

/// The local, the fields and the indexes (`[0]`) of a place without whitespace.
fn steps(place: &str) -> Vec<&str> {
    let mut found = vec![];
    let mut at = 0;
    while at < place.len() {
        let end = if place[at..].starts_with('[') {
            matching(place.as_bytes(), at).map_or(place.len(), |close| close + 1)
        } else {
            place[at + 1..].find(['.', '[']).map_or(place.len(), |next| at + 1 + next)
        };
        found.push(&place[at..end]);
        at = end;
    }
    found
}

/// Whether a change of the place `written` can change the number of items at `place`. `same_local`
/// says whether a name is the same local at both. `whole` says that the number is the length of the
/// list, whatever its items hold.
fn reaches(written: &str, place: &str, same_local: &dyn Fn(&str) -> bool, whole: bool) -> bool {
    let (written, place) = (steps(written), steps(place));
    // A slice has a length of its own.
    let fixed = |index: &str| !index.contains("..") && places(index).into_iter().all(|used| same_local(root(used)));
    let same = |a: &str, b: &str| a == b && (!a.starts_with('[') || fixed(a));
    // A change of one item leaves the length of the list that holds it.
    let item = whole && written.iter().skip(place.len()).any(|step| step.starts_with('['));
    !item && written.iter().zip(&place).all(|(a, b)| same(a, b))
}

/// Whether the test can run code in `from..to` of its body that changes the list at `place`
/// (`s.objects`, as [`keyed`] writes it) whose locals the test reads at `read`: it lends the list or what
/// holds it as `&mut`, assigns to it, or calls one of [`RESIZES`]. `whole` is as in [`reaches`].
fn changes(file: &File, t: &TestFn, place: &str, read: usize, (from, to): Span, whole: bool) -> bool {
    let start = t.open + 1;
    let body = &file.exec[start..t.close];
    let name = root(place);
    words(body, name.as_bytes(), from, to).into_iter().any(|at| {
        let before = body[..at].trim_ascii_end();
        let (end, method) = place_end(body, at);
        let same_local = |name: &str| shadow_binding(body, name, at) == shadow_binding(body, name, read);
        if before.ends_with(b".") || !reaches(&uncast(&keyed(file, (start + at, start + end))), place, &same_local, whole) || !same_local(name) {
            return false;
        }
        let lent = before.strip_suffix(b"mut").is_some_and(|b| b.trim_ascii_end().ends_with(b"&"));
        // `i += 1` gives an index another value.
        let equals = skip_ws(body, end);
        let equals = equals + usize::from(body.get(equals).is_some_and(|c| b"+-*/%&|^".contains(c)));
        // `let got = …` in an inner block makes another local.
        let assigned = is_assignment(body, equals) && !before.ends_with(b"let") && !before.ends_with(b"mut");
        (lent || assigned || method.is_some_and(|method| RESIZES.contains(&method.as_str())))
            && runs_with_assertion_within(body, 0, body.len(), at, &[], true)
    })
}

/// The locals, with the fields and items read of them (`s.objects`, `s.rows[i]`), that `text`
/// (without whitespace) names.
fn places(text: &str) -> Vec<&str> {
    let b = text.as_bytes();
    let mut found = vec![];
    let mut at = 0;
    while at < b.len() {
        let end = at + b[at..].iter().take_while(|&&c| is_ident(c)).count();
        if end == at {
            at += 1;
            continue;
        }
        if !b[..at].ends_with(b".") && !b[at].is_ascii_digit() {
            found.push(&text[at..place_end(b, at).0]);
        }
        // An index can name a local of its own.
        at = end;
    }
    found
}

/// The end of the local, its fields and indexes that start at `at`, and the method called on them.
fn place_end(b: &[u8], at: usize) -> (usize, Option<String>) {
    let name_end = |from: usize| from + b[from..].iter().take_while(|&&c| is_ident(c)).count();
    let mut end = name_end(at);
    loop {
        let dot = skip_ws(b, end);
        if b.get(dot) == Some(&b'[')
            && let Some(close) = matching(b, dot)
        {
            end = close + 1;
            continue;
        }
        if b.get(dot) != Some(&b'.') {
            return (end, None);
        }
        let from = skip_ws(b, dot + 1);
        let to = name_end(from);
        if to == from {
            return (end, None);
        }
        if b.get(skip_turbofish(b, to)) == Some(&b'(') {
            return (end, Some(String::from_utf8_lossy(&b[from..to]).into_owned()));
        }
        end = to;
    }
}

/// The iterator chain of an expression without whitespace that ends in `collect`.
fn collected(e: &str) -> Option<&str> {
    let at = *top_level_at(e, ".").last()?;
    e[at..].starts_with(".collect").then(|| &e[..at])
}

/// The operand `other` without whitespace, or the value its local starts with, when the test writes
/// it as a collection of its own.
fn built(m: &[u8], t: &TestFn, other: Span, at: usize) -> Option<String> {
    let text = norm(&m[other.0..other.1]);
    let text = text.trim_start_matches(['&', '*']);
    let value = match local(m, t, text, at) {
        Some(statement) => statement.split_once('=')?.1.to_owned(),
        None => text.to_owned(),
    };
    makes_collection(&value).then_some(value)
}

/// Whether an expression without whitespace ends in `collect` or `into`, or calls a set's `from`.
fn makes_collection(e: &str) -> bool {
    collected(e).is_some() || e.ends_with(".into()") || e.split_once('(').is_some_and(|(call, _)| call.ends_with("Set::from"))
}

/// The `let` statement (without whitespace) of the local `name` in scope at `at`.
fn local(m: &[u8], t: &TestFn, name: &str, at: usize) -> Option<String> {
    if name.is_empty() || !name.bytes().all(is_ident) {
        return None;
    }
    let body = &m[t.open + 1..t.close];
    let start = let_binding(body, name.as_bytes(), at - (t.open + 1))?;
    (body.get(let_pattern_end(body, start + "let".len())) == Some(&b'=')).then(|| norm(&body[start..statement_end(body, start)]))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "set-compare").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn lists_compared_as_sets_are_found() {
        for body in [
            "assert_eq!(names(&s).iter().collect::<HashSet<_>>(), want.iter().collect::<HashSet<_>>());",
            "assert_eq!(s.objects.iter().copied().collect::<std::collections::HashSet<_>>(), [region, art].into());",
            "assert_eq!(s.rows().map(|r| r.name).collect::<BTreeSet<&str>>(), BTreeSet::from([\"a\", \"b\"]), \"{s:?}\");",
            "let want = [\"a\", \"b\"].into_iter().collect();\nassert_eq!(want, s.rows().map(|r| r.name).collect::<BTreeSet<_>>());",
            "let want: BTreeSet<(u8, u8)> = [(1, 2)].into();\nassert_eq!(s.pairs().collect::<BTreeSet<(u8, u8)>>(), want);",
            "assert_eq!(\n    s.objects.iter().copied()\n        .collect::<BTreeSet<_>>(),\n    ids.iter().copied().collect(),\n);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn comparisons_that_see_a_repeated_item_pass() {
        for body in [
            // Compared as lists.
            "let mut got = names(&s);\ngot.sort();\nassert_eq!(got, [\"a\", \"b\"]);",
            // The length is asserted too.
            "assert_eq!(got.iter().collect::<HashSet<_>>(), want.iter().collect::<HashSet<_>>());\nassert_eq!(got.len(), want.len());",
            "assert!(s.names().len() == 2);\nassert_eq!(s.names().iter().collect::<HashSet<_>>(), [\"a\", \"b\"].iter().collect());",
            // Distinct items are counted.
            "assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len());",
            // Items that cannot repeat.
            "assert_eq!(map.keys().collect::<BTreeSet<_>>(), [\"a\", \"b\"].iter().collect::<BTreeSet<_>>());",
            "let got: HashSet<u8> = read();\nassert_eq!(got.iter().copied().collect::<BTreeSet<_>>(), [1, 2].into());",
            // The code under test returns the set.
            "assert_eq!(held(&page), drawn.iter().map(|d| d.id).collect::<BTreeSet<_>>());",
            // The local states that a set is meant.
            "let colors: HashSet<_> = vertices.iter().map(|v| v.color).collect();\nassert_eq!(colors, [RED, BLUE].into());",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn only_the_number_of_the_items_compared_counts() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), want.iter().collect());";
        for (check, hits) in [("got.len()", 0), ("forgot.len()", 1), ("s.got.len()", 1)] {
            assert_eq!(in_test(&format!("{same}\nassert_eq!({check}, 2);")), hits, "{check}");
        }
        assert_eq!(in_test(&format!("{same}\nassert!(got.len() > 0);")), 1, "a bound");
        assert_eq!(in_test(&format!("{same}\nassert_ne!(got.len(), 0);")), 1, "a number it is not");
        assert_eq!(in_test(&format!("{same}\nassert_eq!(status, 0, \"{{}}\", got.len());")), 1, "a message");
        assert_eq!(in_test(&format!("{same}\nassert!(got.len() == 2);")), 0);
        let some = "assert_eq!(got.iter().filter(|n| n.on).collect::<HashSet<_>>(), want.iter().collect());";
        assert_eq!(in_test(&format!("{some}\nassert_eq!(got.len(), 2);")), 1, "the length of the whole list");
        assert_eq!(in_test(&format!("{some}\nassert_eq!(got.iter().filter(|n| n.on).count(), 2);")), 0);
    }

    #[test]
    fn a_length_counts_when_the_assertion_states_it() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), want.iter().collect());";
        for (check, hits) in [
            ("assert_eq!(got.len() + 1, 3);", 0),
            ("assert_eq!(got.len() as u64, 2);", 0),
            ("assert_eq!(2, got.len() as i64 + 1);", 0),
            ("assert_eq!(got.len() as u64 as usize, 2);", 0),
            ("assert_eq!(got.iter().count() as u128, 2);", 0),
            ("assert_eq!(got.len() as u8, 2);", 1),
            ("assert_eq!(got.len() as u32, 2);", 1),
            ("assert_eq!(got.len() as f64, 2.0);", 1),
            ("assert_eq!(got.len() as u8 as usize, 2);", 1),
            ("assert_eq!(got.iter().count() as i16, 2);", 1),
            ("assert_eq!((got.len(), kind), (2, 1));", 0),
            ("assert_eq!(count(), Some(got.len()));", 0),
            ("assert!(on && got.len() == 2);", 0),
            ("assert!(on && (got.len() == 2));", 0),
            ("assert!(on && (ready || got.len() == 2));", 1),
            ("assert_eq!(got.len() % 2, 0);", 1),
            ("assert_eq!(got.len() / 2, 1);", 1),
            ("assert_eq!(got.len().min(2), 2);", 1),
            ("assert_eq!(got.len() + want.len(), 4);", 1),
            ("assert!(got.len() % 2 == 0);", 1),
            ("assert!(on || got.len() == 2);", 1),
            ("let later = || assert_eq!(got.len(), 2);\ndrop(later);", 1),
        ] {
            assert_eq!(in_test(&format!("{same}\n{check}")), hits, "{check}");
        }
    }

    #[test]
    fn a_length_counts_for_the_list_it_was_read_from() {
        let same = "assert_eq!(s.got.iter().collect::<HashSet<_>>(), [A, B].iter().collect());";
        for (between, hits) in [
            ("", 0),
            ("s.show();", 0),
            ("s.other.push(3);", 0),
            ("add(&s.got, &mut s.other);", 0),
            ("{\n    let mut s = second();\n    s.got.push(3);\n}", 0),
            ("let later = || s.got.push(3);\ndrop(later);", 0),
            ("let mut now = || s.got.push(3);\nnow();", 1),
            ("let s = second();", 1),
            ("s = second();", 1),
            ("s.got = second();", 1),
            ("s.got.push(3);", 1),
            ("s.got.extend::<Vec<_>>(more);", 1),
            ("add(&mut s);", 1),
            ("add(&mut s.got);", 1),
            ("s.got.resize_with(3, || A);", 1),
            ("s.got.extend_from_within(..1);", 1),
            ("s.got.pop_if(|n| *n == A);", 1),
            ("s.got.swap_remove_front(0);", 1),
            ("s.got.swap_remove_back(0);", 1),
        ] {
            let body = format!("let mut s = first();\nassert_eq!(s.got.len(), 2);\n{between}\n{same}");
            assert_eq!(in_test(&body), hits, "{between}");
        }
        assert_eq!(in_test(&format!("let mut s = first();\n{same}\ns.got.push(3);\nassert_eq!(s.got.len(), 3);")), 1, "a later length");
        assert_eq!(in_test(&format!("let s = first();\n{same}\nfor s in all() {{\n    assert_eq!(s.got.len(), 2);\n}}")), 1, "another list");
    }

    #[test]
    fn a_length_does_not_count_when_an_assertion_changes_the_list() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), [1, 2].iter().collect());";
        // The hits with the length before the comparison and after it.
        for (check, before, after) in [
            ("assert_eq!(got.len(), { other.push(1); 2 });", 0, 0),
            ("assert_eq!(got.len(), { got.push(1); 2 });", 1, 0),
            ("assert_eq!(got.len(), add(&mut got));", 1, 0),
            ("assert!(got.len() == 2 && got.pop() == Some(2));", 1, 0),
            ("assert_eq!({ got.push(1); 3 }, got.len());", 0, 1),
            ("assert!(got.len() == 2 && got.pop() == Some(2) && got[0] == 1);", 1, 0),
            ("assert!(got[0] == 1 && got.pop() == Some(2) && got.len() == 1);", 0, 1),
            // The message runs only when the assertion fails.
            ("assert_eq!(got.len(), 2, \"{got:?}\", got = got);", 0, 0),
            ("assert!(got.len() == 2, \"{}\", describe(&mut got));", 0, 0),
        ] {
            for (body, hits) in [(format!("{check}\n{same}"), before), (format!("{same}\n{check}"), after)] {
                assert_eq!(in_test(&format!("let mut got = read();\n{body}")), hits, "{body}");
            }
        }
        // The comparison reads the list first.
        let changed = "assert_eq!(got.iter().copied().collect::<HashSet<_>>(), { got.push(1); [1, 2] }.into());";
        for (body, hits) in [(format!("assert_eq!(got.len(), 2);\n{changed}"), 0), (format!("{changed}\nassert_eq!(got.len(), 3);"), 1)] {
            assert_eq!(in_test(&format!("let mut got = read();\n{body}")), hits, "{body}");
        }
    }

    #[test]
    fn a_length_compared_with_itself_states_no_number() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), [1, 2].iter().collect());";
        for (check, hits) in [
            ("assert_eq!(got.len(), got.len());", 1),
            ("assert_eq!(got.iter().count(), got.len());", 1),
            ("let n = got.len();\nassert_eq!(got.len(), n);", 1),
            ("let n = got.len();\nassert_eq!((n, got.len()), (got.len(), n));", 1),
            ("let n = got.len();\nassert!(got.len() == n);", 1),
            ("let n = other.len();\nassert_eq!(got.len(), n);", 0),
            ("let n = got.len();\nassert_eq!((got.len(), n), (2, got.len()));", 0),
            // The same assertion states the local.
            ("let n = got.len();\nassert_eq!((got.len(), n), (n, 2));", 0),
            ("let n = got.len();\nassert_eq!((2, n), (n, got.len()));", 0),
            ("let n = got.len();\nassert!(got.len() == n && n == 2);", 0),
            ("let n = got.len();\nlet k = got.iter().count();\nassert!(got.len() == n && n == k && k == 2);", 0),
            ("let n = got.len();\nlet k = got.iter().count();\nassert!(got.len() == n && n == k && k == got.len());", 1),
            ("let n = got.len();\nassert!(got.len() == n && n > 0);", 1),
            ("let n = got.len();\nassert!(got.len() == n && (n == 2 || wide));", 1),
            // These compare the length with the number of different items.
            ("assert_eq!(got.len(), got.iter().collect::<HashSet<_>>().len());", 0),
            ("let n = got.len();\ngot.sort();\ngot.dedup();\nassert_eq!(got.len(), n);", 0),
            // The list can be another one by now, and the local another number.
            ("let n = got.len();\ngot.undo();\nassert_eq!(got.len(), n);", 0),
            ("let mut n = got.len();\nn += 1;\nassert_eq!(got.len(), n);", 0),
            ("let n = got.len();\nfor n in sizes() {\n    assert_eq!(got.len(), n);\n}", 0),
            // The local is stated as well.
            ("let n = got.len();\nassert_eq!(n, 2);\nassert_eq!(got.len(), n);", 0),
            ("let n = got.len();\nassert_eq!(got.len(), n);\nassert_eq!(n, 2);", 0),
            ("let n = got.len();\nfor k in keys {\n    assert_eq!(got.len(), n);\n    got.apply(k);\n}", 0),
        ] {
            assert_eq!(in_test(&format!("let mut got = read();\n{check}\n{same}")), hits, "{check}");
        }
        for (check, hits) in
            [("assert_eq!(got.len(), n);", 1), ("assert_eq!((got.len(), n), (n, 2));", 0), ("got.undo();\nassert_eq!(got.len(), n);", 0)]
        {
            assert_eq!(in_test(&format!("let mut got = read();\nlet n = got.len();\n{same}\n{check}")), hits, "after the comparison: {check}");
        }
        let named = "assert_eq!(got.iter().filter_map(name).collect::<HashSet<_>>(), [A, B].into());";
        let count = "assert_eq!(got.iter().filter_map(name).count(), got.len());";
        assert_eq!(in_test(&format!("assert_eq!(got.len(), 2);\n{count}\n{named}")), 0, "both together state the number of names");
        let read = "assert_eq!(names().iter().collect::<HashSet<_>>(), [A, B].iter().collect());";
        assert_eq!(in_test(&format!("let n = names().len();\nreload();\nassert_eq!(names().len(), n);\n{read}")), 0, "a new list");
    }

    #[test]
    fn a_length_asserted_only_when_it_is_right_does_not_count() {
        let same = "assert_eq!(got.iter().collect::<HashSet<_>>(), [1, 2].iter().collect());";
        let len = "assert_eq!(got.len(), 2);";
        for (body, hits) in [
            (format!("if got.len() == 2 {{\n    {len}\n}}\n{same}"), 1),
            (format!("{same}\nif wide && got.len() == 2 {{\n    {len}\n}}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else {{\n    panic!();\n}}\n{same}"), 0),
            // Only an `else` that fails or leaves says that the number was right.
            (format!("if got.len() == 2 {{\n    {len}\n}} else {{\n    println!(\"{{got:?}}\");\n}}\n{same}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else {{\n    assert!(got.is_empty());\n}}\n{same}"), 0),
            (format!("if got.len() == 2 {{\n    {len}\n}} else {{\n    return;\n}}\n{same}"), 0),
            (format!("if got.len() == 2 {{\n    {len}\n}} else {{\n    let later = || panic!();\n    drop(later);\n}}\n{same}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else {{\n    if wide {{\n        panic!();\n    }}\n}}\n{same}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else if wide {{\n    panic!();\n}}\n{same}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else if wide {{\n    panic!();\n}} else {{\n    panic!();\n}}\n{same}"), 0),
            (format!("if got.len() == 2 {{\n    {len}\n}} else if wide {{\n    show();\n}} else {{\n    panic!();\n}}\n{same}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else if let P {{ x }} = k {{\n    panic!();\n}} else {{\n    panic!();\n}}\n{same}"), 0),
            (format!("if got.len() == 2 {{\n    {len}\n}} else if let P {{ x }} = k {{\n    show();\n}} else {{\n    panic!();\n}}\n{same}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}} else if any(|n| {{ n.on }}) {{\n    panic!();\n}} else {{\n    panic!();\n}}\n{same}"), 0),
            (format!("loop {{\n    if got.len() == 2 {{\n        {len}\n        break;\n    }}\n}}\n{same}"), 0),
            (format!("if got.len() == 2 {{\n    {len}\n    {same}\n}}"), 0),
            (format!("if wide {{\n    show();\n}} else if got.len() == 2 {{\n    {len}\n}}\n{same}"), 1),
            (format!("for got in all() {{\n    if got.len() == 2 {{\n        {len}\n    }}\n    {same}\n}}"), 1),
            (format!("if got.len() == 2 {{\n    {len}\n}}\nif got.len() == 2 {{\n    {same}\n}}"), 0),
            // Another condition can say when to expect this number.
            (format!("if got.len() != 2 {{\n    show();\n    {len}\n}}\n{same}"), 0),
            (format!("if wide {{\n    {len}\n}}\nif !wide {{\n    assert_eq!(got.len(), 3);\n}}\n{same}"), 0),
            (format!("if read(|s| {{\n    {len}\n    s.ready()\n}}) {{\n    draw();\n}}\n{same}"), 0),
        ] {
            assert_eq!(in_test(&body), hits, "{body}");
        }
    }

    #[test]
    fn a_change_of_an_indexed_list_changes_its_length() {
        let sets = |list: &str| format!("assert_eq!({list}.iter().collect::<HashSet<_>>(), [A, B].iter().collect());");
        for (list, between, hits) in [
            ("got[0]", "", 0),
            ("got[0]", "got[0].push(A);", 1),
            ("got[0]", "got[0] = second();", 1),
            ("got[0]", "add(&mut got[0]);", 1),
            ("got[0]", "got.clear();", 1),
            ("got[0]", "got[1].push(A);", 0),
            // These can be other items.
            ("got[0]", "got[i].push(A);", 0),
            ("got[i]", "for i in 1..3 {\n    got[i].push(A);\n}", 0),
            ("got[i]", "{\n    let i = 1;\n    Vec::push(&mut got[i], A);\n}", 0),
            ("got[i as usize]", "for i in 1..3 {\n    got[i as usize].push(A);\n}", 0),
            ("got[i as u8 as usize]", "for i in 1..3 {\n    got[i as u8 as usize].push(A);\n}", 0),
            ("got[i as u8 as usize]", "i = 1;", 1),
            ("got[..2]", "sort(&mut got[..2]);", 0),
            // The index is the same local with the same value.
            ("got[i]", "Vec::push(&mut got[i], A);", 1),
            ("got[i]", "got[i].push(A);", 1),
            ("got[i]", "got[i] = second();", 1),
            ("got[i + 1]", "got[i + 1].push(A);", 1),
            ("got[i as usize]", "got[i as usize].push(A);", 1),
            ("got[s.at]", "got[s.at].push(A);", 1),
            ("got[FIRST]", "got[FIRST].push(A);", 1),
            ("got[got.len() - 1]", "add(&mut got[got.len() - 1]);", 1),
            // Another value of the index reads another list.
            ("got[i]", "i += 1;", 1),
            ("got[i as usize]", "i = 1;", 1),
            ("got[i]", "show(i + 1);", 0),
            ("got[\"a\"]", "got[\"b\"] = second();", 0),
            ("got[\"a\"]", "got[\"a\"] = second();", 1),
            ("got[\"a\"]", "add(&mut got[ \"a\" ]);", 1),
            ("got[\"a\"]", "add(&mut got[\"b\"]);", 0),
            ("got[\"a].b\"]", "got[\"a].b\"].push(A);", 1),
            ("got[\"a].b\"].rows", "got[\"a].b\"].names.push(A);", 0),
            ("got[&'a']", "got[&'a'].push(A);", 1),
            ("got[&'a']", "got[&'b'].push(A);", 0),
            ("got[0]", "got[0][1].push(A);", 0),
            ("s.rows[0].cells", "s.rows[0].cells.push(A);", 1),
            ("s.rows[0].cells", "s.rows[0].names.push(A);", 0),
            // A change of one item leaves the length of the list.
            ("got", "got[0].push(A);", 0),
            ("got", "got[0] = second();", 0),
            ("got", "add(&mut got[0]);", 0),
            ("got", "add(&mut got);", 1),
        ] {
            let body = format!("let mut i = 0;\nassert_eq!({list}.len(), 2);\n{between}\n{}", sets(list));
            assert_eq!(in_test(&body), hits, "{list}: {between}");
        }
        // The length of another list of the same map.
        for (key, hits) in [("a", 0), ("b", 1)] {
            assert_eq!(in_test(&format!("assert_eq!(got[\"{key}\"].len(), 2);\n{}", sets("got[\"a\"]"))), hits, "{key}");
            assert_eq!(in_test(&format!("{}\nassert_eq!(got[\"{key}\"].len(), 2);", sets("got[\"a\"]"))), hits, "{key} after");
        }
        // An assertion that reads both lists states the length of each.
        let (both, second) = ("assert_eq!((got[\"a\"].len(), got[\"b\"].len()), (2, 3));", sets("got[\"b\"]"));
        assert_eq!(in_test(&format!("{both}\n{second}")), 0);
        assert_eq!(in_test(&format!("{both}\ngot[\"b\"].push(A);\n{second}")), 1);
        assert_eq!(in_test(&format!("{both}\n{}", sets("got[\"c\"]"))), 1);
        // An item says whether a `filter` keeps it.
        for (between, hits) in [("", 0), ("turn_on(&mut got[2]);", 1), ("got[2].on = true;", 1), ("other[2].on = true;", 0)] {
            let on = "got.iter().filter(|n| n.on)";
            let sets = format!("assert_eq!({on}.collect::<HashSet<_>>(), [A, B].iter().collect());");
            assert_eq!(in_test(&format!("assert_eq!({on}.count(), 2);\n{between}\n{sets}")), hits, "{between}");
        }
        let two = "assert_eq!(got.iter().take(2).count(), 2);\ngot[0].on = true;\n\
                   assert_eq!(got.iter().take(2).collect::<HashSet<_>>(), [A, B].iter().collect());";
        assert_eq!(in_test(two), 0, "a `take` reads no item");
    }

    #[test]
    fn a_local_that_starts_as_a_set_has_no_repeats() {
        for (value, hits) in [
            ("HashSet::from([1, 2])", 0),
            ("std::collections::BTreeSet::from_iter(read())", 0),
            ("HashSet::<(u8, u8)>::new()", 0),
            ("Vec::from([1, 2])", 1),
            ("read(HashSet::new())", 1),
            ("HashSet::from([1, 2]).iter().map(kind).to_vec()", 1),
        ] {
            let body = format!("let got = {value};\nassert_eq!(got.iter().copied().collect::<BTreeSet<_>>(), [1, 2].into());");
            assert_eq!(in_test(&body), hits, "{value}");
        }
    }

    #[test]
    fn a_map_can_make_different_items_equal() {
        for (chain, hits) in [
            ("map.keys()", 0),
            ("map.keys().map(String::as_str)", 0),
            ("map.keys().map(|k| k.to_string())", 0),
            ("map.keys().map(|&k| k)", 0),
            ("map.keys().map(|k| k.kind)", 1),
            ("map.keys().chain(more.keys())", 1),
            ("map.keys().scan((), |_, _| Some(0))", 1),
            ("map.keys().cycle().take(4)", 1),
            ("map.keys().rev().take(4)", 0),
            ("rows.iter().enumerate()", 0),
            ("rows.iter().enumerate().map(|(_, row)| row.name)", 1),
        ] {
            assert_eq!(in_test(&format!("assert_eq!({chain}.collect::<HashSet<_>>(), [A, B].into());")), hits, "{chain}");
        }
    }

    #[test]
    fn the_hit_covers_both_operands_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nassert_eq!(\n    s.names().collect::<HashSet<_>>(),\n    [\"a\"].into(),\n);\n}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(3, "t")]);
        assert!(touches(&found[0], Some(&[5].into())), "the second operand");
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("set-compare") && failed.contains("sorted `Vec`"), "{failed}");
        let allowed = src.replace("assert_eq!(", "// test-lint: allow set-compare a glyph repeats\nassert_eq!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
