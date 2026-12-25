//! The `last-by-name` rule: a test takes the last control of a name from an accessibility tree, as if
//! the tree listed the controls in the order in which they are drawn.
//!
//! `named(&tree).into_iter().rfind(|(label, _)| label == "Continue")` is meant to find the button of the
//! dialog on top and not the one that the dialog covers. egui keeps the nodes of a tree in a hash map
//! and lists them in the order of the map, so when two controls have the name, the test takes either of
//! them. It has to look for the control among the nodes inside the dialog, or keep the controls of the
//! name in a local and assert that there is one (`assert_eq!(found.len(), 1)`).
//!
//! The rule reads the `rfind`, `rposition`, `last()`, `next_back()` and `pop()` of test code, and a
//! `rev()` with a `find`, a `find_map`, a `position` or a `next` after it. It reports one on a list that
//! still has the order of the tree, itself or through a local:
//!
//! - the `nodes` of a tree, when a closure compares `label()` with a name, or
//! - what a function of the file makes from the labels of the `nodes`, when the function compares
//!   `label()` or a closure compares the name.
//!
//! These are not reported:
//!
//! - A pick by place or size, such as `max_by` with the area of the control, and a list that the test or
//!   the function sorts or collects into a `BTreeMap`.
//! - A function that goes from one control to its `children()`, and a loop that takes all of the items.
//! - The last entry of another list, such as the undo history, the frames, or the children of one control.
//! - A list whose length the test asserts to be 1, outside an `if` or a loop that ends before the pick,
//!   and a pick in an `if` that asks for this length.
//! - `find` and `next()`, which take the first node: they do not say that the test expects several.

use super::flow::{Callable, Source, Span, callables, called, locals, path_start, receiver, source, unborrowed};
use super::{
    File, Hit, Rule, block_close, calls_at, contains, enclosing_open, in_regions, is_ident, matching, norm, skip_turbofish, skip_ws, split_args,
    statement_start, words,
};

/// The methods that take the last item.
const LAST: &[&str] = &["rfind", "rposition", "last", "next_back", "pop"];

/// The methods that take one item after a `rev()`.
const PICKS: &[&str] = &["find", "find_map", "position", "next"];

/// The methods that give the items of a list in its order, or in the reverse one.
const KEEPS: &[&str] = &["iter", "iter_mut", "into_iter", "filter", "filter_map", "map", "rev", "copied", "cloned", "clone", "enumerate", "collect"];

/// How many locals a list is followed through.
const STEPS: usize = 4;

/// A list in the order of the nodes of a tree.
struct Listed {
    /// The code that chooses from the nodes.
    code: Vec<Span>,
    /// What a function gives: whether it compares the label. `None` for the nodes themselves.
    given: Option<bool>,
    /// The code that can put the list in an order or make sure that it has one control: from the `let` of a
    /// local to its use, and the function that gives the list.
    checks: Vec<Span>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"nodes") || !contains(m, b"label") {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !method || !in_regions(&file.regions, at) || !(LAST.contains(&name.as_str()) || name == "rev") {
            continue;
        }
        let Some(end) = picked(m, at, &name) else { continue };
        let list = receiver(m, at);
        // `while let Some(id) = stack.pop()` takes all of them.
        if m[skip_ws(m, statement_start(m, 0, list.0))..].starts_with(b"while let") {
            continue;
        }
        let Some(Listed { mut code, given, checks }) = listed(file, &all, list, 0) else { continue };
        code.push((at, end));
        let by_name = match given {
            None => code.iter().any(|&span| compares_a_label(m, span)),
            Some(compares) => compares || code.iter().any(|&span| compares_a_name(m, span)),
        };
        if !by_name {
            continue;
        }
        let note = format!("`{name}` takes one of the controls of a name, and the tree lists them in no order");
        let mut hit = file.hit(at, Rule::LastByName, file.test_at(at), note);
        (hit.first, hit.last) = (file.lines.of(list.0), file.lines.of(end - 1));
        // An `assert_eq!(found.len(), 1)` that becomes a 2, or a sort that is removed, does not change the pick.
        hit.gates.extend(checks.into_iter().flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to)));
        hits.push(hit);
    }
    hits
}

