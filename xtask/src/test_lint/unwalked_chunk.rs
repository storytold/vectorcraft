//! The `unwalked-chunk` rule: a test that looks for shapes in a frame and passes over the ones in a chunk.
//!
//! ```text
//! fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
//!     match shape {
//!         egui::Shape::Text(text) => out.push(text.galley.text().to_string()),
//!         egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
//!         _ => {}
//!     }
//! }
//! out.shapes.iter().for_each(|c| texts(&c.shape, &mut shown));
//! ```
//!
//! The shapes of a frame are nested in two ways: in a `Shape::Vec`, and in a `Shape::PaintChunk`, which holds
//! what a part of the window painted in an earlier frame. A walk that opens only the first misses a part of the
//! window as soon as it is painted from its chunk, so the test fails, or passes a check that something is absent.
//!
//! The rule reports the `Shape::Vec` arm of a `match` in test code when the arm calls the function that it is
//! in, no arm names `PaintChunk`, and a call of the function from outside gives it the `shape` field of a
//! `ClippedShape`. It does not report:
//!
//! - a walk of shapes that a list without chunks holds, such as `Fixture::frame_shapes()`, which opens both;
//! - a `match` whose last arm panics, because it does not pass over the chunk in silence;
//! - a `match` that does not go into the shapes of the `Vec`.

use super::flow::{callables, calls_of, holder};
use super::{File, Hit, Rule, calls_at, contains, enclosing_block, in_regions, matching, norm, skip_ws, split_args, words};

/// The ends of an argument that is the shape of a `ClippedShape`.
const CLIPPED: &[&str] = &[".shape", ".shape.clone()"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"Shape::Vec") {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for at in words(m, b"Vec", 0, m.len()) {
        if !m[..at].ends_with(b"Shape::") || !in_regions(&file.regions, at) {
            continue;
        }
        let Some((body, _)) = opening_arm(m, at) else { continue };
        let Some(own) = holder(&all, at) else { continue };
        let again = calls_at(m, body.0, body.1).into_iter().any(|(_, name, method)| !method && name == all[own].name);
        let Some((open, close)) = enclosing_block(m, at).and_then(|(open, _)| Some((open, matching(m, open)?))) else { continue };
        if !again || opens_chunks(m, open, close) || is_loud(m, open, close) {
            continue;
        }
        let (from, to) = all[own].span;
        let of_frame = |arg: &(usize, usize)| {
            let text = norm(&m[arg.0..arg.1]);
            CLIPPED.iter().any(|end| text.ends_with(end))
        };
        let calls = calls_of(file, &all, own);
        let outside = calls.iter().filter(|(call, _)| !(from..=to).contains(call));
        let Some((call, _)) = outside.into_iter().find(|(_, args)| args.iter().any(of_frame)) else { continue };
        let note = format!("`{}` opens the shapes of a `Shape::Vec` and passes over those of a `Shape::PaintChunk`", all[own].name);
        let mut hit = file.hit(at, Rule::UnwalkedChunk, file.test_at(at), note);
        // Another arm of the `match` and the call decide it too.
        hit.gates.extend(file.lines.of(open)..=file.lines.of(close));
        hit.gates.push(file.lines.of(*call));
        hits.push(hit);
    }
    hits
}

/// The body of the arm whose pattern is the `Vec(…)` at `at` and nothing else, and where its `=>` is.
fn opening_arm(m: &[u8], at: usize) -> Option<((usize, usize), usize)> {
    let open = skip_ws(m, at + "Vec".len());
    let close = matching(m, open).filter(|_| m[open] == b'(')?;
    let arrow = skip_ws(m, close + 1);
    if !m[arrow..].starts_with(b"=>") {
        return None;
    }
    let from = skip_ws(m, arrow + 2);
    if m.get(from) == Some(&b'{') {
        return Some(((from, matching(m, from)?), arrow));
    }
    let (_, end) = enclosing_block(m, at).and_then(|(block, _)| Some((block, matching(m, block)?)))?;
    split_args(m, from, end).first().map(|&body| (body, arrow))
}

/// Whether the `match` body from `open` to `close` does something with a chunk. An arm such as
/// `Shape::PaintChunk(_) => {}` does nothing with it.
fn opens_chunks(m: &[u8], open: usize, close: usize) -> bool {
    words(m, b"PaintChunk", open, close).into_iter().any(|at| {
        let Some(arrow) = super::find(&m[..close], b"=>", at) else { return true };
        let body = skip_ws(m, arrow + 2);
        !matches!(m[body], b'{' | b'(') || !matching(m, body).is_some_and(|end| m[body + 1..end].trim_ascii().is_empty())
    })
}

