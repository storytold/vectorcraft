//! The `unpainted-stroke` rule: a test edits the stroke of an object that has none.
//!
//! `Appearance::basic(fill, stroke, width)` gives `items` two entries, the fill and the stroke, also when the
//! stroke is `Paint::None`. `node.appearance.items[1].effects_mut()` then edits a stroke that draws nothing,
//! so a test that means a second fill or the paint of the object checks an edit without a result.
//!
//! The rule follows the object to its `Appearance::basic(…, Paint::None, …)`: through locals, `clone()`,
//! `Arc::new(…)`, `Node::path(…)`, and the functions and closures of the file. It reports `.items[1]` of such an
//! object when the test takes its `effects_mut()`, or gives it to a function as `&mut`.
//!
//! These are not reported:
//!
//! - An object without a fill as well, or with a fill that the rule cannot see: a symbol instance or a group has
//!   effects on a row without a paint.
//! - A stroke that is or can be painted: a `Paint` in a local or a parameter, or code around the edit or the
//!   object that sets the stroke, replaces the entries, or gives the object to other code as `&mut`.
//! - A function that can paint or replace the entry it gets: one of the file that names a paint, assigns the
//!   entry or gives it to other code, or one of another file whose name says so ([`PAINTERS`]).
//! - An object that a loop, a pattern or a parameter gives, or a function with a `return`, and an index that is
//!   not written as `1`.

use super::empty_maximum::{last_value, plain};
use super::fill_presence::{last_call, repeats};
use super::flow::{Callable, Source, Span, arguments, binding, callables, called, holder, path_start, receiver, source, unborrowed, whole_call};
use super::{File, Hit, Rule, block_close, contains, enclosing_open, is_assignment, is_ident, matching, norm, skip_ws, split_args, words};

/// How many locals and calls the object is followed through.
const STEPS: usize = 8;

/// Code that can paint the stroke, or put another entry in its place. Without whitespace.
const PAINTS: &[&str] = &[
    "stroke_mut(",
    "stroke_at_mut(",
    "set_stroke",
    "set_paint",
    "paint_mut(",
    ".paint=",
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
    ".items.get_mut(",
    ".items.last_mut(",
    ".items.reverse(",
    ".items.rotate_",
    ".items.pop(",
    ".items.drain(",
    ".insert_item(",
    ".remove_item(",
    ".move_item",
];

/// Words in the name of a function that can paint or replace the entry it gets.
const PAINTERS: &[&str] = &["paint", "stroke", "fill", "color", "colour", "look", "style", "set", "swap", "replace", "take"];

/// Expressions that give a paint. `Paint::default()` is none.
const PAINTED: &[&str] = &["solid(", "Paint::Solid(", "Paint::Gradient(", "Paint::Pattern("];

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
            if !edits(file, &all, object.0, end) || !unpainted(file, &all, object, 0) {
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
    let name = String::from_utf8_lossy(&m[open - name..open]);
    let runs = called(file, all, &name, open - name.len());
    if runs.is_empty() {
        // A function of another file, not a method, a local that holds a function, or one of several of its name.
        let at = open - name.len();
        let known = m[..at].trim_ascii_end().ends_with(b".") || all.iter().any(|c| c.name == name) || binding(m, all, &name, at).is_some();
        return !name.is_empty() && !known && !PAINTERS.iter().any(|word| name.contains(word));
    }
    let index = split_args(m, open + 1, matching(m, open).unwrap_or(m.len())).iter().position(|&(start, stop)| start <= from && from < stop);
    runs.iter().all(|&i| {
        let body = all[i].body;
        // The entry is assigned (`*item = …`), or given to other code as a whole.
        let given = |param: &String| {
            words(m, param.as_bytes(), body.0, body.1).into_iter().any(|at| {
                let next = skip_ws(m, at + param.len());
                matches!(m[next], b',' | b')') || is_assignment(m, next)
            })
        };
        let param = index.and_then(|index| all[i].params.get(index));
        // `paint` and `Paint::solid(…)`.
        !paints(m, body) && !contains(&m[body.0..body.1], b"aint") && param.is_some_and(|param| !given(param))
    })
}

