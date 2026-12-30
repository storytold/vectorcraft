//! The `member-id` rule: a member of evaluated art that is told from the others by the id of the group it
//! is in.
//!
//! What an effect makes of an object has the id of that object, so code that reads evaluated art looks for
//! `members.iter().filter(|c| c.id == group.id)`. Every object that a live object makes, such as a step of
//! a blend, has the id 0, and so has each object in it. All the members of such a group then pass for what
//! the effect made.
//!
//! In the code of `crates/effects` and `crates/render/src/fx` that ships, the rule reports a closure that a
//! method such as `filter`, `find`, `any` or `all` runs on the members of an object, when the closure
//! compares the field `id` of a member with an id from outside it, whatever the name of that one is. The
//! members are what is called on: an expression with `children`, `children_mut` or `members` in it.
//!
//! It does not report a function that has `NodeId(0)` in it, which looks at that id, or a closure in such a
//! function. Nor does it report a comparison with an id that is written out.

use std::cell::OnceCell;

use super::flow::{Callable, Span, arguments, binding, callables, locals, place_end, receiver};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, find_all, is_ident, matching, norm, skip_ws, words};

/// The methods that run a closure on each member.
const METHODS: [&str; 10] = ["filter", "find", "any", "all", "position", "rposition", "retain", "retain_mut", "partition", "skip_while"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let read = ["crates/effects/src/", "crates/render/src/fx/"].iter().any(|dir| file.path.starts_with(dir));
    if !read || !contains(&file.m, b".id") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = OnceCell::new();
    let mut hits: Vec<Hit> = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !method || !METHODS.contains(&name.as_str()) || !has_members(m, receiver(m, at)) {
            continue;
        }
        let all = all.get_or_init(|| callables(m));
        let compared = arguments(m, at).into_iter().find_map(|argument| compared_id(m, all, argument));
        let Some((id_at, other)) = compared else { continue };
        if function_around(m, all, at).is_some_and(|text| text.contains("NodeId(0)")) {
            continue;
        }
        let note = format!("tells a member by its id, `{other}`, which is 0 for every object that a live object makes");
        let mut hit = file.hit(id_at, Rule::MemberId, "", note);
        // `map` that becomes `filter` starts to select, with the same comparison in it.
        hit.gates.extend(file.lines.of(at)..hit.line);
        hits.push(hit);
    }
    hits
}

/// Whether the expression reads the members of an object.
fn has_members(m: &[u8], (from, to): Span) -> bool {
    [&b"children"[..], b"children_mut", b"members"].iter().any(|word| !words(m, word, from, to).is_empty())
}

/// The text of the innermost function around `at`, with the closures in it.
fn function_around(m: &[u8], all: &[Callable], at: usize) -> Option<String> {
    let around = all.iter().filter(|c| c.scope.is_none() && c.body.0 <= at && at <= c.body.1);
    around.max_by_key(|c| c.body.0).map(|c| norm(&m[c.span.0..c.span.1]))
}

/// Where the closure `argument` compares the `id` field of its parameter with an id from outside, and that id.
fn compared_id(m: &[u8], all: &[Callable], (from, to): Span) -> Option<(usize, String)> {
    let start = skip_ws(m, from);
    let start = if m[start.min(to)..to].starts_with(b"move") { skip_ws(m, start + "move".len()) } else { start };
    if start >= to || m[start] != b'|' {
        return None;
    }
    let close = start + 1 + m[start + 1..to].iter().position(|&c| c == b'|')?;
    // Where the name at `at` gets its value. A closure in this one can have a parameter of the same name.
    let bound = |name: &str, at: usize| binding(m, all, name, at).map(|(from, _)| from);
    let is_own = |span: Span| {
        let text = norm(&m[span.0..span.1]);
        let path = text.strip_suffix(".id").filter(|path| path.bytes().all(|c| is_ident(c) || c == b'.'));
        let name = path.and_then(|path| path.split('.').next());
        name.and_then(|name| bound(name, span.0)).is_some_and(|from| start <= from && from <= close)
    };
    // An id that is written out has no local in it and is no field of a constant (`ROOT.id`).
    let is_outer = |span: Span| {
        let names = locals(m, span);
        let read = !names.is_empty() || m[span.0..span.1].ends_with(b".id");
        read && names.iter().all(|(at, name)| bound(name, *at).is_none_or(|from| from < start))
    };
    let signs = [&b"=="[..], &b"!="[..]].into_iter().flat_map(|sign| find_all(&m[close + 1..to], sign));
    signs.map(|at| close + 1 + at).find_map(|at| {
        let (left, right) = (receiver(m, m[..at].trim_ascii_end().len()), operand_after(m, at + 2, to));
        let other = if is_own(left) { right } else { left };
        let member = is_own(left) || is_own(right);
        (member && is_outer(other)).then(|| (at, norm(&m[other.0..other.1])))
    })
}

