//! The `unpainted-stroke` rule: a test edits the stroke of an object that has none.
//!
//! `Appearance::basic(fill, stroke, width)` gives `items` two entries, the fill and the stroke, also when the
//! stroke is `Paint::None`. `node.appearance.items[1].effects_mut()` then edits a stroke that draws nothing,
//! so a test that means a second fill or the paint of the object checks an edit without a result.
//!
//! The rule follows the object to its `Appearance::basic(…, Paint::None, …)`: through locals, `clone()`,
//! `Arc::new(…)`, `Node::path(…)`, and the functions and closures of the file. It reports `.items[1]` of such an
//! object when the test takes its `effects_mut()`, or gives it to a function of the file as `&mut`.
//!
//! These are not reported:
//!
//! - An object without a fill as well: a symbol instance or a group has effects on a row without a paint.
//! - A stroke that is or can be painted: a `Paint` in a local or a parameter, or code around the edit that sets
//!   the stroke, replaces the entries, or gives the object to other code as `&mut` first.
//! - A function of the file that names a paint: it can paint the entry it gets.
//! - An object that a loop, a pattern or a parameter gives, and an index that is not written as `1`.

use super::empty_maximum::{last_value, plain};
use super::fill_presence::{last_call, repeats};
use super::flow::{Callable, Source, Span, arguments, callables, called, holder, path_start, receiver, source, unborrowed, whole_call};
use super::{File, Hit, Rule, contains, enclosing_open, is_ident, matching, norm, skip_ws, words};

/// How many locals and calls the object is followed through.
const STEPS: usize = 8;

/// Code that can paint the stroke, or put another entry in its place. Without whitespace.
const PAINTS: &[&str] = &[
    "stroke_mut(",
    "stroke_at_mut(",
    "set_stroke",
    "set_paint",
    "paint_mut(",
    ".appearance=",
    ".items=",
    ".items[1]=",
    ".items.insert(",
    ".items.remove(",
    ".items.retain(",
    ".items.clear(",
    ".items.truncate(",
    ".items.swap(",
    ".items.splice(",
    ".items.iter_mut(",
];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"items[1]") || !contains(m, b"Paint::None") {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for t in &file.tests {
        for at in words(m, b"appearance", t.open, t.close) {
            let Some(end) = repeats(m, at, "appearance.items[1]") else { continue };
            let object = receiver(m, at);
            let Some(name) = plain(m, object).filter(|name| !name.is_empty()) else { continue };
            if !edits(file, &all, object.0, end) || !unpainted(file, &all, object, 0) || lent(m, &all, name, object.0) {
                continue;
            }
            let note = format!("`{name}` has no stroke: `items[1]` is the stroke that `Appearance::basic` got as `Paint::None`");
            let mut hit = file.hit(object.0, Rule::UnpaintedStroke, &t.name, note);
            // The appearance can change anywhere in the test.
            hit.gates.extend(file.lines.of(t.attr)..=file.lines.of(t.close));
            hits.push(hit);
        }
    }
    hits
}

/// Whether the entry `m[from..end]` gets an edit that is not a paint.
fn edits(file: &File, all: &[Callable], from: usize, end: usize) -> bool {
    let m = &file.m;
    let next = skip_ws(m, end);
    if repeats(m, next, ".effects_mut()").is_some() {
        return true;
    }
    let head = m[..from].trim_ascii_end();
    let Some(before) = head.strip_suffix(b"mut").map(<[u8]>::trim_ascii_end).filter(|head| head.ends_with(b"&")) else { return false };
    let Some(open) = enclosing_open(m, from).filter(|&open| m[open] == b'(' && matches!(m[next], b',' | b')')) else { return false };
    if !matches!(before[..before.len() - 1].trim_ascii_end().last(), Some(b',' | b'(')) {
        return false;
    }
    let name = m[..open].iter().rev().take_while(|&&c| is_ident(c)).count();
    let runs = called(file, all, &String::from_utf8_lossy(&m[open - name..open]), open - name);
    !runs.is_empty() && runs.iter().all(|&i| !paints(m, all[i].body) && !contains(&m[all[i].body.0..all[i].body.1], b"paint"))
}

/// Whether the code can paint the stroke of an object.
fn paints(m: &[u8], (from, to): Span) -> bool {
    let code = norm(&m[from..to]);
    PAINTS.iter().any(|paint| code.match_indices(paint).any(|(at, _)| !paint.ends_with('=') || !code[at + paint.len()..].starts_with('=')))
}

/// Whether the function gives the object `name` to other code as `&mut` before `pos`.
fn lent(m: &[u8], all: &[Callable], name: &str, pos: usize) -> bool {
    let Some(own) = holder(all, pos) else { return true };
    words(m, name.as_bytes(), all[own].body.0, pos).into_iter().any(|at| {
        let next = m[skip_ws(m, at + name.len())];
        m[..at].trim_ascii_end().strip_suffix(b"mut").is_some_and(|head| head.trim_ascii_end().ends_with(b"&")) && matches!(next, b',' | b')')
    })
}