/// Where the call that takes one item ends: the call of `name` at `at`, or the one after a `rev()`.
fn picked(m: &[u8], at: usize, name: &str) -> Option<usize> {
    let end = |at: usize| {
        let len = m[at..].iter().take_while(|&&c| is_ident(c)).count();
        matching(m, skip_turbofish(m, skip_ws(m, at + len))).map(|close| close + 1)
    };
    let mut close = end(at)?;
    if name != "rev" {
        return Some(close);
    }
    loop {
        let dot = skip_ws(m, close);
        let next = skip_ws(m, dot + 1);
        let len = m.get(next..).filter(|_| m[dot] == b'.')?.iter().take_while(|&&c| is_ident(c)).count();
        let name = std::str::from_utf8(&m[next..next + len]).ok()?;
        close = end(next)?;
        if PICKS.contains(&name) {
            return Some(close);
        }
        if !KEEPS.contains(&name) {
            return None;
        }
    }
}

/// The list that `span` gives, when it has the order of the nodes of a tree: `tree.nodes.iter()`,
/// `named(&tree)`, or a local with one of them.
fn listed(file: &File, all: &[Callable], span: Span, steps: usize) -> Option<Listed> {
    let m = &file.m;
    let (from, to) = unborrowed(m, span);
    // Not in an argument or a closure.
    let outer = |at: usize| enclosing_open(m, at).is_none_or(|open| open < from);
    let calls: Vec<_> = calls_at(m, from, to).into_iter().filter(|(at, ..)| outer(*at)).collect();
    let keeps = |after: usize| calls.iter().all(|(at, name, method)| !method || *at < after || KEEPS.contains(&name.as_str()));
    let is_field = |at: usize| m.get(skip_ws(m, at + "nodes".len())) != Some(&b'(');
    // `let nodes = modal_nodes(&frame);` can be another list.
    let own = locals(m, (from, to)).into_iter().next().filter(|(at, _)| *at == from);
    let value = own.as_ref().and_then(|(at, name)| match source(m, all, name, *at) {
        Some(Source::Let(value)) => Some(value),
        _ => None,
    });
    let nodes = words(m, b"nodes", from, to).into_iter().rfind(|&at| outer(at) && is_field(at) && (at != from || value.is_none()));
    if ordered(m, (from, to)) {
        return None;
    }
    if let Some(at) = nodes {
        return keeps(at).then(|| Listed { code: vec![(at, to)], given: None, checks: vec![] });
    }
    if !keeps(from) || steps > STEPS {
        return None;
    }
    if let Some((_, name)) = own {
        let value = value.filter(|value| !ordered(m, (statement_start(m, 0, value.0), value.1)))?;
        let between = Some((value.1, from)).filter(|(end, from)| end <= from)?;
        let sorts = |at: usize| norm(&m[at + name.len()..from]).starts_with(".sort");
        if words(m, name.as_bytes(), between.0, between.1).into_iter().any(sorts) || has_one(m, &name, between) {
            return None;
        }
        let mut list = listed(file, all, value, steps + 1)?;
        list.code.push((from, to));
        list.checks.push((skip_ws(m, statement_start(m, 0, value.0)), from));
        return Some(list);
    }
    let (at, name, _) = calls.iter().find(|(at, _, method)| !method && path_start(m, *at) == from)?;
    let (given, function) = called(file, all, name, *at).into_iter().find_map(|own| {
        let Callable { body, span, .. } = &all[own];
        let methods = calls_at(m, body.0, body.1);
        let has = |own: &str| methods.iter().any(|(_, name, method)| *method && name == own);
        // A walk from one control to its children has an order.
        let own_order = has("children") || methods.iter().any(|(_, name, method)| *method && name.starts_with("sort")) || ordered(m, *span);
        (has("label") && !own_order && !words(m, b"nodes", body.0, body.1).is_empty()).then(|| (compares_a_label(m, *body), *span))
    })?;
    Some(Listed { code: vec![(from, to)], given: Some(given), checks: vec![function] })
}

