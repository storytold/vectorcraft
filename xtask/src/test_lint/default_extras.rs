//! The `default-extras` rule: the rarely set parts of an object compared with their default.
//!
//! `*n.extras() == NodeExtras::default()` asks whether a path has nothing but its look: no mask, no note, no
//! link. Scaling, turning, or shearing most paths stores the axes of the connector ports in
//! `NodeExtras::port_frame`. Flattening a straight path also sets `port_segment_delta`. These fields draw
//! nothing, but a comparison with the default makes the path count as one with settings of its own.
//! `NodeExtras::only_ports` leaves both fields out.
//!
//! In the code that ships, outside the files of `crates/doc/src/node` that define the type, the rule reports
//! `==` and `!=` between a value named `extras` and `NodeExtras::default()`, `Extras::default()` or
//! `Default::default()`, and `==` and `!=` with a `NodeExtras { …, ..NodeExtras::default() }` unless it
//! names both `port_frame` and `port_segment_delta`. Only paths and compound paths have such axes, so the
//! rule can exempt a comparison when a condition names a group or the code before it takes a group.
//! It does not check that the group named in a condition is the object whose parts are compared.
//!
//! The default has to stand on the right. The rule does not follow a local that holds the default.

use super::flow::{Callable, callables, holder, path_start};
use super::loops::{checked_open, shipped};
use super::{File, Hit, Rule, calls_at, contains, enclosing_open, is_ident, matching, norm, split_args, statement_start, words};

/// The files that define the parts, compare them field by field and save them.
const OWN: &str = "crates/doc/src/node/";

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if file.path.starts_with(OWN) || !contains(&file.m, b"xtras") {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut all: Option<Vec<Callable>> = None;
    let mut hits = vec![];
    for (at, _, _) in calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| !method && name == "default") {
        let from = path_start(m, at);
        let path = norm(&m[from..at]);
        let of = path.trim_end_matches("::").rsplit("::").next().unwrap_or_default();
        if !matches!(of, "NodeExtras" | "Extras" | "Default") {
            continue;
        }
        let Some(value) = written_from(m, from) else { continue };
        let Some(left) = compared(m, value) else { continue };
        if of == "Default" && !names_extras(left) {
            continue;
        }
        if only_groups(m, all.get_or_insert_with(|| callables(m)), at) {
            continue;
        }
        let mut hit = file.hit(at, Rule::DefaultExtras, "", "a path that was scaled or turned is not equal to it".to_owned());
        hit.first = file.lines.of(value);
        hits.push(hit);
    }
    hits
}

/// Where the value that ends with the default at `from` starts: the default itself, or the
/// `NodeExtras { … }` that takes its other fields from it. `None` for one that names both port fields and
/// for the default of another type's field.
fn written_from(m: &[u8], from: usize) -> Option<usize> {
    if !m[..from].ends_with(b"..") {
        return Some(from);
    }
    let open = enclosing_open(m, from)?;
    let end = m[..open].trim_ascii_end().len();
    let start = path_start(m, end);
    if !m[start..end].ends_with(b"NodeExtras") {
        return None;
    }
    let fields = split_args(m, open + 1, matching(m, open)?);
    let names =
        |field: &[u8]| fields.iter().any(|&(from, to)| m[from..to].split(|&c| c == b':').next().is_some_and(|name| name.trim_ascii() == field));
    (!(names(b"port_frame") && names(b"port_segment_delta"))).then_some(start)
}

/// The code before the `==` or `!=` that compares the value at `at`.
fn compared(m: &[u8], at: usize) -> Option<&[u8]> {
    let mut before = m[..at].trim_ascii_end();
    while let Some(head) = before.strip_suffix(b"&").or_else(|| before.strip_suffix(b"*")).or_else(|| before.strip_suffix(b"(")) {
        // `a && Default::default()` compares nothing.
        if head.ends_with(b"&") {
            return None;
        }
        before = head.trim_ascii_end();
    }
    before.strip_suffix(b"==").or_else(|| before.strip_suffix(b"!=")).map(<[u8]>::trim_ascii_end)
}

