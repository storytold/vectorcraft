//! Set relations in the `all-unguarded` rule: `assert!(shown.is_subset(&known))`.
//!
//! An empty set is a subset of every set, so the assertion passes when the code under test gives
//! nothing at all. `known.is_superset(&shown)` is the same check with `shown` as the argument. The
//! rule reads the operands of an assertion that have to hold and reports a set that the test does not
//! show to have an item. A negated relation needs an item to hold, so it is not reported.
//!
//! What shows an item is what `all-unguarded` accepts for `.all(…)`, and for a set also:
//!
//! - an item written in the test: `BTreeSet::from([1, 2])`, a `collect` of an array literal, or an
//!   `insert`, `push` or `extend` that always runs before the assertion;
//! - the same check on the list that the set was collected from;
//! - an assertion that always runs, also in a loop over a list that the test writes, and shows that a
//!   local set contains an item or is not a subset of another set.
//!
//! For a set the accepted checks are narrower in two ways. A size check that an empty set passes
//! (`shown.len() <= 3`) does not count. A size check or a panicking first item of something other than
//! a plain local counts only when the set reads the same local (`report.rows.len()` and a set made
//! from `ids(&report)`).
//!
//! Two checks that show nothing are still accepted: a saved `bool` (`let none = shown.is_empty();
//! assert!(none);`), and a size check of a field or a call that changes before the relation
//! (`view.shown.clear()`).

use super::name_scopes::binders;
use super::{
    MacroCall, PLAIN_ASSERTS, Sizes, View, array_receiver, body_level_statement, boolean_operands, built_from, collection_operand, contains,
    expr_len, inner_binding, int_literal, is_ident, keeping_base, let_init, let_value, literal_source_yields, loop_body, matching, may_be_empty,
    may_change, may_shrink, norm, open_at_end, plain_local, skip_ws, statement_end, top_level_at, words,
};

/// The set relations that an empty set passes, each with whether the empty set is the argument.
const RELATIONS: &[(&str, bool)] = &[(".is_subset(", false), (".is_superset(", true)];

/// Each set of a (masked, whitespace-free) condition that a relation in it needs an item of, with
/// where the relation is called.
pub(super) fn sites(cond: &str) -> Vec<(usize, &str)> {
    let mut operands = vec![];
    boolean_operands(cond, true, 0, &mut operands);
    let relations = operands.into_iter().filter(|&(positive, _, _)| positive);
    relations.filter_map(|(_, from, op)| relation(op).map(|(at, set)| (from + at, set))).collect()
}

/// The relation that the whole operand `op` is: where its method is called, and the set that passes
/// it when it is empty.
fn relation(op: &str) -> Option<(usize, &str)> {
    let op = op.strip_suffix("==true").or_else(|| op.strip_prefix("true==")).unwrap_or(op);
    // `expected == a.is_subset(&b)` compares the relation's result: whether it has to hold is not known.
    if ["==", "!=", "^"].iter().any(|compared| !top_level_at(op, compared).is_empty()) {
        return None;
    }
    RELATIONS.iter().find_map(|&(method, argument)| {
        let at = *top_level_at(op, method).last()?;
        let open = at + method.len() - 1;
        let close = matching(op.as_bytes(), open).filter(|&close| close == op.len() - 1)?;
        let set = if argument { op[open + 1..close].trim_end_matches(',') } else { &op[..at] };
        Some((at, bare(set)))
    })
}

/// `set` without its borrows, dereferences and the parentheses around all of it.
fn bare(mut set: &str) -> &str {
    loop {
        set = set.trim_start_matches(['&', '*']);
        if !set.starts_with('(') || matching(set.as_bytes(), 0) != Some(set.len() - 1) {
            return set;
        }
        set = &set[1..set.len() - 1];
    }
}

/// The text of `set` and of what it was made from through steps that keep an item: the value a local
/// is bound to and the list that a `collect` or `from_iter` reads. `body` is the test up to the
/// assertion.
pub(super) fn sources(set: &str, body: &[u8]) -> Vec<String> {
    let mut out = vec![set.to_owned()];
    let mut before = body.len();
    // Where the binding that reads the newest source ends.
    let mut bound = None;
    while let Some(last) = out.last() {
        let base = bare(collection_operand(array_receiver(keeping_base(last, true))));
        // `BTreeSet::from_iter(list)` has an item when `list` has one.
        let argument = built_from(base).filter(|&open| matching(base.as_bytes(), open) == Some(base.len() - 1));
        let next = if let Some(open) = argument {
            bare(base[open + 1..base.len() - 1].trim_end_matches(',')).to_owned()
        } else if base == last {
            let Some((value, at, end)) = own_value(body, last, before) else { break };
            before = at;
            bound = Some(end);
            value
        } else {
            base.to_owned()
        };
        // A list that changes after the set is made from it says nothing about the set.
        let changed = plain_local(&next) && bound.is_some_and(|end| may_change(body, next.as_bytes(), end, false));
        if next.is_empty() || changed || out.contains(&next) {
            break;
        }
        out.push(next);
    }
    out
}