/// Whether the test only gets from `from` to `to` when the list `name` has the length 1: after an
/// `assert_eq!(name.len(), 1)` or an `assert!(name.len() == 1 && other)`, or in an `if name.len() == 1`.
fn has_one(m: &[u8], name: &str, (from, to): Span) -> bool {
    let len = format!("{name}.len()");
    let one = |a: &str, b: &str| a == len && b == "1" || a == "1" && b == len;
    let needs_one = |all: &str| !all.contains("||") && all.split("&&").any(|part| part.split_once("==").is_some_and(|(a, b)| one(a, b)));
    // Whether the code before `end` is an `if` with the length, also as `let last = if …` and `_ if … =>`.
    let after_if = |end: usize| {
        let head = m[..end].trim_ascii_end();
        let head = head.strip_suffix(b"=>").unwrap_or(head);
        words(m, b"if", statement_start(m, 0, end), head.len()).last().is_some_and(|&at| needs_one(&norm(&head[at + "if".len()..])))
    };
    let mut blocks = std::iter::successors(enclosing_open(m, to), |&open| enclosing_open(m, open)).take_while(|&open| open > from);
    // `if name.len() == 1 && name.last()…`, or the value of a `match` arm.
    let before = m[..to].trim_ascii_end();
    if (before.ends_with(b"&&") || before.ends_with(b"=>")) && after_if(to) || blocks.any(|open| m[open] == b'{' && after_if(open)) {
        return true;
    }
    let asserts = calls_at(m, from, to).into_iter().filter(|(_, call, _)| matches!(call.as_str(), "assert!" | "assert_eq!"));
    asserts.filter(|(at, ..)| block_close(m, *at) >= to).any(|(at, call, _)| {
        let open = skip_ws(m, skip_ws(m, at + call.len() - 1) + 1);
        let args = matching(m, open).map_or(vec![], |close| split_args(m, open + 1, close));
        let args: Vec<_> = args.into_iter().map(|(from, to)| norm(&m[from..to])).collect();
        match (call.as_str(), args.as_slice()) {
            ("assert_eq!", [a, b, ..]) => one(a, b),
            ("assert!", [all, ..]) => needs_one(all),
            _ => false,
        }
    })
}

/// Whether the code puts the items in an order: `collect::<BTreeMap<_, _>>()`.
fn ordered(m: &[u8], (from, to): Span) -> bool {
    [&b"BTreeMap"[..], b"BTreeSet", b"BinaryHeap"].iter().any(|kind| !words(m, kind, from, to).is_empty())
}

/// Whether `span` compares a `label()` with a name: `n.label() == Some(name)`, `Some(name) == n.label()`
/// or `n.label().is_some_and(|label| label == name)`.
fn compares_a_label(m: &[u8], (from, to): Span) -> bool {
    calls_at(m, from, to).into_iter().filter(|(_, name, method)| *method && name == "label").any(|(at, ..)| {
        if m[..receiver(m, at).0].trim_ascii_end().ends_with(b"==") {
            return true;
        }
        // To the end of the condition or of the expression that has the label.
        let mut end = at;
        while end < to && !matches!(m[end], b')' | b']' | b'}' | b';' | b',') && !m[end..].starts_with(b"&&") && !m[end..].starts_with(b"||") {
            end = matching(m, end).map_or(end, |close| close.min(to)) + 1;
        }
        contains(&m[at..end.min(to)], b"==")
    })
}

