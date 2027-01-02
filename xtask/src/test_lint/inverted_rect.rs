//! The `inverted-rect` rule: a rectangle in a test whose second corner is left of or above the first.
//!
//! `Rect::new` takes the two corners, `(x0, y0, x1, y1)`. `Rect::new(200.0, 0.0, 100.0, 100.0)`, meant as a
//! square of 100 at x = 200, has a width of -100 and goes from 200 back to 100. Its path runs the other way
//! round, `contains` holds for no point, and the test checks art in another place than its author meant.
//!
//! The rule reports a `Rect::new` in test code with four numbers when the third is less than the first, or the
//! fourth less than the second. It does not report:
//!
//! - a rectangle that `.abs()` puts in order;
//! - one that the test means so: a word such as `negative` or `flipped` ([`MEANT`]) is in the name of the test,
//!   in the brackets or the statement around the rectangle, or in the line above it;
//! - a `Rect` that the file declares, whose `new` can take a width and a height;
//! - a corner that is not written as a number.

use super::flow::{Span, path_start};
use super::os_paths::grouping_paren;
use super::{
    File, Hit, Rule, contains, enclosing_open, float_value, in_regions, is_ident, matching, norm, skip_ws, split_args, statement_end,
    statement_start, words,
};

/// Words that say that a rectangle is meant to be out of order.
const MEANT: &[&str] =
    &["negative", "invert", "revers", "flip", "mirror", "backward", "swap", "out of order", "upside", "degenerate", "empty", "invalid"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"Rect::new") || declares_rect(m) {
        return vec![];
    }
    let mut hits = vec![];
    for at in words(m, b"Rect", 0, m.len()) {
        let Some(open) = m[at..].starts_with(b"Rect::new").then(|| skip_ws(m, at + "Rect::new".len())) else { continue };
        if m.get(open) != Some(&b'(') || !in_regions(&file.regions, at) {
            continue;
        }
        let Some(close) = matching(m, open) else { continue };
        let corners: Vec<f64> = split_args(m, open + 1, close).into_iter().map_while(|arg| number(m, arg)).collect();
        let [x0, y0, x1, y1] = corners[..] else { continue };
        if x1 >= x0 && y1 >= y0 || is_put_in_order(m, at, close) || is_meant(file, at, close) {
            continue;
        }
        let (side, size) = if x1 < x0 { ("width", x1 - x0) } else { ("height", y1 - y0) };
        let mut hit = file.hit(at, Rule::InvertedRect, file.test_at(at), format!("the rectangle has a {side} of {size}"));
        hit.last = file.lines.of(close);
        hits.push(hit);
    }
    hits
}

/// Whether the file has a type named `Rect` of its own.
fn declares_rect(m: &[u8]) -> bool {
    [&b"struct"[..], b"type", b"enum"].iter().any(|kind| {
        words(m, kind, 0, m.len()).into_iter().any(|at| {
            let name = skip_ws(m, at + kind.len());
            m[name..].starts_with(b"Rect") && !m.get(name + "Rect".len()).is_some_and(|&c| is_ident(c))
        })
    })
}

/// Whether `.abs()` follows the rectangle from `at` to the bracket at `close`, also on another line, after a comment or
/// after parentheses around the rectangle alone.
fn is_put_in_order(m: &[u8], at: usize, mut close: usize) -> bool {
    let mut from = path_start(m, at);
    loop {
        let next = skip_ws(m, close + 1);
        let name = skip_ws(m, next + 1);
        if m.get(next) == Some(&b'.') {
            return words(m, b"abs", name, name + "abs".len()) == [name] && m.get(skip_ws(m, name + "abs".len())) == Some(&b'(');
        }
        let group = m[..from].trim_ascii_end().len().checked_sub(1).filter(|&open| m[open] == b'(' && grouping_paren(m, open));
        let Some(open) = group.filter(|&open| matching(m, open) == Some(next)) else { return false };
        (from, close) = (open, next);
    }
}

/// The value of an argument that is a number.
fn number(m: &[u8], (from, to): Span) -> Option<f64> {
    float_value(&norm(&m[from..to]))
}

