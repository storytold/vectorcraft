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
//! compares the id of a member with an id from outside it. The members are what is called on: an
//! expression with `children`, `children_mut` or `members` in it.
//!
//! It does not report a function that has `NodeId(0)` in it, which looks at that id, nor a comparison with
//! an id that is written out.

use std::cell::OnceCell;

use super::flow::{Span, arguments, callables, holder, receiver};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, contains, find_all, is_ident, norm, skip_ws, words};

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
        let compared = arguments(m, at).into_iter().find_map(|argument| compared_id(m, argument));
        let Some((id_at, other)) = compared else { continue };
        let all = all.get_or_init(|| callables(m));
        let around = holder(all, at).map(|own| all[own].span);
        if around.is_some_and(|(from, to)| norm(&m[from..to]).contains("NodeId(0)")) {
            continue;
        }
        let note = format!("tells a member by its id, `{other}`, which is 0 for every object that a live object makes");
        hits.push(file.hit(id_at, Rule::MemberId, "", note));
    }
    hits
}

/// Whether the expression reads the members of an object.
fn has_members(m: &[u8], (from, to): Span) -> bool {
    [&b"children"[..], b"children_mut", b"members"].iter().any(|word| !words(m, word, from, to).is_empty())
}

/// Where the closure `argument` compares the id of its parameter with an id from outside, and that id.
fn compared_id(m: &[u8], (from, to): Span) -> Option<(usize, String)> {
    let start = skip_ws(m, from);
    let start = if m[start.min(to)..to].starts_with(b"move") { skip_ws(m, start + "move".len()) } else { start };
    if start >= to || m[start] != b'|' {
        return None;
    }
    let close = start + 1 + m[start + 1..to].iter().position(|&c| c == b'|')?;
    let own = |path: &str| {
        let name = path.split('.').next().unwrap_or_default();
        !name.is_empty() && !words(m, name.as_bytes(), start, close).is_empty()
    };
    let is_id = |path: &str| path.rsplit('.').next() == Some("id");
    let signs = [&b"=="[..], &b"!="[..]].into_iter().flat_map(|sign| find_all(&m[close + 1..to], sign));
    signs.map(|at| close + 1 + at).find_map(|at| {
        let (left, right) = (path_before(m, close + 1, at), path_after(m, at + 2, to));
        if !is_id(&left) || !is_id(&right) {
            return None;
        }
        match (own(&left), own(&right)) {
            (true, false) => Some((at, right)),
            (false, true) => Some((at, left)),
            _ => None,
        }
    })
}

/// The path that ends before the operator at `at`: `c.id` in `(c.id == id)`.
fn path_before(m: &[u8], from: usize, at: usize) -> String {
    let front = m[from..at].trim_ascii_end();
    let path = front.iter().rev().take_while(|&&c| is_ident(c) || c == b'.').count();
    String::from_utf8_lossy(&front[front.len() - path..]).into_owned()
}

/// The path after an operator that ends at `at`, without the `*` and `&` in front of it.
fn path_after(m: &[u8], at: usize, to: usize) -> String {
    let mut start = skip_ws(m, at);
    while start < to && matches!(m[start], b'*' | b'&') {
        start = skip_ws(m, start + 1);
    }
    let start = start.min(to);
    let path = m[start..to].iter().take_while(|&&c| is_ident(c) || c == b'.').count();
    String::from_utf8_lossy(&m[start..start + path]).into_owned()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file};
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
    fn other_ids_and_code_that_looks_at_the_id_0_pass() {
        const NONE: [usize; 0] = [];
        for body in [
            "effects.iter().filter(|e| e.id == id).count();",
            "members.iter().filter(|c| c.id == NodeId(4)).count();",
            "members.iter().filter(|c| c.name == group.name).count();",
            "members.iter().zip(others).all(|(a, b)| a.id == b.id);",
            "members.iter().filter(|c| c.appearance.id() == id).count();",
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