/// The value of the `let` of the plain local `name` that is in scope at `before`, where that `let` is
/// and where it ends; `None` when code up to the end of `body` may remove items from the local.
fn own_value(body: &[u8], name: &str, before: usize) -> Option<(String, usize, usize)> {
    if !plain_local(name) {
        return None;
    }
    let (_, at) = let_init(body, name, before)?;
    let mut start = skip_ws(body, at + 3);
    if body[start..].starts_with(b"mut") && body.get(start + 3).is_some_and(u8::is_ascii_whitespace) {
        start = skip_ws(body, start + 3);
    }
    let after = skip_ws(body, start + name.len());
    if !body[start..].starts_with(name.as_bytes()) || !matches!(body.get(after), Some(b':' | b'=')) {
        return None;
    }
    let end = statement_end(body, at);
    if may_shrink(body, name.as_bytes(), end) {
        return None;
    }
    Some((norm(&body[let_value(body, at, end)..end]), at, end))
}

/// Whether the test writes an item of `source` itself.
pub(super) fn has_item(source: &str, body: &[u8], sizes: &Sizes) -> bool {
    expr_len(source, sizes, "BTreeSet") > 0 || !may_be_empty(source, 1, body, sizes) || filled(source, body, sizes)
}

/// Whether a statement that always runs before the end of `body` adds an item to the local `name`:
/// `name.insert(x);`, `assert!(name.insert(x));` or `name.extend([x]);`.
fn filled(name: &str, body: &[u8], sizes: &Sizes) -> bool {
    if !plain_local(name) {
        return false;
    }
    let bound = let_init(body, name, body.len()).map_or(0, |(_, at)| at);
    words(body, name.as_bytes(), bound, body.len()).into_iter().any(|at| {
        let call = skip_ws(body, at + name.len());
        let text = norm(&body[call..statement_end(body, call)]);
        let extended = |list: &str| matching(list.as_bytes(), 0).is_some_and(|close| expr_len(&list[1..close], sizes, "") > 0);
        let added = [".insert(", ".push(", ".push_back("].iter().any(|m| text.starts_with(m));
        let adds = added || text.strip_prefix(".extend").is_some_and(extended);
        // `assert!(name.insert(x))` runs the call as its condition.
        let statement = body[..at].iter().rposition(|&c| matches!(c, b';' | b'{' | b'}')).map_or(0, |p| skip_ws(body, p + 1));
        let head = norm(&body[statement.min(at)..at]);
        let start = if head == "assert!(" { statement } else { at };
        // The rest of the statement can take the item out again (`xs.insert(1) && { xs.clear(); true }`).
        let kept = || {
            let close = (call..body.len()).find(|&k| body[k] == b'(').and_then(|open| matching(body, open));
            close.is_some_and(|close| !may_shrink(body, name.as_bytes(), close))
        };
        adds && body_level_statement(body, start) && open_at_end(body, at) && kept()
    })
}

/// Each local that a plain assertion of the test shows to have an item without counting them, with
/// where the assertion starts and where it reads the local in the test's body: `xs.contains(&x)` and
/// `!xs.is_subset(&ys)`.
pub(super) fn members(v: &View) -> Vec<(String, usize, usize)> {
    let mut out = vec![];
    for a in v.asserts.iter().filter(|a| PLAIN_ASSERTS.contains(&a.name.as_str())) {
        let Some(&(from, to)) = a.args.first() else { continue };
        let cond = v.first_arg(a);
        // A call or a field may give another set by the time the relation reads it.
        for set in required(&cond).into_iter().filter_map(member).filter(|set| plain_local(set)) {
            // `set` is a slice of `cond`, which is the argument without its whitespace.
            let nth = set.as_ptr() as usize - cond.as_ptr() as usize;
            if let Some(read) = (from..to).filter(|&k| !v.file.m[k].is_ascii_whitespace()).nth(nth) {
                out.push((set.to_owned(), a.at - v.t.open, read - v.t.open));
            }
        }
    }
    out
}