/// Whether the last arm of the `match` body from `open` to `close` panics.
fn is_loud(m: &[u8], open: usize, close: usize) -> bool {
    let mut last = open;
    let mut at = open + 1;
    while at < close {
        match m[at] {
            b'(' | b'[' | b'{' => at = matching(m, at).map_or(close, |end| end + 1),
            b'=' if m[at + 1] == b'>' => {
                last = at;
                at += 2;
            }
            _ => at += 1,
        }
    }
    [&b"panic!"[..], b"unreachable!"].iter().any(|call| contains(&m[last..close], call))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    /// `texts` as it was in the tests of the toolbar.
    const WALK: &str = "fn texts(shape: &egui::Shape, out: &mut Vec<String>) {\n    match shape {\n        \
         egui::Shape::Text(text) => out.push(text.galley.text().to_string()),\n        \
         egui::Shape::Vec(shapes) => shapes.iter().for_each(|shape| texts(shape, out)),\n        _ => {}\n    }\n}\n";
    const FRAME: &str = "let mut shown = vec![];\nout.shapes.iter().for_each(|shape| texts(&shape.shape, &mut shown));\nassert_eq!(shown, [\"OK\"]);";

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "unwalked-chunk").collect()
    }

    fn with(walk: &str, body: &str) -> usize {
        hits(&format!("{walk}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_walk_of_a_frame_without_the_chunks_is_reported() {
        assert_eq!(with(WALK, FRAME), 1);
        assert_eq!(with("", &format!("{WALK}{FRAME}")), 1, "a function in the test");
        for (from, to) in [
            (
                "shapes.iter().for_each(|shape| texts(shape, out)),",
                "{\n            for shape in shapes {\n                texts(shape, out);\n            }\n        }",
            ),
            ("_ => {}", "_ => (),"),
            ("_ => {}", "egui::Shape::PaintChunk(_) => {}\n        _ => {}"),
            ("_ => {}", "egui::Shape::PaintChunk(_) | egui::Shape::Noop => (),\n        _ => {}"),
            ("_ => {}", "// A chunk holds shapes too: PaintChunk.\n        _ => {}"),
            ("egui::Shape::Vec", "epaint::Shape::Vec"),
        ] {
            let walk = WALK.replace(from, to);
            assert_ne!(walk, WALK, "{from}");
            assert_eq!(with(&walk, FRAME), 1, "{to}");
        }
        for frame in [
            "for clipped in &out.shapes {\n    texts(&clipped.shape, &mut shown);\n}",
            "for clipped in out.shapes {\n    texts(&clipped.shape.clone(), &mut shown);\n}",
            "texts(\n    &out.shapes[0]\n        .shape,\n    &mut shown,\n);",
        ] {
            assert_eq!(with(WALK, frame), 1, "{frame}");
        }
    }

    #[test]
    fn a_walk_that_opens_the_chunks_or_gets_none_is_not_reported() {
        let chunk = "egui::Shape::PaintChunk(shapes) => shapes.iter().for_each(|clipped| texts(&clipped.shape, out)),\n        _ => {}";
        for (from, to) in [
            ("_ => {}", chunk),
            ("_ => {}", "other => panic!(\"{other:?}\"),"),
            ("_ => {}", "_ => unreachable!(),"),
            // Another function can open what is in it.
            ("texts(shape, out)),", "words(shape, out)),"),
            ("shapes.iter().for_each(|shape| texts(shape, out)),", "out.push(shapes.len().to_string()),"),
            // The shapes of another type.
            ("egui::Shape::Vec", "Outline::Vec"),
        ] {
            let walk = WALK.replace(from, to);
            assert_ne!(walk, WALK, "{from}");
            assert_eq!(with(&walk, FRAME), 0, "{to}");
        }
        for flat in [
            "fixture.frame_shapes().iter().for_each(|s| texts(s, &mut shown));",
            "for (shape, _, _) in painted_shapes(&out.shapes) {\n    texts(shape, &mut shown);\n}",
            "let note = \"texts(&c.shape, &mut shown)\";",
            "// texts(&c.shape, &mut shown);",
        ] {
            assert_eq!(with(WALK, flat), 0, "{flat}");
        }
        let ships = format!("{WALK}fn draw() {{\n{FRAME}\n}}\n");
        assert_eq!(lint_file("crates/x/src/draw.rs", &ships, &Ctx::default()).iter().filter(|h| h.rule.id() == "unwalked-chunk").count(), 0);
    }

    #[test]
    fn the_hit_is_the_arm_and_takes_a_reason() {
        let src = format!("{WALK}#[test]\nfn t() {{\n{FRAME}\n}}\n");
        let found = hits(&src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "", "`texts` opens the shapes of a `Shape::Vec` and passes over those of a `Shape::PaintChunk`")]);
        assert!(touches(&found[0], Some(&[5].into())), "another arm");
        assert!(touches(&found[0], Some(&[11].into())), "the call");
        assert!(!touches(&found[0], Some(&[10].into())), "another line of the test");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("unwalked-chunk") && failed.contains("painted_shapes"), "{failed}");
        let allowed =
            src.replace("        egui::Shape::Vec", "        // test-lint: allow unwalked-chunk only the new shapes count\n        egui::Shape::Vec");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