/// Whether the test says that the rectangle from `at` to `close` is out of order.
fn is_meant(file: &File, at: usize, close: usize) -> bool {
    let m = &file.m;
    let (mut from, mut to) = match enclosing_open(m, at) {
        Some(open) if m[open] != b'{' => (open, matching(m, open).unwrap_or(close)),
        block => (statement_start(m, block.unwrap_or(0), at), statement_end(m, close)),
    };
    // The line above can be a comment, and a note can follow on the same line.
    let line = |at: usize| file.src[..at].iter().rposition(|&c| c == b'\n');
    from = from.min(line(at).map_or(0, |end| line(end).map_or(0, |end| end + 1)));
    to = to.max(close + file.src[close..].iter().position(|&c| c == b'\n').unwrap_or(0));
    let text = format!("{} {}", file.test_at(at), String::from_utf8_lossy(&file.src[from..to])).to_lowercase();
    MEANT.iter().any(|word| text.contains(word))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// The shape as it was in the tests of the document crate.
    const BAD: &str =
        "d.insert(Some(l), 1, Node::path(id2, shapes::rectangle(Rect::new(200.0, 0.0, 100.0, 100.0)), Appearance::default_art())).unwrap();";

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "inverted-rect").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_rectangle_with_a_corner_out_of_order_is_reported() {
        for body in [
            BAD,
            "let r = Rect::new(0.0, 50.0, 100.0, 20.0);",
            "let r = Rect::new(10.0, 0.0, 5.0, 5.0).absent();",
            // `.abs()` is not called on the rectangle.
            "let r = width(Rect::new(10.0, 0.0, 5.0, 5.0)).abs();",
            "let r = (Rect::new(10.0, 0.0, 5.0, 5.0).width()).abs();",
            "let r = (-1.0, Rect::new(10.0, 0.0, 5.0, 5.0)).0.abs();",
            "let r = craft_geom::Rect::new(-10.0, 0.0, -20.5, 5.0);",
            "let r = Rect::new(\n    1_000.0,\n    0.,\n    10f64,\n    5.0,\n);",
            "assert_eq!(bounds(&s), Rect::new(10.0, 10.0, 5.0, 5.0), \"the art moved\");",
            // The word is about another statement.
            "let flipped = flip(&a);\n\nlet r = Rect::new(10.0, 0.0, 5.0, 5.0);",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_rectangle_in_order_or_meant_so_is_not_reported() {
        for body in [
            "d.insert(Some(l), 1, Node::path(id2, shapes::rectangle(Rect::new(200.0, 0.0, 300.0, 100.0)), Appearance::default_art())).unwrap();",
            "let r = Rect::new(5.0, 5.0, 5.0, 5.0);",
            "let r = Rect::new(-20.0, -5.0, -10.0, 0.0);",
            "let r = Rect::new(10.0, 0.0, 5.0, 5.0).abs();",
            "let r = Rect::new(10.0, 0.0, 5.0, 5.0)\n    .abs();",
            "let r = Rect::new(10.0, 0.0, 5.0, 5.0)\n    /* put the coordinates in order before the query */\n    .abs();",
            "let r = (Rect::new(10.0, 0.0, 5.0, 5.0)).abs();",
            "let r = ((craft_geom::Rect::new(10.0, 0.0, 5.0, 5.0) ) )\n    .abs();",
            "let r = Rect::new(x, 0.0, 5.0, 5.0);",
            "let r = Rect::new(10.0, 0.0, 5.0 + w, 5.0);",
            "(\"the image has a negative width\", 16, 2, 2, img, 2, 2, Rect::new(2.0, 0.0, 0.0, 2.0));",
            "let flipped = Rect::new(10.0, 0.0, 5.0, 5.0);",
            "// Dragged from right to left, so its sides are swapped.\nlet r = Rect::new(10.0, 0.0, 5.0, 5.0);",
            "let r = Rect::new(10.0, 0.0, 5.0, 5.0); // an inverted box",
            // Another type, and no code.
            "let r = ClipRect::new(10.0, 0.0, 5.0, 5.0);",
            "let r = Rect::from_xywh(200.0, 0.0, 100.0, 100.0);",
            "let r = \"Rect::new(10.0, 0.0, 5.0, 5.0)\";",
            "// Rect::new(10.0, 0.0, 5.0, 5.0)",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        assert_eq!(hits("#[test]\nfn a_reversed_box_is_drawn() {\nlet r = Rect::new(9.0, 0.0, 5.0, 5.0);\n}\n").len(), 0, "the name says so");
        let own = "struct Rect { x: f64, y: f64, w: f64, h: f64 }\n#[test]\nfn t() {\nlet r = Rect::new(200.0, 0.0, 100.0, 100.0);\n}\n";
        assert_eq!(hits(own).len(), 0, "a type of the file");
        assert_eq!(hits(&own.replace("struct Rect ", "struct RectList ")).len(), 1);
        let ships = lint_file("crates/x/src/draw.rs", "fn draw() {\nlet r = Rect::new(9.0, 0.0, 5.0, 5.0);\n}\n", &Ctx::default());
        assert_eq!(ships.len(), 0);
    }

    #[test]
    fn the_hit_is_the_rectangle_and_takes_a_reason() {
        let src = format!("#[test]\nfn t() {{\nlet id2 = d.alloc_id();\n{BAD}\nlet r = Rect::new(0.0, 9.0, 1.0,\n    4.0);\n}}\n");
        let found = hits(&src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "the rectangle has a width of -100"), (5, "t", "the rectangle has a height of -5")]);
        assert!(touches(&found[1], Some(&[6].into())), "the last corner");
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("inverted-rect") && failed.contains("from_origin_size"), "{failed}");
        let allowed = src.replace("let r", "// test-lint: allow inverted-rect the reader gives it so\nlet r").replace("200.0", "20.0");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