/// Whether the assertion `a` of the test body at `open` also passes when the collection that it checks
/// with `read` (`xs.len()`, or a local that holds the count) is empty: `assert!(xs.is_empty())`,
/// `assert_eq!(xs.len(), 0)`, `assert!(xs.len() <= 3)` and `assert!(!xs.iter().any(old))`.
pub(super) fn holds_when_empty(a: &MacroCall, body: &[u8], open: usize, read: &str) -> bool {
    let arg = |&(from, to): &(usize, usize)| norm(&body[from - open..to - open]);
    let cond = match &a.args[..] {
        [cond, ..] if PLAIN_ASSERTS.contains(&a.name.as_str()) => arg(cond),
        // A comparison as one side (`assert_eq!(xs.len() <= 3, small)`) holds or fails by the other.
        [left, right, ..] if a.name.ends_with("_eq") && [left, right].into_iter().any(|side| [read, "true", "false"].contains(&&*arg(side))) => {
            format!("{}=={}", arg(left), arg(right))
        }
        _ => return false,
    };
    let mut operands = vec![];
    boolean_operands(&cond, true, 0, &mut operands);
    let mut about = operands.into_iter().filter(|(_, _, op)| op.contains(read)).peekable();
    about.peek().is_some() && about.all(|(positive, _, op)| operand_holds_when_empty(positive, op, read))
}

/// Whether the operand `op` holds, or fails when it is not `positive`, for an empty collection. False
/// when that is not known.
fn operand_holds_when_empty(positive: bool, op: &str, read: &str) -> bool {
    let (before, after) = match (op.strip_prefix(read), op.strip_suffix(read)) {
        (Some(after), _) => ("", after),
        (None, Some(before)) => (before, ""),
        (None, None) => return false,
    };
    if !positive {
        return before.is_empty() && read.ends_with(".any(");
    }
    if read.ends_with(".is_empty()") {
        return before.is_empty() && after.is_empty();
    }
    if [".first()", ".next()", ".last()"].iter().any(|item| read.ends_with(item)) {
        return before == "None==" || matches!(after, ".is_none()" | "==None");
    }
    // A count compared with an amount of itself (`xs.len() < 2 * xs.len()`) may need an item.
    let count = plain_local(read) || read.ends_with(".len()") || read.ends_with(".count()");
    if !count || op.matches(read).count() > 1 {
        return false;
    }
    let zero = |count: Option<&str>| count.is_some_and(|count| int_literal(count) == Some(0));
    let below = after.starts_with('<') && !after.starts_with("<<");
    let at_most = below || (before.ends_with('>') && !before.ends_with(">>")) || before.ends_with(">=");
    at_most || zero(after.strip_prefix("==")) || zero(after.strip_prefix(">=")) || zero(before.strip_suffix("=="))
}

/// Whether a check of `checked` (`report.rows` of `report.rows.len()`) is about a set that was made
/// from `sources`: one of them is the same call or reads a local that `checked` reads.
pub(super) fn is_about(checked: &str, sources: &[String]) -> bool {
    let (whole, read) = (keeping_base(checked, false), locals(checked));
    // The text before a call with a turbofish is part of `checked` (`!rows::<u32>()`).
    let part = |c: char| c.is_alphanumeric() || matches!(c, '_' | '.' | ':');
    let same = |source: &str| whole.strip_suffix(source).is_some_and(|before| !before.ends_with(part));
    sources.iter().any(|source| source == checked || same(source) || locals(source).iter().any(|local| read.contains(local)))
}

/// The names in a whitespace-free expression that may be locals: not a field, a method, a call, a
/// macro or a part of a path.
fn locals(e: &str) -> Vec<&str> {
    let mut out = vec![];
    let mut at = 0;
    while at < e.len() {
        let len = e.as_bytes()[at..].iter().take_while(|&&c| is_ident(c)).count();
        if len == 0 {
            at += 1;
            continue;
        }
        let (before, name, after) = (&e.as_bytes()[..at], &e[at..at + len], &e.as_bytes()[at + len..]);
        let part = (before.ends_with(b".") && !before.ends_with(b"..")) || before.ends_with(b"::");
        if plain_local(name) && !part && !matches!(after.first(), Some(b'(' | b'!')) && !after.starts_with(b"::") {
            // `&mut doc` has no space here.
            out.push(name.strip_prefix("mut").filter(|rest| before.ends_with(b"&") && !rest.is_empty()).unwrap_or(name));
        }
        at += len;
    }
    out
}