/// The operand after an operator that ends at `at`, without the `*` and `&` in front of it: a name with its
/// fields, entries and calls, as [`receiver`] gives the one before an operator.
fn operand_after(m: &[u8], at: usize, to: usize) -> Span {
    let mut start = skip_ws(m, at);
    while start < to && matches!(m[start], b'*' | b'&') {
        start = skip_ws(m, start + 1);
    }
    let name_end = |from: usize| from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
    let start = start.min(to);
    let mut end = name_end(start);
    loop {
        end = place_end(m, end);
        let next = skip_ws(m, end);
        end = match m.get(next) {
            Some(b'(') => match matching(m, next) {
                Some(close) => close + 1,
                None => break,
            },
            Some(b'?') => next + 1,
            Some(b':') if m[next..].starts_with(b"::") => name_end(skip_ws(m, next + 2)),
            _ => break,
        };
    }
    (start, end)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const EFFECTS: &str = "crates/effects/src/place.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "member-id").collect()
    }

    /// The lines of the hits in a function with the body `body`, which starts on line 2.
    fn lines(body: &str) -> Vec<usize> {
        let src = format!("fn place(group: &Node, id: NodeId, members: &[Arc<Node>]) {{\n{body}\n}}\n");
        hits_in(EFFECTS, &src).iter().map(|h| h.line).collect()
    }

    #[test]
    fn a_member_told_by_the_id_of_its_group_is_reported() {
        for body in [
            "members.iter().filter(|c| c.id == group.id).count();",
            "members.iter().find(|c| group.id == c.id && c.clips());",
            "group.children().into_iter().flatten().any(|c| c.id != id);",
            "group.children().into_iter().flatten().enumerate().filter(|(i, c)| *i == 0 || c.id == group.id).last();",
            "group.children_mut().retain_mut(|c| !shown(c) || c.id == *id);",
            "members.iter().all(move |c| c.id == id);",
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
        assert_eq!(lines("members\n.iter()\n.filter(|c| {\nc.id == id\n})\n.count();"), [5]);
    }

    #[test]
    fn a_change_of_the_method_or_the_closure_around_the_comparison_counts() {
        let src = "fn own(id: NodeId, members: &[Arc<Node>]) {\nmembers\n.iter()\n.filter(|c| {\nc.id == id\n})\n.count();\n}\n";
        let found = hits_in(EFFECTS, src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [5]);
        for (line, counts) in [(3, false), (4, true), (5, true), (7, false)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), counts, "line {line}");
        }
    }

    #[test]
    fn an_id_from_outside_counts_by_any_name_on_either_side() {
        for other in ["parent_id", "group_id", "group.owner", "self.id", "ids[0]", "group.owner().id", "owner_of(group)", "ROOT.id"] {
            for compared in [format!("c.id == {other}"), format!("{other} == c.id")] {
                let body = format!("members.iter().filter(|c| {compared}).count();");
                assert_eq!(lines(&body), [2], "{body}");
            }
        }
    }

    #[test]
    fn a_name_that_the_closure_binds_again_is_no_member_and_no_id_from_outside() {
        const NONE: [usize; 0] = [];
        for (body, want) in [
            ("members.iter().filter(|c| c.visible && rules.iter().any(|c| c.id == id)).count();", &NONE[..]),
            ("members.iter().filter(|c| rules.iter().any(|r| r.id == c.id)).count();", &NONE),
            ("members.iter().filter(|c| {\nlet first = c.clip_id();\nc.id == first\n}).count();", &NONE),
            ("members.iter().filter(|c| rules.iter().any(|c| c.on) && c.id == id).count();", &[2]),
            ("members.iter().filter(|c| shown.is_some_and(|s| s && c.id == id)).count();", &[2]),
        ] {
            assert_eq!(lines(body), want, "{body}");
        }
    }

    #[test]
    fn a_function_that_looks_at_the_id_0_exempts_its_closures_and_no_function_in_it() {
        const NONE: [usize; 0] = [];
        let guard = "if id == NodeId(0) {\nreturn;\n}\n";
        let closure = "let count = || members.iter().filter(|c| c.id == id).count();\ncount();";
        assert_eq!(lines(closure), [2]);
        assert_eq!(lines(&format!("{guard}{closure}")), NONE);
        let inner = "fn own(id: NodeId, members: &[Arc<Node>]) -> usize {\nmembers.iter().filter(|c| c.id == id).count()\n}";
        assert_eq!(lines(&format!("{guard}{inner}")), [6]);
    }

    #[test]
    fn other_ids_and_code_that_looks_at_the_id_0_pass() {
        const NONE: [usize; 0] = [];
        for body in [
            "effects.iter().filter(|e| e.id == id).count();",
            "members.iter().filter(|c| c.id == NodeId(4)).count();",
            "members.iter().filter(|c| c.name == group.name).count();",
            "members.iter().zip(others).all(|(a, b)| a.id == b.id);",
            "members.iter().filter(|c| c.appearance.id() == id).count();",
            "members.iter().filter(|c| id == c.appearance.id()).count();",
            "members.iter().filter(|c| NodeId(4) == c.id).count();",
            "members.iter().filter(|c| c.id == LAYER_ID).count();",
            "if id != NodeId(0) {\nmembers.iter().filter(|c| c.id == id).count();\n}",
        ] {
            assert_eq!(lines(body), NONE, "{body}");
        }
    }

    #[test]
    fn only_code_that_ships_and_reads_evaluated_art_is_read() {
        let src = "fn own(group: &Node, members: &[Arc<Node>]) -> usize {\nmembers.iter().filter(|c| c.id == group.id).count()\n}\n";
        for path in [EFFECTS, "crates/render/src/fx/reach.rs"] {
            assert_eq!(hits_in(path, src).len(), 1, "{path}");
        }
        for path in ["crates/effects/src/group/tests.rs", "crates/doc/src/hit.rs", "crates/render/src/frame.rs"] {
            assert_eq!(hits_in(path, src), [], "{path}");
        }
        assert_eq!(hits_in(EFFECTS, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn a_reason_allows_the_comparison_and_a_bare_hit_fails_the_run() {
        let src = "fn own(group: &Node, members: &[Arc<Node>]) -> usize {\nmembers.iter().filter(|c| c.id == group.id).count()\n}\n";
        let failed = finish(&hits_in(EFFECTS, src), 0, 1, "main").unwrap_err();
        assert!(failed.contains("member-id") && failed.contains("is_own_paint_art"), "{failed}");
        let allowed = src.replace("members.iter()", "// test-lint: allow member-id the group has an id of its own\nmembers.iter()");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(EFFECTS, &allowed), []);
    }
}