/// Whether the expression is an object, or an appearance, with a fill and without a stroke.
fn unpainted(file: &File, all: &[Callable], span: Span, steps: usize) -> bool {
    let m = &file.m;
    let (mut from, mut to) = unborrowed(m, span);
    while from < to && (m[from] == b'*' || m[from] == b'(' && matching(m, from) == Some(to - 1)) {
        (from, to) = unborrowed(m, if m[from] == b'*' { (from + 1, to) } else { (from + 1, to - 1) });
    }
    if from >= to || steps > STEPS || holder(all, from).is_none_or(|own| paints(m, all[own].body)) {
        return false;
    }
    let next = |span: Span| unpainted(file, all, span, steps + 1);
    if let Some(copy) = last_call(m, (from, to), &["clone"]) {
        return next(receiver(m, copy));
    }
    if let Some(name) = plain(m, (from, to)) {
        return matches!(source(m, all, name, from), Some(Source::Let(value)) if next(value));
    }
    let Some((at, name)) = whole_call(m, (from, to)) else { return false };
    let args = arguments(m, at);
    let path = norm(&m[path_start(m, at)..at + name.len()]);
    let is = |call: &str| path == call || path.ends_with(&format!("::{call}"));
    if is("Appearance::basic") {
        let [fill, stroke, _] = args[..] else { return false };
        let none = |(from, to): Span| norm(&m[from..to]).ends_with("Paint::None");
        return none(stroke) && !none(fill);
    }
    if is("Arc::new") || is("Node::path") {
        return args.last().is_some_and(|&last| next(last));
    }
    let runs = called(file, all, &name, at);
    !runs.is_empty() && runs.iter().all(|&i| last_value(m, &all[i]).is_some_and(next))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// A square with a red fill and no stroke, the same with a stroke, and an edit that does not paint.
    const KIT: &str = "fn sq(id: u64) -> Arc<Node> {\n    let ap = Appearance::basic(Paint::solid(red()), Paint::None, 0.0);\n    \
         Arc::new(Node::path(NodeId(id), rect(), ap))\n}\n\
         fn lined(id: u64) -> Node {\n    Node::path(NodeId(id), rect(), Appearance::basic(Paint::None, Paint::solid(red()), 2.0))\n}\n\
         fn drawn_in(item: &mut Item, opacity: f32) {\n    item.effects_mut().push(shadow(opacity));\n}\n\
         fn recolored(item: &mut Item) {\n    *item.paint_mut() = green();\n}\n";

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unpainted-stroke").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("{KIT}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn an_edit_of_a_stroke_without_a_paint_is_reported() {
        for body in [
            "let mut n = (*sq(1)).clone();\nn.appearance.items[1].effects_mut().push(blur());",
            "let mut n = Node::path(id, r, Appearance::basic(red, Paint::None, 1.0));\ndrawn_in(&mut n.appearance.items[1], 0.5);",
            "let ap = vectorcraft_doc::Appearance::basic(red, vectorcraft_color::Paint::None, 1.0);\nlet mut n = Node::path(id, r, ap);\n\
             n.appearance\n    .items[1]\n    .effects_mut()\n    .push(blur());",
            // More fills come after the stroke.
            "let two = |on: bool| {\n    let mut n = (*sq(1)).clone();\n    n.appearance.items.extend(more());\n    n\n};\n\
             let mut n = two(true);\ndrawn_in(&mut n.appearance.items[1], 0.5);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn an_edit_of_a_painted_or_unknown_entry_is_not_reported() {
        let edit = "n.appearance.items[1].effects_mut().push(blur());";
        for object in [
            "lined(1)",
            // A symbol instance has its effects on a row without a paint.
            "Node::path(id, r, Appearance::basic(Paint::None, Paint::None, 1.0))",
            "Node::path(id, r, Appearance::basic(red, stroke, 1.0))",
            "Node::path(id, r, Appearance::basic(red, if on { blue } else { Paint::None }, 1.0))",
            "loaded()",
        ] {
            assert_eq!(in_test(&format!("let mut n = {object};\n{edit}")), 0, "{object}");
        }
        let sq = "let mut n = (*sq(1)).clone();";
        for paint in [
            "n.appearance.set_stroke(blue());",
            "n.appearance.stroke_mut().unwrap().width = 4.0;",
            "n.appearance.items[1] = second_fill();",
            "n.appearance.items = vec![fill(), second_fill()];",
            "n.appearance.items.insert(1, second_fill());",
            "outline(&mut n);",
        ] {
            assert_eq!(in_test(&format!("{sq}\n{paint}\n{edit}")), 0, "{paint}");
        }
        assert_eq!(in_test(&format!("{sq}\nassert!(n.appearance.items == before);\n{edit}")), 1, "a comparison paints nothing");
        for other in [
            "recolored(&mut n.appearance.items[1]);",
            "n.appearance.items[0].effects_mut().push(blur());",
            "assert!(n.appearance.items[1].effects().is_empty());",
            "imported(&mut n.appearance.items[1]);",
        ] {
            assert_eq!(in_test(&format!("{sq}\n{other}")), 0, "{other}");
        }
        assert_eq!(in_test(&format!("for mut n in [sq(1)] {{\n{edit}\n}}")), 0, "an object that a loop gives");
    }

    #[test]
    fn the_hit_is_the_edit_and_takes_a_reason() {
        let edit = "n.appearance.items[1].effects_mut().push(blur());";
        let src = format!("{KIT}#[test]\nfn t() {{\nlet mut n = (*sq(1)).clone();\n{edit}\n}}\n#[test]\nfn u() {{}}\n");
        let first = KIT.lines().count();
        let found = hits(&src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(first + 4, "t", "`n` has no stroke: `items[1]` is the stroke that `Appearance::basic` got as `Paint::None`")]);
        assert!(touches(&found[0], Some(&[first + 3].into())), "the object of the test changed");
        assert!(!touches(&found[0], Some(&[first + 7].into())), "another test");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unpainted-stroke") && failed.contains("is_fill"), "{failed}");
        let allowed = src.replace(edit, &format!("// test-lint: allow unpainted-stroke the effect of a hidden stroke draws nothing\n{edit}"));
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