/// Whether the statement at `at` runs whenever the test reaches the end of `body` and reads the
/// test's own `name`: a statement of the test body, or one of a `for` loop over a list that the test
/// writes (`for id in [1, 2] { assert!(xs.contains(&id)); }`). A loop that names `name` or may leave
/// a pass before the statement does not count.
pub(super) fn always_runs(body: &[u8], at: usize, name: &str) -> bool {
    body_level_statement(body, at)
        || words(body, b"for", 0, at).into_iter().any(|keyword| {
            let Some(&inside) = words(body, b"in", keyword + 3, at).first() else { return false };
            let Some((open, close)) = loop_body(body, inside + 2).filter(|&(open, close)| open < at && at < close) else { return false };
            // The list and the assertion can both contain exits.
            let end = statement_end(body, at);
            let leaves = [&b"break"[..], b"continue", b"return"].iter().any(|exit| !words(body, exit, keyword, end).is_empty());
            body_level_statement(body, keyword)
                && literal_source_yields(&body[keyword..open]) == Some(true)
                // A `#[cfg(…)]` may remove an item of the list.
                && !contains(norm(&body[keyword..open]).as_bytes(), b"#[")
                && body_level_statement(&body[open + 1..close], at - open - 1)
                && words(body, name.as_bytes(), keyword, at).is_empty()
                && !leaves
        })
}

/// Whether `name` is the same local at `a` and at `b`: a loop variable or a second `let` is another
/// one.
pub(super) fn same_local(body: &[u8], name: &str, a: usize, b: usize) -> bool {
    let bound = |at: usize| binders(body).let_at(name.as_bytes(), at, &|_| true).max(inner_binding(body, name, at));
    bound(a) == bound(b)
}

/// The operands of `cond` that all hold when it does: none when `||` joins them.
fn required(cond: &str) -> Vec<&str> {
    if cond.starts_with('(') && matching(cond.as_bytes(), 0) == Some(cond.len() - 1) {
        return required(&cond[1..cond.len() - 1]);
    }
    if !top_level_at(cond, "||").is_empty() {
        return vec![];
    }
    match top_level_at(cond, "&&").first() {
        Some(&at) => [required(&cond[..at]), required(&cond[at + 2..])].concat(),
        None => vec![cond],
    }
}