/// Whether `span` compares a text or a local whose name says that it is one: `label == "Continue"`,
/// `*title == name`.
fn compares_a_name(m: &[u8], (from, to): Span) -> bool {
    let text = |word: &[u8]| [&b"label"[..], b"name", b"title"].iter().any(|own| contains(word, own));
    (from..to.saturating_sub(1)).filter(|&at| &m[at..at + 2] == b"==").any(|at| {
        let before = m[from..at].trim_ascii_end();
        let after = m[at + 2..to].trim_ascii_start();
        let after = after.strip_prefix(b"*").or_else(|| after.strip_prefix(b"&")).unwrap_or(after);
        let last = before.iter().rev().take_while(|&&c| is_ident(c)).count();
        let first = after.iter().take_while(|&&c| is_ident(c)).count();
        before.ends_with(b"\"") || after.starts_with(b"\"") || text(&before[before.len() - last..]) || text(&after[..first])
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    const NAMED: &str = "fn named(tree: &TreeUpdate) -> Vec<(String, Pos2)> {\ntree.nodes.iter().filter_map(|(_, n)| Some((n.label()?.to_owned(), center(n)?))).collect()\n}\n";
    const OF: &str = "fn of<'a>(nodes: &'a [Node], name: &str) -> Vec<&'a Node> {\nnodes.iter().filter(|n| n.label() == Some(name)).collect()\n}\n";
    const SORTED: &str = "fn cells(nodes: &[Node], name: &str) -> Vec<Rect> {\nlet mut found: Vec<_> = nodes.iter().filter(|n| n.label() == Some(name)).filter_map(bounds).collect();\nfound.sort_by(|a, b| a.top().total_cmp(&b.top()));\nfound\n}\n";
    const UNDER: &str = "fn under(nodes: &[(NodeId, Node)], root: NodeId) -> Vec<(String, Rect)> {\nlet node = find(nodes, root);\nlet mut found = vec![(node.label().unwrap_or_default().to_owned(), rect(node))];\nfound.extend(node.children().iter().flat_map(|id| under(nodes, *id)));\nfound\n}\n";

    fn hits(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "last-by-name").collect()
    }

    /// The hits in a test with the body `body`.
    fn in_test(body: &str) -> usize {
        hits("crates/x/src/tests.rs", &format!("{NAMED}{OF}{SORTED}{UNDER}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn the_last_control_of_a_name_is_reported() {
        for body in [
            "let found = named(&tree).into_iter().rfind(|(label, _)| label == name);",
            "let found = named(&tree).into_iter().rfind(|(own, _)| own == \"Continue\");",
            "let names = named(&tree);\nlet found = names.iter().rfind(|(label, _)| label == name);",
            "let found = tree.nodes.iter().rfind(|(_, n)| n.label() == Some(name)).unwrap();",
            "let found = self.tree.as_ref().unwrap().nodes.iter().rfind(|(_, n)| n.label() == Some(name)).unwrap();",
            "let found = tree.nodes.iter().rfind(|(_, n)| n.label().is_some_and(|label| label == name));",
            "let found = nodes.iter().rfind(|(_, n)| Some(name) == n.label());",
            "let found = nodes.iter().rposition(|(_, n)| n.label() == Some(name));",
            "let found = nodes.iter().filter(|(_, n)| n.label() == Some(name)).last();",
            "let found = nodes\n.iter()\n.filter(|(_, n)| n.label() == Some(name))\n.next_back();",
            "let mut found: Vec<_> = nodes.iter().filter(|(_, n)| n.label() == Some(name)).collect();\ncheck(found.pop());",
            "let found = nodes.iter().rev().filter(|(_, n)| n.role() == role && n.label() == Some(name)).find_map(|(_, n)| n.bounds());",
            "let found = nodes.iter().rev().find(|(_, n)| n.label() == Some(name));",
            "let nodes = &self.tree.as_ref().unwrap().nodes;\nlet found = nodes.iter().rfind(|(_, n)| n.label() == Some(name));",
            "let found = of(&nodes, \"Continue\").into_iter().last().unwrap();",
            "let found = of(&nodes, \"Continue\").pop().unwrap();",
            // No assertion that there is one.
            "let found = of(&nodes, name);\nassert_eq!(found.len(), 10);\nlet found = found.last();",
            "let found = of(&nodes, name);\nassert!(found.len() == 12);\nlet found = found.last();",
            "let found = of(&nodes, name);\nassert_eq!(11, found.len());\nlet found = found.last();",
            "let found = of(&nodes, name);\nlet unique = found.len() == 1;\nlet found = found.last();",
            "let found = of(&nodes, name);\nassert!(found.len() == 1 || covered);\nlet found = found.last();",
            "let found = of(&nodes, name);\nif alone {\nassert_eq!(found.len(), 1);\n}\nlet found = found.last();",
            "let found = of(&nodes, name);\nif found.len() == 1 {\nskip();\n} else {\ncheck(found.last());\n}",
            "let found = of(&nodes, name);\nlet only = match place {\nPlace::Top if found.len() == 1 => None,\n_ => found.last(),\n};",
            "let found = of(&nodes, name);\nassert_eq!(unfound.len(), 1);\nunfound.sort();\nlet found = found.last();",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn other_picks_and_other_lists_are_not_reported() {
        for body in [
            // The first one, and one by its place or size.
            "let found = nodes.iter().find(|(_, n)| n.label() == Some(name));",
            "let found = of(nodes, name).into_iter().max_by(|a, b| a.area().total_cmp(&b.area()));",
            "let found = named(&tree).into_iter().filter(|(_, at)| at.x == left).last();",
            "let found = cells(&nodes, name).pop();",
            "let mut found = of(&nodes, name);\nfound.sort_by(|a, b| a.top().total_cmp(&b.top()));\nlet found = found.last();",
            "let nodes = modal_nodes(&frame);\nlet found = nodes.iter().rfind(|n| n.label() == Some(name));",
            "let mut nodes = tree.nodes;\nnodes.sort_by_key(top);\nlet found = nodes.iter().rfind(|(_, n)| n.label() == Some(name));",
            "let rows: BTreeMap<i64, NodeId> = nodes.iter().filter(|(_, n)| n.label() == Some(name)).map(top).collect();\nlet lowest = rows.iter().next_back();",
            "let found = under(&nodes, dialog).into_iter().rfind(|(label, _)| label == name);",
            // The only one.
            "let found = of(&nodes, name);\nassert_eq!(found.len(), 1);\nlet found = found.last();",
            "let found = of(&nodes, name);\nassert_eq!(1, found.len(), \"{name}\");\nlet found = found.last();",
            "let found = of(&nodes, name);\nassert!(shown && found.len() == 1, \"{name}\");\nif shown {\ncheck(found.last());\n}",
            "let found = of(&nodes, name);\nif found.len() == 1 {\ncheck(found.last());\n}",
            "let found = of(&nodes, name);\nlet only = if found.len() == 1 { found.last() } else { None };",
            "let found = of(&nodes, name);\nif found.len() == 1 && found.last().unwrap().visible {\nskip();\n}",
            "let found = of(&nodes, name);\nlet only = match place {\nPlace::Top => None,\n_ if found.len() == 1 => found.last(),\n_ => None,\n};",
            "let found = of(&nodes, name);\nif covered {\nskip();\n} else if shown && found.len() == 1 {\ncheck(found.last());\n}",
            // All of them.
            "let mut stack: Vec<_> = nodes.iter().filter(|(_, n)| n.label() == Some(name)).collect();\nwhile let Some(id) = stack.pop() {\ncheck(id);\n}",
            "let found: Vec<_> = nodes.iter().rev().filter(|(_, n)| n.label() == Some(name)).collect();",
            // No name.
            "let found = nodes.iter().rfind(|(_, n)| n.role() == Role::Button);",
            "let found = nodes.iter().rfind(|(_, n)| n.label().is_some() && n.role() == role);",
            "let found = nodes.iter().rfind(|(id, _)| *id == focus);",
            "let found = named(&tree).into_iter().last();",
            "let found = nodes.iter().filter_map(|(_, n)| Some((n.label()?, n.role() == role))).last();",
            // Lists with an order of their own.
            "let step = history.undo.iter().rfind(|step| step.label() == name);",
            "let step = steps(&nodes).into_iter().rfind(|step| step.name == name);",
            "let line = text.lines().rfind(|line| *line == name);",
            "let row = nodes.iter().find(|(_, n)| n.label() == Some(name)).unwrap().1.children().iter().last();",
            "let newest = updates.iter().rev().find_map(|u| u.nodes.iter().find(|(_, n)| n.label() == Some(name)));",
            "let newest = trees.last().and_then(|tree| of(&tree.nodes, name).into_iter().next());",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        let shipped = "fn find(nodes: &[Node], name: &str) -> Option<&Node> {\nnodes.iter().rfind(|n| n.label() == Some(name))\n}\n";
        assert!(hits("crates/x/src/lib.rs", shipped).is_empty(), "code that ships");
        assert_eq!(hits("crates/x/src/tests.rs", shipped).len(), 1);
    }

    #[test]
    fn a_change_of_what_makes_the_control_the_only_one_counts() {
        // The function on lines 1 to 3, the list on line 7, the length on line 8 and the pick on line 9.
        let test = |check: &str| format!("{OF}#[test]\nfn t() {{\nlet nodes = settle();\nlet found = of(&nodes, name);\n{check}\n}}\n");
        for (only, several) in [
            (
                "assert_eq!(found.len(), 1);\nlet last = found.last();\ncheck(last);",
                "assert_eq!(found.len(), 2);\nlet last = found.last();\ncheck(last);",
            ),
            ("if found.len() == 1 {\nlet last = found.last();\ncheck(last);\n}", "if found.len() == 2 {\nlet last = found.last();\ncheck(last);\n}"),
        ] {
            assert!(hits("crates/x/src/tests.rs", &test(only)).is_empty(), "{only}");
            let found = hits("crates/x/src/tests.rs", &test(several));
            assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [9], "{several}");
            for (line, touched) in [(2, true), (4, false), (6, false), (7, true), (8, true), (9, true), (10, false)] {
                assert_eq!(touches(&found[0], Some(&[line].into())), touched, "{several}, line {line}");
            }
        }
    }

    #[test]
    fn the_hit_is_the_chain_and_takes_a_reason() {
        let src = format!(
            "{NAMED}#[test]\nfn t() {{\nlet tree = settle();\nlet found = named(&tree)\n.into_iter()\n.rfind(|(label, _)| {{\nlabel == name\n}})\n.unwrap();\ncheck(found);\n}}\n"
        );
        let found = hits("crates/x/src/tests.rs", &src);
        let shown: Vec<_> = found.iter().map(|h| (h.first, h.line, h.last, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(7, 9, 11, "t", "`rfind` takes one of the controls of a name, and the tree lists them in no order")]);
        assert!(touches(&found[0], Some(&[7].into())) && !touches(&found[0], Some(&[6].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[last-by-name]") && failed.contains("last-by-name: look for the control among"), "{failed}");
        let allowed = src.replace(".rfind", "// test-lint: allow last-by-name both controls do the same\n.rfind");
        assert_ne!(src, allowed);
        assert!(hits("crates/x/src/tests.rs", &allowed).is_empty());
    }
}
