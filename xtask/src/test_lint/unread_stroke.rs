//! The `unread-stroke` rule: a stand-in for a brush that makes art for every stroke, also for one without a
//! brush.
//!
//! ```text
//! let art = |path: &PathData, _: &StrokeLayer, _: &mut usize| Some(vec![square(path)]);
//! let o = art_outline(&doc, &[line(vec![stroke(2.0)])], &art).unwrap();
//! ```
//!
//! `BrushPieces` in `crates/effects/src/addons/halftone/outline.rs` gives the art that a brush paints along a
//! path, and `None` for a stroke without a brush. The strokes in that art are drawn too, so they come back to the
//! same function. One that does not look at the stroke gives them the art of the brush once more, and a test
//! passes with a stroke that has no brush at all.
//!
//! The rule reports, in test code, a closure with the parameters of `BrushPieces` written with their types when the name of the
//! stroke starts with `_`, the body does not read it and the body ends with `Some(…)`. The compiler warns about
//! an unread name without the `_`. The rule does not report a closure that ends in any other way, such as with
//! `None`, which stands for art without brushes, or with an `if`. It does not read a closure without the types
//! or a function.

use super::{
    File, Hit, Rule, closure_body_end, closure_body_start, closure_params_end, contains, in_regions, matching, norm, skip_ws, split_args, words,
};

/// The types that `BrushPieces` gets, without their `&`.
const TYPES: [&str; 3] = ["PathData", "StrokeLayer", "mutusize"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"StrokeLayer") {
        return vec![];
    }
    let mut hits = vec![];
    for at in words(m, b"StrokeLayer", 0, m.len()) {
        if !in_regions(&file.regions, at) {
            continue;
        }
        // The `|` in front of the parameters, which have none in them.
        let Some(open) = m[..at].iter().rposition(|&c| c == b'|') else { continue };
        let Some(end) = closure_params_end(m, open, m.len()).filter(|&end| end > at) else { continue };
        let params: Vec<String> = split_args(m, open + 1, end).into_iter().map(|(from, to)| norm(&m[from..to])).collect();
        let types = params.iter().filter(|param| !param.is_empty()).map(|param| param.rsplit([':', '&']).next().unwrap_or_default());
        if !types.eq(TYPES) || !params[1].starts_with('_') {
            continue;
        }
        let Some(last) = closure_body_end(m, open, m.len()) else { continue };
        let start = closure_body_start(m, end, m.len());
        let name = params[1].split(':').next().unwrap_or_default();
        let is_read = name != "_" && !words(m, name.as_bytes(), start, last + 1).is_empty();
        if is_read || !ends_with_some(m, start, last) {
            continue;
        }
        let note = "the closure makes the art of a brush for every stroke, also for one without a brush".to_owned();
        let mut hit = file.hit(open, Rule::UnreadStroke, file.test_at(open), note);
        hit.last = file.lines.of(last);
        hits.push(hit);
    }
    hits
}

/// Whether the closure body from `start` through `last` is `Some(…)`, or a block whose last expression is one.
fn ends_with_some(m: &[u8], start: usize, last: usize) -> bool {
    let is_block = m[start] == b'{';
    words(m, b"Some", start, last + 1).into_iter().any(|at| {
        let Some(close) = matching(m, skip_ws(m, at + 4)) else { return false };
        if !is_block {
            return at == start && close == last;
        }
        skip_ws(m, close + 1) == last && matches!(m[..at].trim_ascii_end().last(), Some(b'{' | b';' | b'}'))
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const PLAIN: &str = "#[test]\nfn t() {\n    let art = |path: &PathData, _: &StrokeLayer, _: &mut usize| {\n        Some(vec![square(path.bounds()?)])\n    };\n    let o = art_outline(&doc(), &[line(vec![stroke(2.0)])], &art).unwrap();\n    assert!(holds(&o, 10.0, 10.0));\n}\n";

    const HEAD: &str = "|path: &PathData, _: &StrokeLayer, _: &mut usize| {";

    fn hits(src: &str) -> Vec<Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unread-stroke").collect()
    }

    fn with(from: &str, to: &str) -> Vec<Hit> {
        let src = PLAIN.replace(from, to);
        assert_ne!(src, PLAIN);
        hits(&src)
    }

    #[test]
    fn a_brush_that_does_not_look_at_the_stroke_is_reported() {
        assert_eq!(hits(PLAIN).iter().map(|h| (h.line, h.last, h.test.as_str())).collect::<Vec<_>>(), [(3, 5, "t")]);
        for head in [
            "|_: &PathData, _stroke: &StrokeLayer, left: &mut usize| {",
            "|path: &PathData, _: &StrokeLayer, _: &mut usize| -> Option<Vec<Node>> {",
            "|path: &doc::PathData, _: &doc::StrokeLayer, _: &mut usize| {",
            "move |path: &PathData,\n         _: &StrokeLayer,\n         _: &mut usize| {",
        ] {
            assert_eq!(with(HEAD, head).len(), 1, "{head}");
        }
        assert_eq!(with("{\n        Some(vec![square(path.bounds()?)])\n    };", "Some(vec![square(path.bounds()?)]);").len(), 1);
        assert_eq!(with("        Some(", "        count.set(1);\n        Some(").len(), 1);
    }

    #[test]
    fn a_brush_that_reads_the_stroke_and_other_closures_are_not_reported() {
        for head in [
            "|path: &PathData, s: &StrokeLayer, _: &mut usize| {\n        s.brush.as_ref()?;",
            "|path: &PathData, _: &StrokeLayer| {",
            "|path: &PathData, _: &FillLayer, _: &mut usize| {",
            "|path: &PathData, _: &StrokeLayer, _: usize| {",
        ] {
            assert_eq!(with(HEAD, head), [], "{head}");
        }
        assert_eq!(with(HEAD, "|path: &PathData, _s: &StrokeLayer, _: &mut usize| {\n        _s.brush.as_ref()?;"), []);
        for body in ["None", "if let Some(b) = path.bounds() {\n            note(b);\n        }\n        None", "pieces(path)"] {
            assert_eq!(with("Some(vec![square(path.bounds()?)])", body), [], "{body}");
        }
        let text = PLAIN
            .replace("    let art", "    // |p: &PathData, _: &StrokeLayer, _: &mut usize| Some(vec![])\n    let art")
            .replace(HEAD, "|path: &PathData, s: &StrokeLayer, _: &mut usize| {");
        assert_eq!(hits(&text), []);
        // Code that ships.
        let ships = PLAIN.replace("#[test]\n", "");
        let found = lint_file("crates/effects/src/marks.rs", &ships, &Ctx::default());
        assert_eq!(found.iter().filter(|h| h.rule.id() == "unread-stroke").count(), 0);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits(PLAIN);
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[6].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unread-stroke") && failed.contains("brush.as_ref()?"), "{failed}");
        let allowed = PLAIN.replace("    let art", "    // test-lint: allow unread-stroke each stroke of the art has the brush\n    let art");
        assert_ne!(allowed, PLAIN);
        assert_eq!(hits(&allowed), []);
        // The parameters on lines of their own.
        let allowed = allowed.replace(HEAD, "|\n        path: &PathData,\n        _: &StrokeLayer,\n        _: &mut usize,\n    | {");
        assert_eq!(hits(&allowed), []);
    }
}