/// Whether the code can paint the stroke of an object.
fn paints(m: &[u8], (from, to): Span) -> bool {
    let code = norm(&m[from..to]);
    PAINTS.iter().any(|paint| code.match_indices(paint).any(|(at, _)| !paint.ends_with('=') || !code[at + paint.len()..].starts_with('=')))
}

/// Whether the code in `m[from..to]` gives other code the object `name`, its appearance, its entries or its
/// stroke as `&mut`, except in an edit that is not a paint.
fn lent(file: &File, all: &[Callable], name: &str, (from, to): Span) -> bool {
    let m = &file.m;
    words(m, name.as_bytes(), from, to).into_iter().any(|at| {
        let borrowed = m[..at].trim_ascii_end().strip_suffix(b"mut").is_some_and(|head| head.trim_ascii_end().ends_with(b"&"));
        let next = skip_ws(m, at + name.len());
        if !borrowed {
            return false;
        }
        if let Some(end) = repeats(m, next, ".appearance.items[1]") {
            return !edits(file, all, at, end);
        }
        let rest = [".appearance.items", ".appearance"].iter().find_map(|part| repeats(m, next, part)).unwrap_or(next);
        !matches!(m[skip_ws(m, rest)], b'.' | b'[')
    })
}

/// Whether the expression is a paint that is certainly there.
fn painted(m: &[u8], all: &[Callable], span: Span, steps: usize) -> bool {
    let mut span = unborrowed(m, span);
    if let Some(copy) = last_call(m, span, &["clone"]) {
        span = unborrowed(m, receiver(m, copy));
    }
    match plain(m, span).filter(|name| !name.is_empty()) {
        Some(name) => matches!(source(m, all, name, span.0), Some(Source::Let(value)) if steps < STEPS && painted(m, all, value, steps + 1)),
        None => {
            let text = norm(&m[span.0..span.1]);
            !text.contains("None") && PAINTED.iter().any(|call| text.contains(call))
        }
    }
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
        // In the block of its `let`, which can be outside the closure that has the edit.
        let given = |value: Span| lent(file, all, name, (value.1, block_close(m, value.1)));
        return matches!(source(m, all, name, from), Some(Source::Let(value)) if !given(value) && next(value));
    }
    let Some((at, name)) = whole_call(m, (from, to)) else { return false };
    let args = arguments(m, at);
    let path = norm(&m[path_start(m, at)..at + name.len()]);
    let is = |call: &str| path == call || path.ends_with(&format!("::{call}"));
    if is("Appearance::basic") {
        let [fill, stroke, _] = args[..] else { return false };
        let stroke = norm(&m[stroke.0..stroke.1]);
        return (stroke == "Paint::None" || stroke.ends_with("::Paint::None")) && painted(m, all, fill, 0);
    }
    if is("Arc::new") || is("Node::path") {
        return args.last().is_some_and(|&last| next(last));
    }
    let runs = called(file, all, &name, at);
    let leaves_early = |(from, to): Span| !words(m, b"return", from, to).is_empty();
    !runs.is_empty() && runs.iter().all(|&i| !leaves_early(all[i].body) && last_value(m, &all[i]).is_some_and(next))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// A square with a red fill and no stroke, the same with a stroke, and an edit that does not paint.
    const KIT: &str = "fn sq(id: u64) -> Arc<Node> {\n    let ap = Appearance::basic(Paint::solid(red()), Paint::None, 0.0);\n    \
         Arc::new(Node::path(NodeId(id), rect(), ap))\n}\n\
         fn lined(id: u64) -> Node {\n    Node::path(NodeId(id), rect(), Appearance::basic(Paint::None, Paint::solid(red()), 2.0))\n}\n\
         fn drawn_in(item: &mut Item, opacity: f32) {\n    item.effects_mut().push(shadow(opacity));\n}\n\
         fn recolored(item: &mut Item) {\n    *item.paint_mut() = green();\n}\n\
         fn row(fill: Paint) -> Node {\n    Node::path(NodeId(1), rect(), Appearance::basic(fill, Paint::None, 0.0))\n}\n\
         fn early(on: bool) -> Node {\n    if on {\n        return lined(1);\n    }\n    (*sq(1)).clone()\n}\n\
         fn outlined() -> Node {\n    let mut n = (*sq(1)).clone();\n    outline(&mut n);\n    n\n}\n\
         fn renewed(item: &mut Item) {\n    *item = second();\n}\nfn passed(item: &mut Item) {\n    renewed(item)\n}\n";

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
            "let mut n = Node::path(id, r, Appearance::basic(solid(\"#f00\"), Paint::None, 1.0));\ndrawn_in(&mut n.appearance.items[1], 0.5);",
            "let red = solid(\"#f00\");\nlet ap = vectorcraft_doc::Appearance::basic(red.clone(), vectorcraft_color::Paint::None, 1.0);\n\
             let mut n = Node::path(id, r, ap);\nn.appearance\n    .items[1]\n    .effects_mut()\n    .push(blur());",
            // The function is in another file.
            "let mut n = (*sq(1)).clone();\nitem_drawn_in(&mut n.appearance.items[1], 0.5, BlendMode::Multiply);",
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
            "row(Paint::None)",
            "Node::path(id, r, Appearance::basic(Paint::default(), Paint::None, 1.0))",
            "Node::path(id, r, Appearance::basic(solid(\"#f00\"), stroke, 1.0))",
            "Node::path(id, r, Appearance::basic(solid(\"#f00\"), if on { solid(\"#00f\") } else { Paint::None }, 1.0))",
            "loaded()",
            "early(true)",
            "outlined()",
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
            "if let Item::Stroke(s) = &mut n.appearance.items[1] {\n    s.paint = blue();\n}",
            "for item in &mut n.appearance.items {\n    restyle(item);\n}",
            "n.appearance.items.reverse();",
            "n.appearance.insert_item(1, second_fill());",
            "outline(&mut n.appearance);",
            "with_stroke(&mut n.appearance.items[1]);",
            "if let Item::Stroke(s) = &mut n.appearance.items[1] {\n    *s = second();\n}",
        ] {
            assert_eq!(in_test(&format!("{sq}\n{paint}\n{edit}")), 0, "{paint}");
            assert_eq!(in_test(&format!("{sq}\n{edit}\n{paint}")), 0, "after the edit: {paint}");
        }
        for harmless in ["drawn_in(&mut n.appearance.items[0], 0.5);", "n.children_mut(&mut other);"] {
            assert_eq!(in_test(&format!("{sq}\n{harmless}\n{edit}")), 1, "{harmless}");
        }
        assert_eq!(in_test(&format!("let run = |edit: fn(&mut Item)| {{\n{sq}\nedit(&mut n.appearance.items[1]);\n}};\nrun(recolored);")), 0);
        assert_eq!(in_test(&format!("{sq}\nassert!(n.appearance.items == before);\n{edit}")), 1, "a comparison paints nothing");
        for other in [
            "recolored(&mut n.appearance.items[1]);",
            "n.appearance.items[0].effects_mut().push(blur());",
            "assert!(n.appearance.items[1].effects().is_empty());",
            "renewed(&mut n.appearance.items[1]);",
            "passed(&mut n.appearance.items[1]);",
            // Functions of other files.
            "std::mem::replace(&mut n.appearance.items[1], second());",
            "with_stroke(&mut n.appearance.items[1]);",
        ] {
            assert_eq!(in_test(&format!("{sq}\n{other}")), 0, "{other}");
        }
        // The object gets its stroke before the copy, or before the closure with the edit.
        assert_eq!(in_test(&format!("let mut base = (*sq(1)).clone();\noutline(&mut base);\nlet mut n = base.clone();\n{edit}")), 0);
        assert_eq!(in_test(&format!("{sq}\noutline(&mut n);\nlet mut add = || {{\n{edit}\n}};\nadd();")), 0);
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