/// Whether the code ends with `extras` or `extras()`.
fn names_extras(before: &[u8]) -> bool {
    let name = before.strip_suffix(b"()").unwrap_or(before);
    name.strip_suffix(b"extras").is_some_and(|head| !head.last().is_some_and(|&c| is_ident(c)))
}

/// Whether the object compared at `at` is a group: its condition names the kind of a group and has no `||`,
/// or the function names it in an earlier statement, outside an `if let` whose block has ended. Neither may
/// name a path or a compound path.
fn only_groups(m: &[u8], all: &[Callable], at: usize) -> bool {
    let Some(own) = holder(all, at) else { return false };
    let (from, to) = all[own].body;
    let kinds = |kind: &str, from: usize, to: usize| -> Vec<usize> {
        words(m, kind.as_bytes(), from, to).into_iter().filter(|&at| m[..at].ends_with(b"NodeKind::")).collect()
    };
    let paths = |from: usize, to: usize| !kinds("Path", from, to).is_empty() || !kinds("Compound", from, to).is_empty();
    let (start, end) = (condition_start(m, from, at), condition_end(&m[..to], at));
    let here = !kinds("Group", start, end).is_empty() && !paths(start, end) && !contains(&m[start..end], b"||");
    here || (kinds("Group", from, start).into_iter().any(|kind| !is_over(m, from, kind, at)) && !paths(from, to))
}

/// Where the statement holding `at` starts in `m[from..]`. The braces of a pattern with a path in front of
/// them (`NodeKind::Group { clip: false, .. }`) belong to the statement.
fn condition_start(m: &[u8], from: usize, at: usize) -> usize {
    let mut start = statement_start(m, from, at);
    while start > from && m[start - 1] == b'}' {
        let Some(name) = enclosing_open(m, start - 1).and_then(|open| variant(m, open)) else { return start };
        start = statement_start(m, from, name);
    }
    start
}

/// Where the statement or the condition holding `at` ends in `m`: at a `;`, at the brace of a block that
/// starts or ends there, or at the end of `m`.
fn condition_end(m: &[u8], at: usize) -> usize {
    let mut end = at;
    while end < m.len() {
        let is_block = || variant(m, end).is_none();
        match m[end] {
            b';' | b'}' => return end,
            b'{' if is_block() => return end,
            b'(' | b'[' | b'{' => end = matching(m, end).map_or(m.len(), |close| close + 1),
            _ => end += 1,
        }
    }
    end
}

/// Where the path of the pattern whose brace is at `open` starts, as in `NodeKind::Group { .. }`. `None` for
/// the brace of a block.
fn variant(m: &[u8], open: usize) -> Option<usize> {
    let end = m[..open].trim_ascii_end().len();
    let start = path_start(m, end);
    m[start..end].windows(2).any(|pair| pair == b"::").then_some(start)
}