/// The collection that has an item when the whole operand `op` holds.
fn member(op: &str) -> Option<&str> {
    if let Some(negated) = op.strip_prefix('!') {
        let negated = bare(negated);
        return relation(negated).map(|(_, set)| set);
    }
    let method = ".contains(";
    let at = *top_level_at(op, method).last()?;
    let whole = matching(op.as_bytes(), at + method.len() - 1) == Some(op.len() - 1);
    whole.then(|| bare(&op[..at]))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "all-unguarded").collect()
    }

    /// The lines of the hits in a test whose body starts on line 3.
    fn in_test(body: &str) -> Vec<usize> {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.line).collect()
    }

    /// No line has a hit.
    const NONE: [usize; 0] = [];
    const SETS: &str = "let during = ids(&open);\nlet before = ids(&closed);\n";

    #[test]
    fn a_subset_that_may_be_empty_is_reported() {
        for check in [
            "assert!(during.is_subset(&before));",
            "assert!(during.is_subset(&before), \"{} rows\", during.len());",
            "assert!((&during).is_subset(&before) == true);",
            "assert!(before.is_superset(&during));",
            "assert!(before.is_superset(\n    &during,\n));",
            "prop_assert!(ready() && during.is_subset(&before));",
            "assert!(!(moved() || !during.is_subset(&before)));",
            "assert!(ids(&open).is_subset(&before));",
            "assert!(rows()[0].is_subset(&before));",
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}")), [5], "{check}");
        }
    }

    #[test]
    fn a_relation_that_needs_an_item_is_not_reported() {
        for check in [
            "assert!(!during.is_subset(&before));",
            "assert!(during.is_subset(&before) == false);",
            "assert!(!before.is_superset(&during));",
            "assert!(rows.iter().any(|r| r.is_subset(&before)));",
            "let inside = rows.iter().filter(|r| r.is_subset(&before)).count();\nassert_eq!(inside, 2);",
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}")), NONE, "{check}");
        }
    }

    #[test]
    fn a_check_of_the_set_guards_it_and_no_other() {
        for guard in [
            "assert!(!during.is_empty());",
            "assert_eq!(during.len(), 2);",
            "let n = during.len();\nassert_eq!(n, 2);",
            "assert!(during.contains(&3));",
            "assert!(ready() && during.contains(\"a\"));",
            "assert!(!during.is_subset(&other));",
            "assert!(!other.is_superset(&during));",
            "assert_eq!(during, BTreeSet::from([1, 2]));",
        ] {
            let subset = format!("{SETS}{guard}\nassert!(during.is_subset(&before));");
            assert_eq!(in_test(&subset), NONE, "{guard}");
            assert_eq!(in_test(&subset.replace("during.is_subset(&before)", "before.is_superset(&during)")), NONE, "{guard} of the argument");
            let twice = format!("{subset}\nassert!(during.is_subset(&all));");
            assert_eq!(in_test(&twice), NONE, "{guard} before two relations");
            let other = subset.replace("during.is_subset(&before)", "before.is_subset(&during)");
            assert_eq!(in_test(&other).len(), 1, "{guard} of the larger set");
            let cleared = subset.replace("\nassert!(during.is_subset(&before))", "\nduring.clear();\nassert!(during.is_subset(&before))");
            assert_eq!(in_test(&cleared).len(), 1, "{guard} of a set cleared after it");
        }
        let later = format!("{SETS}assert!(during.is_subset(&before));\nassert!(during.contains(&3));");
        assert_eq!(in_test(&later), NONE, "an item checked after the relation");
        let added = later.replace("\nassert!(during.contains", "\nduring.insert(3);\nassert!(during.contains");
        assert_eq!(in_test(&added), [5], "an item added after the relation");
        let either = format!("{SETS}assert!(during.contains(&3) || ready());\nassert!(during.is_subset(&before));");
        assert_eq!(in_test(&either), [6], "an assertion that passes without the item");
        let absent = format!("{SETS}assert!(!during.contains(&3));\nassert!(during.is_subset(&before));");
        assert_eq!(in_test(&absent), [6], "an item that is not in the set");
    }

    #[test]
    fn a_check_that_may_not_run_or_reads_another_set_does_not_guard() {
        for (check, line) in [
            ("for id in &wanted { assert!(during.contains(id)); }\nassert!(during.is_subset(&before));", 6),
            ("if ready() { assert!(during.contains(&3)); }\nassert!(during.is_subset(&before));", 6),
            ("assert!(during.is_subset(&before));\nif ready() { assert!(during.contains(&3)); }", 5),
            ("assert!(during.contains(&3));\nlet during: BTreeSet<_> = other();\nassert!(during.is_subset(&before));", 7),
            ("assert_eq!(during.len(), 2);\nlet mut during: BTreeSet<_> = other();\nassert!(during.is_subset(&before));", 7),
            ("assert!(ids(&doc).contains(&3));\nclear(&mut doc);\nlet after = ids(&doc);\nassert!(after.is_subset(&before));", 8),
            ("assert!(names(\"en\").contains(\"File\"));\nassert!(names(\"de\").is_subset(&before));", 6),
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}")), [line], "{check}");
        }
        let each = "for (during, before) in cases() {\nassert!(during.contains(&3));\nassert!(during.is_subset(&before));\n}";
        assert_eq!(in_test(each), NONE, "both assertions run for each case");
        let two = format!("{SETS}assert!(rows()[0].is_subset(&before));\nassert!(during.is_subset(&before));");
        assert_eq!(in_test(&two), [5, 6], "an item of one list shows nothing about another set");
    }

    #[test]
    fn a_check_of_an_unrelated_collection_does_not_guard_the_set() {
        let subset = "assert!(during.is_subset(&before));";
        let first = "let Some(first) = other.first() else { panic!(\"empty\") };";
        for check in ["assert_eq!(report.rows.len(), 2);", "assert!(!rows().is_empty());", first] {
            assert_eq!(in_test(&format!("{SETS}{check}\n{subset}")), [6], "{check}");
            assert_eq!(in_test(&format!("{check}\nassert!(rows.iter().all(valid));")), NONE, "{check} guards `.all(…)` as before");
        }
        for check in [
            "assert_eq!(open.rows.len(), 2);",
            "assert_eq!(ids(&open).len(), 2);",
            "assert_eq!(ids(&mut open).count(), 2);",
            "assert!(during.iter().filter(valid).count() > 0);",
            "let Some(first) = during.first() else { panic!(\"empty\") };",
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}\n{subset}")), NONE, "{check}");
        }
        for (check, set) in [
            ("assert_eq!(rows().len(), 2);", "rows()"),
            ("assert_eq!(rows().iter().count(), 2);", "rows()"),
            ("assert_eq!(rows::<u32>().len(), 2);", "rows::<u32>()"),
            ("assert!(!rows::<u32>().is_empty());", "rows::<u32>()"),
            ("assert_eq!(open().rows.iter().count(), 2);", "open().rows"),
        ] {
            assert_eq!(in_test(&format!("{check}\nassert!({set}.is_subset(&before));")), NONE, "{check} reads the same value");
        }
        let other = "assert!(!other_rows().is_empty());\nassert!(rows().is_subset(&before));";
        assert_eq!(in_test(other), [4], "a call whose name ends in the other's name");
    }

    #[test]
    fn a_size_check_that_an_empty_collection_passes_does_not_guard() {
        for check in [
            "assert!(during.is_empty());",
            "assert!(true == during.is_empty());",
            "assert_eq!(during.len(), 0);",
            "assert_eq!(0, during.iter().count());",
            "assert!(during.len() <= 3);",
            "assert_eq!(during.len() <= 3, true);",
            "assert_eq!(during.iter().any(old), false);",
            "assert!(3 > during.len());",
            "assert!(during.len() >= 0usize);",
            "assert!(!during.iter().any(old));",
            "assert!(during.first().is_none());",
            "assert_eq!(during.first(), None);",
            "let n = during.len();\nassert_eq!(n, 0);",
            "assert!(ids(&open).is_empty());",
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}\nassert!(during.is_subset(&before));")).len(), 1, "{check}");
        }
        for check in [
            "assert_eq!(during.is_empty(), false);",
            "assert_ne!(during.len(), 0);",
            "assert!(!(during.len() == 0));",
            "assert!(during.len() << 1 != 0);",
            "assert!(8 >> during.len() < 8);",
            "assert!(during.len() < 2 * during.len());",
            "assert!(during.len() > 0 && during.len() <= 3);",
            "assert!(during.len() <= 3);\nassert!(!during.is_empty());",
            "assert!(during.iter().any(old));",
            "assert!(during.first().is_some());",
            "assert_eq!(during.len(), expected);",
            "assert_eq!(during.len() <= 3, small);",
            "let empty = during.is_empty();\nassert!(!empty);",
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}\nassert!(during.is_subset(&before));")), NONE, "{check}");
        }
        let all = "assert!(left.len() <= 4 && left.iter().all(small));";
        assert_eq!(in_test(all), NONE, "a limit still guards `.all(…)`, where no item can be the right answer");
        assert_eq!(in_test(&format!("{all}\nassert!(known.is_subset(&wanted));")), [4], "also beside a relation");
    }

    #[test]
    fn an_item_taken_out_inside_a_condition_does_not_guard() {
        let new = "let mut during = BTreeSet::new();\n";
        let from = "let mut during = BTreeSet::from([1]);\n";
        for test in [
            format!("{from}assert!({{ during.clear(); true }} && during.is_subset(&before));"),
            format!("{SETS}assert!(during.contains(&3) && {{ during.clear(); true }} && during.is_subset(&before));"),
            format!("{SETS}assert!(during.contains(&3) && {{ during.clear(); true }});\nassert!(during.is_subset(&before));"),
            format!("{SETS}assert_eq!(during.len(), 2);\nassert!({{ during.clear(); true }} && during.is_subset(&before));"),
            format!("{new}assert!(during.insert(1) && {{ during.clear(); true }});\nassert!(during.is_subset(&before));"),
        ] {
            assert_eq!(in_test(&test).len(), 1, "{test}");
            let without = test.replace("{ during.clear(); true }", "true");
            assert_eq!(in_test(&without), NONE, "{without}");
        }
        let read = format!("{SETS}assert!(during.is_subset(&before) && during.contains(&3));");
        assert_eq!(in_test(&read), NONE, "an item read after the relation in the same assertion");
        let added = read.replace("&& during", "&& { during.insert(3); true } && during");
        assert_eq!(in_test(&added), [5], "an item added after the relation in the same assertion");
        let borrowed = "let during = &mut ids(&open);\nassert!(before.is_superset(during) && during.contains(&3));";
        assert_eq!(in_test(borrowed), NONE, "a relation that reads the set through a `&mut` local");
        let taken = borrowed.replace("&& during", "&& take(during) && during");
        assert_eq!(in_test(&taken), [4], "a call that may change the set through a `&mut` local");
        let again = format!("{from}assert!({{ during = ids(); true }} && during.contains(&3) && during.is_subset(&before));");
        assert_eq!(in_test(&again), NONE, "an item read after the set is replaced");
    }

    #[test]
    fn a_check_in_a_loop_over_a_written_list_guards_the_set() {
        let each = "for id in [1, 2] {\nassert!(during.contains(&id));\n}\n";
        let subset = "assert!(during.is_subset(&before));";
        assert_eq!(in_test(&format!("{SETS}{each}{subset}")), NONE);
        assert_eq!(in_test(&format!("{SETS}{subset}\n{each}")), NONE, "a loop after the relation");
        for (from, to) in [
            ("[1, 2]", "[]"),
            ("[1, 2]", "ids()"),
            ("[1, 2]", "[if skip() { return; } else { 1 }]"),
            ("[1, 2]", "[#[cfg(unix)] 1]"),
            ("[1, 2]", "[# [cfg(unix)] 1]"),
            ("for id in [1, 2] {\n", "for id in [1, 2] { if skip(id) { continue; }\n"),
            ("assert!(during.contains(&id));", "assert!(during.contains(&{ if skip(id) { continue; } id }));"),
            ("for id in [1, 2] {\n", "for id in [1, 2] { let during = other(id);\n"),
            ("for id in [1, 2] {\nassert!(during.contains(&id));", "for during in [one(), two()] {\nassert!(during.contains(&3));"),
            ("assert!(during.contains(&id));", "if ready(id) { assert!(during.contains(&id)); }"),
            (each, "if ready() { for id in [1, 2] { assert!(during.contains(&id)); } }\n"),
        ] {
            let changed = each.replace(from, to);
            assert_ne!(changed, each, "{from} is in the loop");
            assert_eq!(in_test(&format!("{SETS}{changed}{subset}")).len(), 1, "{to}");
        }
        let left = format!("{SETS}{subset}\nif skip() {{ return; }}\n{each}");
        assert_eq!(in_test(&left), [5], "a test that may end before the loop");
        let results = format!("{SETS}for during in results() {{\n{subset}\n}}\n{each}");
        assert_eq!(in_test(&results), [6], "a loop variable with the name of the checked set");
        let block = format!("{SETS}{{\nlet during = other();\n{subset}\n}}\nassert!(during.contains(&3));");
        assert_eq!(in_test(&block), [7], "a local of a block with the name of the checked set");
    }

    #[test]
    fn a_relation_compared_with_another_value_is_not_read() {
        for (check, lines) in [
            ("assert!(expected == during.is_subset(&before));", &[][..]),
            ("assert!(during.is_subset(&before) != expected);", &[]),
            ("assert!(true == during.is_subset(&before));", &[5]),
            ("assert!(!during.is_empty() && true == during.is_subset(&before));", &[]),
            ("assert!(true == !during.is_subset(&before));", &[]),
            ("assert!(true == !before.is_superset(&during));", &[]),
            ("assert!((during.is_subset(&before)) == true);", &[5]),
            ("assert!((before.is_superset(&during)) == true);", &[5]),
        ] {
            assert_eq!(in_test(&format!("{SETS}{check}")), lines, "{check}");
        }
    }

    #[test]
    fn a_relation_leaves_the_checks_of_other_collections_as_they_are() {
        let read = "let sets = groups();\nassert!(!shown.is_subset(&sets[0]));\nassert!(sets.iter().all(valid));";
        assert_eq!(in_test(read), NONE, "the index fails for an empty list");
        assert_eq!(in_test(&read.replace("&sets[0]", "&known")), [5], "no index");
    }

    #[test]
    fn a_check_of_the_list_that_the_set_was_made_from_guards_it() {
        let src = "let list = rows();\nassert_eq!(list.len(), 2);\nlet during: BTreeSet<_> = list.iter().map(id).collect();\nassert!(during.is_subset(&before));";
        assert_eq!(in_test(src), NONE);
        assert_eq!(in_test(&src.replace("let during", "let mut during")), NONE, "a set that may still grow");
        let unnamed = src.replace("during.is_subset", "list.iter().copied().collect::<BTreeSet<_>>().is_subset");
        assert_eq!(in_test(&unnamed), NONE, "a set without a name");
        assert_eq!(in_test(&unnamed.replace(".copied()", ".flatten()")), [6], "a set without a name whose steps may drop every item");
        assert_eq!(in_test(&src.replace(".map(id)", ".filter(valid)")), [6], "a step that may drop every item");
        assert_eq!(in_test(&src.replace("list.iter()", "other.iter()")), [6], "a set made from another list");
        let built = src.replace("list.iter().map(id).collect()", "BTreeSet::from_iter(list.iter().map(id))");
        assert_eq!(in_test(&built), NONE, "a set built from the list");
        assert_eq!(in_test(&built.replace(".map(id)", ".filter(valid)")), [6], "a set built from some items of the list");
        let pinned = "let got = r.items().iter().copied().collect::<Vec<_>>();\nassert_eq!(got, [1, 2]);\nassert!(r.items().is_subset(&before));";
        assert_eq!(in_test(pinned), NONE, "a call whose items an equality lists");
        assert_eq!(in_test(&pinned.replace("[1, 2]", "[]")), [5], "a call that an equality shows to be empty");
        let grown = "let mut list = vec![];\nlet during: BTreeSet<_> = list.iter().map(id).collect();\nlist.push(1);\nassert_eq!(list.len(), 1);\nassert!(during.is_subset(&before));";
        assert_eq!(in_test(grown), [7], "a list that has its items after the set was made");
    }

    #[test]
    fn a_set_with_an_item_that_the_test_writes_is_not_reported() {
        for set in [
            "let want = BTreeSet::from([\"a\", \"b\"]);",
            "let want = std::collections::HashSet::<u32>::from([1]);",
            "let want = BTreeSet::from_iter([1, 2]);",
            "let want = BTreeSet::from([#[cfg(unix)] 1, 2]);",
            "let want = BTreeSet::from([#[cfg(test)] 1]);",
            "let want = BTreeSet::from([#[cfg(all())] 1]);",
            "let want = BTreeSet::from([#[cfg(unix)] 1, #[cfg(not(unix))] 2]);",
            "let want: BTreeSet<u32> = [1, 2].into();",
            "let want: HashSet<_> = [\"a\"].into_iter().map(str::to_owned).collect();",
            "let list = [1, 2];\nlet want: BTreeSet<_> = list.iter().copied().collect();",
            "let mut want = BTreeSet::new();\nwant.insert(id);",
            "let mut want = BTreeSet::new();\nassert!(want.insert(id));",
            // The message runs only when the assertion has failed.
            "let mut want = BTreeSet::new();\nassert!(want.insert(id), \"{:?}\", std::mem::take(&mut want));",
            "let mut want = BTreeSet::from([1]);\nassert!(ready(), \"{:?}\", std::mem::take(&mut want));",
            "let mut want = BTreeSet::new();\nwant.extend([1, 2]);",
        ] {
            assert_eq!(in_test(&format!("{set}\nassert!(want.is_subset(&shown));")), NONE, "{set}");
            assert_eq!(in_test(&format!("{set}\nassert!(shown.is_superset(&want));")), NONE, "{set} as the argument");
            assert_eq!(in_test(&format!("{set}\nwant.clear();\nassert!(want.is_subset(&shown));")).len(), 1, "{set} then cleared");
        }
        assert_eq!(in_test("assert!(shown.is_superset(&BTreeSet::from([1, 2])));"), NONE, "a set written in the assertion");
        for set in [
            "let want: BTreeSet<u32> = BTreeSet::from([]);",
            "let want = BTreeSet::from(list());",
            "let want: BTreeSet<u32> = BTreeSet::from_iter([#[cfg(any())] 1]);",
            "let want: BTreeSet<u32> = BTreeSet::from([# [cfg(unix)] 1]);",
            "let mut want = BTreeSet::new();\nif ready() {\nwant.insert(id);\n}",
            "let mut want = BTreeSet::new();\nfor id in ids() {\nwant.insert(id);\n}",
            "let mut want = BTreeSet::new();\nwant.extend(ids());",
        ] {
            assert_eq!(in_test(&format!("{set}\nassert!(want.is_subset(&shown));")).len(), 1, "{set}");
        }
    }

    #[test]
    fn a_change_anywhere_in_the_test_fails_the_check_until_it_has_a_reason() {
        let src = "#[test]\nfn t() {\n    let during = ids();\n    assert!(during.is_subset(&before));\n}\n";
        let found = hits(src);
        assert_eq!(found.len(), 1);
        assert!(touches(&found[0], Some(&[3].into())), "the line that makes the set");
        assert!(finish(&found, 0, 1, "base").is_err());
        let allowed = src.replace("    assert!", "    // test-lint: allow all-unguarded no row is a valid answer\n    assert!");
        assert_eq!(hits(&allowed).len(), 0, "an allow with a reason");
    }
}