/// Whether the kind at `kind` is in the pattern of an `if let` whose block ends before `at`.
fn is_over(m: &[u8], from: usize, kind: usize, at: usize) -> bool {
    let start = m[from..kind].iter().rposition(|&c| matches!(c, b';' | b'}')).map_or(from, |i| from + i + 1);
    let checked = words(m, b"if", start, kind).pop().and_then(|checked| checked_open(m, checked + "if".len()));
    checked.and_then(|open| matching(m, open)).is_some_and(|close| close < at)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "default-extras").collect()
    }

    fn in_fn(body: &str) -> usize {
        hits_in("crates/x/src/plain.rs", &format!("fn plain(n: &Node) -> bool {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn extras_compared_with_their_default_are_reported() {
        for body in [
            "    n.extras() == &Default::default() && n.appearance.effects.is_empty()",
            "    n.visible && *n.extras() == vectorcraft_doc::NodeExtras::default()",
            "    !n.visible || *n.extras() != Default::default()",
            "    n.extras == Default::default()",
            "    let e = n.extras();\n    *e == NodeExtras::default()",
            "    n.extras != vectorcraft_doc::Extras::default()",
            "    let e = n.extras();\n    *e != (NodeExtras { pixelated: e.pixelated, ..NodeExtras::default() })",
            "    let e = n.extras();\n    *e == NodeExtras { port_frame: e.port_frame, ..NodeExtras::default() }",
            "    let NodeKind::Path { .. } = &n.kind else { return false };\n    *n.extras() == NodeExtras::default()",
            "    matches!(n.kind, NodeKind::Group { .. } | NodeKind::Compound { .. }) && *n.extras() == NodeExtras::default()",
            "    matches!(n.kind, NodeKind::Group { .. }) || *n.extras() == NodeExtras::default()",
            // The group is dealt with before.
            "    if let NodeKind::Group { children, .. } = &n.kind {\n        return children.iter().all(|c| plain(c));\n    }\n    *n.extras() == NodeExtras::default()",
            "    if *n.extras() == NodeExtras::default() {\n        return true;\n    }\n    weigh(NodeKind::Group { children: vec![], clip: false })",
        ] {
            assert_eq!(in_fn(body), 1, "{body}");
        }
    }

    #[test]
    fn other_comparisons_are_not_reported() {
        for body in [
            "    n.extras().only_ports()",
            "    let e = n.extras();\n    *e == NodeExtras { port_frame: e.port_frame, port_segment_delta: e.port_segment_delta, ..NodeExtras::default() }",
            "    n.extras() == other.extras()",
            "    n.knockout == Default::default() && n.extras().mask.is_none()",
            "    let extras = NodeExtras::default();\n    draw(n, &extras)",
            "    let made = NodeExtras { pixelated: true, ..NodeExtras::default() };\n    draw(n, &made)",
            "    n.options == Options { extras: 1, ..Default::default() }",
            "    n.my_extras == Default::default()",
            // A group has no ports of its own.
            "    let NodeKind::Group { children, .. } = &n.kind else { return false };\n    *n.extras() == NodeExtras::default()",
            "    if let NodeKind::Group { children, .. } = &n.kind {\n        return *n.extras() == NodeExtras::default();\n    }\n    false",
            "    *n.extras() == NodeExtras::default() && matches!(n.kind, NodeKind::Group { clip: false, .. })",
            "    if let NodeKind::Path { .. } = &n.kind {\n        return true;\n    }\n    matches!(n.kind, NodeKind::Group { .. }) && *n.extras() == NodeExtras::default()",
        ] {
            assert_eq!(in_fn(body), 0, "{body}");
        }
    }

    const CODE: &str = "fn plain(n: &Node) -> bool {\n    n.visible\n        && *n.extras() == NodeExtras::default()\n}\n";

    #[test]
    fn only_code_that_ships_outside_the_type_is_read() {
        assert_eq!(hits_in("crates/doc/src/blend.rs", CODE).len(), 1);
        for path in ["crates/doc/src/node/wire.rs", "xtask/src/main.rs", "crates/x/src/tests.rs"] {
            assert_eq!(hits_in(path, CODE), [], "{path}");
        }
        assert_eq!(hits_in("crates/x/src/plain.rs", &format!("#[cfg(test)]\nmod tests {{\n{CODE}}}\n")), []);
    }

    #[test]
    fn the_hit_is_the_comparison_and_takes_a_reason() {
        let found = hits_in("crates/x/src/plain.rs", CODE);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.note.as_str())).collect();
        assert_eq!(shown, [(3, "a path that was scaled or turned is not equal to it")]);
        assert!(touches(&found[0], Some(&[3].into())));
        assert!(!touches(&found[0], Some(&[2].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("default-extras") && failed.contains("only_ports"), "{failed}");
        let allowed = CODE.replace("        && *n", "        // test-lint: allow default-extras any part has a weight\n        && *n");
        assert_ne!(CODE, allowed);
        assert_eq!(hits_in("crates/x/src/plain.rs", &allowed), []);
    }
}
