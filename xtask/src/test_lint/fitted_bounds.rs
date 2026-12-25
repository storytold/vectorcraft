//! The `fitted-bounds` rule: an exact comparison of the `geometric_bounds()` of art that a
//! projection or a curve fit made with a rectangle of numbers.
//!
//! A projective map divides each point by its weight, and a mapped curve is fitted again. Both round
//! in the last bits, so the edges of the result are 30.000000000000004 on one processor and 30 on
//! another. Assert that each edge is within a small distance of the number.
//!
//! The rule reads the operands of `assert_eq!`, and of `==` in an `assert!`. One side has the
//! `geometric_bounds()` of a local, or a local with them; the other has a `Rect::new` of numbers, or
//! a local with one. The locals behind the first side lead to the art: a call of [`IN_PLACE`] with
//! the art, before the comparison, or a value from [`MAPPED`]. A comparison with the bounds of other
//! art, a map made by a function of the test and art moved by an affine transform are not reported.

use super::flow::{Callable, Source, Span, arguments, callables, locals, source};
use super::{File, Hit, Rule, TestFn, calls_at, contains, is_assert_macro, is_ident, macro_calls, matching, norm, skip_ws, top_level_at, words};

/// Functions that map the art of their first argument, `&mut art`, through a projection or a free map.
const IN_PLACE: &[&str] = &["project_leaves", "project_leaves_reserving", "project_node", "warp_node_with"];

/// Functions that give a path mapped or fitted again.
const MAPPED: &[&str] = &["map_smooth_within", "fit_to_bezpath", "fit_to_bezpath_opt"];

const BOUNDS: &[u8] = b"geometric_bounds";

/// How many locals the art is followed through.
const STEPS: usize = 8;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let maps = |code: &[u8]| contains(code, BOUNDS) && IN_PLACE.iter().chain(MAPPED).any(|name| contains(code, name.as_bytes()));
    if !maps(m) {
        return vec![];
    }
    let all = callables(m);
    let mut hits = vec![];
    for t in file.tests.iter().filter(|t| maps(&m[t.open..t.close])) {
        for call in macro_calls(m, t.open, t.close).iter().filter(|call| is_assert_macro(&call.name)) {
            let compared = match call.args.as_slice() {
                [left, right, ..] if call.name.ends_with("_eq") => Some((*left, *right)),
                [condition, ..] if call.name.ends_with("assert") => equal(m, *condition),
                _ => None,
            };
            let Some((left, right)) = compared else { continue };
            let made = [(left, right), (right, left)]
                .into_iter()
                .filter(|&(measured, numbers)| exact(m, &all, numbers) && !exact(m, &all, measured))
                .find_map(|sides| bounded(m, &all, sides.0).into_iter().find_map(|span| Some((mapped(m, &all, t, span, 0)?, sides))));
            if let Some(((name, at, through), (measured, numbers))) = made {
                let note = format!("compares the bounds of art that `{name}` mapped with exact numbers");
                let mut hit = file.hit(call.at, Rule::FittedBounds, &t.name, note);
                hit.last = file.lines.of(right.1);
                hit.gates.push(file.lines.of(at));
                // The locals that lead to the numbers, the bounds and the art, not what the map is made from.
                let bounds = values(m, &all, measured).into_iter().filter(|(_, value)| !words(m, BOUNDS, value.0, value.1).is_empty());
                for (from, to) in values(m, &all, numbers).into_iter().chain(bounds).map(|(_, value)| value).chain(through) {
                    hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
                }
                hits.push(hit);
            }
        }
    }
    hits
}

/// The two sides of a condition that is one `==`.
fn equal(m: &[u8], (from, to): Span) -> Option<(Span, Span)> {
    let text = std::str::from_utf8(&m[from..to]).ok()?;
    let at = |pattern: &str| top_level_at(text, pattern);
    match at("==").as_slice() {
        &[one] if at("&&").is_empty() && at("||").is_empty() => Some(((from, from + one), (from + one + 2, to))),
        _ => None,
    }
}

/// Whether the expression holds a `Rect::new` of numbers and no bounds that are measured, itself or
/// through its locals.
fn exact(m: &[u8], all: &[Callable], span: Span) -> bool {
    let numbers = |(from, to): Span| {
        words(m, b"Rect", from, to).into_iter().any(|at| {
            let rest = skip_ws(m, at + "Rect".len());
            let Some(open) = m[rest..to].iter().position(|&c| c == b'(').map(|p| rest + p) else { return false };
            norm(&m[rest..open]) == "::new"
                && matching(m, open).is_some_and(|close| {
                    // A number starts with a digit: `30.0`, `3e1`, `30.0f64`. A name does not.
                    let mut parts = m[open + 1..close].split(|&c| !is_ident(c)).filter(|part| !part.is_empty()).peekable();
                    parts.peek().is_some() && parts.all(|part| part[0].is_ascii_digit())
                })
        })
    };
    let measured = |(from, to): Span| !words(m, BOUNDS, from, to).is_empty();
    let values: Vec<Span> = values(m, all, span).into_iter().map(|(_, value)| value).collect();
    !measured(span) && !values.iter().any(|&value| measured(value)) && (numbers(span) || values.into_iter().any(numbers))
}

/// The value of each local in the expression, with the name.
fn values(m: &[u8], all: &[Callable], span: Span) -> Vec<(String, Span)> {
    let value = |(at, name): (usize, String)| match source(m, all, &name, at) {
        Some(Source::Let(value)) => Some((name, value)),
        _ => None,
    };
    locals(m, span).into_iter().filter_map(value).collect()
}

/// The receivers of `geometric_bounds()` in the expression, and in the values of its locals.
fn bounded(m: &[u8], all: &[Callable], span: Span) -> Vec<Span> {
    let receivers = |(from, to): Span| {
        words(m, BOUNDS, from, to).into_iter().filter_map(move |at| {
            let end = m[..at].trim_ascii_end().strip_suffix(b".")?.len();
            Some((receiver(m, from, end), end))
        })
    };
    receivers(span).chain(values(m, all, span).into_iter().flat_map(|(_, value)| receivers(value))).collect()
}

/// Where the chain of fields, calls and indexes that ends at `end` starts.
fn receiver(m: &[u8], from: usize, end: usize) -> usize {
    let mut at = end;
    while at > from {
        match m[at - 1] {
            b')' | b']' => {
                let mut depth = 0usize;
                let open = m[from..at].iter().rposition(|&c| {
                    match c {
                        b')' | b']' => depth += 1,
                        b'(' | b'[' => depth -= 1,
                        _ => {}
                    }
                    depth == 0
                });
                let Some(open) = open else { return at };
                at = from + open;
            }
            c if is_ident(c) || matches!(c, b'.' | b'?' | b':') => at -= 1,
            c if c.is_ascii_whitespace() && m[at..end].trim_ascii_start().starts_with(b".") => at -= 1,
            _ => break,
        }
    }
    at
}

/// The function that mapped the art behind the expression before the expression reads it, and its
/// call, with the values of the locals between them. A copy or bounds taken earlier keep what the art was.
fn mapped(m: &[u8], all: &[Callable], t: &TestFn, span: Span, steps: usize) -> Option<(String, usize, Vec<Span>)> {
    let made = calls_at(m, span.0, span.1).into_iter().find(|(_, name, _)| MAPPED.contains(&name.as_str()));
    if let Some((at, name, _)) = made {
        return Some((name, at, vec![]));
    }
    if steps > STEPS {
        return None;
    }
    // The local that the chain starts with, not those in the arguments of a call that starts it.
    let mut start = skip_ws(m, span.0);
    while start < span.1 {
        start = match &m[start..span.1] {
            [b'&' | b'*' | b'(', ..] => skip_ws(m, start + 1),
            [b'm', b'u', b't', b' ', ..] => skip_ws(m, start + "mut ".len()),
            _ => break,
        };
    }
    let (at, name) = locals(m, span).into_iter().next().filter(|(at, _)| *at == start)?;
    let Some(Source::Let(value)) = source(m, all, &name, at) else { return None };
    let changes = calls_at(m, value.1.max(t.open), at).into_iter().find(|(call, own, _)| {
        IN_PLACE.contains(&own.as_str())
            && arguments(m, *call).first().is_some_and(|&(from, to)| norm(&m[from..to]) == format!("&mut{name}"))
            && source(m, all, &name, *call) == Some(Source::Let(value))
    });
    match changes {
        Some((call, own, _)) => Some((own, call, vec![])),
        None => {
            let (own, call, mut through) = mapped(m, all, t, value, steps + 1)?;
            through.push(value);
            Some((own, call, through))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "fitted-bounds").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    const PROJECTED: &str = "let mut image = masked_by(image_node(2), graph, true);\n\
         let map = craft_geom::Homography::from_array([1.0, 0.0, 30.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]).unwrap();\n\
         crate::reshape::project_leaves(&mut image, &map, None);\n";
    const MASKS: &str = "let mask = image.extras().mask.as_deref().unwrap();\nlet copy = &mask.art.children().unwrap()[0];\n\
         let design = copy.extras().mask.as_deref().unwrap();\n";
    const MOVED: &str = "let moved = Some(Rect::new(30.0, 0.0, 40.0, 10.0));\n";

    #[test]
    fn exact_bounds_of_projected_masks_are_found_and_a_distance_passes() {
        let exact = "assert_eq!((copy.geometric_bounds(), design.art.geometric_bounds()), (moved, moved), \"they move\");";
        let src = format!("#[test]\nfn t() {{\n{PROJECTED}{MASKS}{MOVED}{exact}\n}}\n");
        let found = hits(&src);
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].line, found[0].note.as_str()), (10, "compares the bounds of art that `project_leaves` mapped with exact numbers"));
        assert!(finish(&found, 0, 1, "main").is_err());
        // The map, its input, the mask, the copy, the numbers and the comparison.
        for (line, changed) in [(5, true), (4, false), (3, false), (6, true), (7, true), (9, true), (10, true)] {
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
        let local = "let b = image.geometric_bounds();\nlet other = 1;\nlet want = Some(Rect::new(0.0, 0.0, 1.0, 1.0));\nassert_eq!(want, b);";
        let found = hits(&format!("#[test]\nfn t() {{\n{PROJECTED}{local}\n}}\n"));
        assert_eq!(found.len(), 1);
        for (line, changed) in [(6, true), (7, false), (8, true)] {
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), changed, "line {line} of the comparison of two locals");
        }
        let close = "for n in [copy, &design.art] {\nlet b = n.geometric_bounds().unwrap();\n\
             let off = (b.x0 - 30.0).abs() + b.y0.abs() + (b.x1 - 40.0).abs() + (b.y1 - 10.0).abs();\nassert!(off < 1e-9, \"{b:?}\");\n}";
        assert_eq!(in_test(&format!("{PROJECTED}{MASKS}{close}")), 0);
    }

    #[test]
    fn the_other_forms_of_the_comparison_are_read() {
        for compare in [
            "assert_eq!(image.geometric_bounds(), Some(Rect::new(30.0, 0.0, 40.0, 10.0)));",
            "assert_eq!(Rect::new(30.0, 0.0, 40.0, 10.0), image.geometric_bounds().unwrap());",
            "assert!(image.geometric_bounds() == Some(Rect::new(30.0, 0.0, 40.0, 10.0)));",
            "let b = image.geometric_bounds().unwrap();\nassert_eq!(b, Rect::new(30.0, 0.0, 40.0, 10.0));",
            "for n in [1] {\nassert_eq!(image.children().unwrap()[n].geometric_bounds(), Some(Rect::new(30.0, 0.0, 40.0, 10.0)));\n}",
            "assert_eq!(image.geometric_bounds(), Some(Rect::new(3e1, -1.5e-9, 40.0f64, 1_0.0_f64)));",
        ] {
            assert_eq!(in_test(&format!("{PROJECTED}{compare}")), 1, "{compare}");
        }
        let fitted = "let path = map_smooth_within(&path, 1.0, 9, bend);\nlet n = Node::new(NodeId(1), NodeKind::Path(path));\n\
             assert_eq!(n.geometric_bounds(), Some(Rect::new(0.0, 0.0, 1.0, 1.0)));";
        assert_eq!(in_test(fitted), 0, "the art is made from the path, which the rule does not follow");
        let fitted = "let path = map_smooth_within(&path, 1.0, 9, bend);\nassert_eq!(path.geometric_bounds(), Some(Rect::new(0.0, 0.0, 1.0, 1.0)));";
        assert_eq!(in_test(fitted), 1);
    }

    #[test]
    fn bounds_of_other_art_and_art_moved_by_a_transform_pass() {
        for compare in [
            "assert_eq!(image.geometric_bounds(), other.geometric_bounds());",
            "let want = other.geometric_bounds();\nassert_eq!(image.geometric_bounds(), want);",
            "assert_ne!(image.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));",
            "assert_eq!(square.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));",
            "assert!(image.geometric_bounds().is_some());",
            "assert_eq!(image.geometric_bounds(), Some(Rect::new(30.0, 0.0, e1, 10.0)));",
        ] {
            assert_eq!(in_test(&format!("{PROJECTED}{compare}")), 0, "{compare}");
        }
        let made = "let label = frame_for(&image);\nassert_eq!(label.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));";
        assert_eq!(in_test(&format!("{PROJECTED}{made}")), 0, "art of its own, made by a function that reads the projected art");
        let borrowed = "let copy = &mut image;\nassert_eq!(copy.geometric_bounds(), Some(Rect::new(0.0, 0.0, 10.0, 10.0)));";
        assert_eq!(in_test(&format!("{PROJECTED}{borrowed}")), 1, "CONTROL: the projected art itself");
        let affine = "let effect = item(\"distort.transform\", json!({\"moveH\": 30.0}));\nlet Evaluated::Art(image) = evaluate(&graph, &effect) else { panic!() };\n";
        assert_eq!(in_test(&format!("{affine}{MASKS}{MOVED}assert_eq!(copy.geometric_bounds(), moved);")), 0);
        const WANT: &str = "Some(Rect::new(0.0, 0.0, 10.0, 10.0))";
        for before in [
            format!("assert_eq!(image.geometric_bounds(), {WANT});\nproject_leaves(&mut image, &map, None);"),
            format!("let before = image.geometric_bounds();\nproject_leaves(&mut image, &map, None);\nassert_eq!(before, {WANT});"),
            format!("let before = image.clone();\nproject_leaves(&mut image, &map, None);\nassert_eq!(before.geometric_bounds(), {WANT});"),
        ] {
            assert_eq!(in_test(&format!("let mut image = square(1);\n{before}")), 0, "measured or copied before the projection: {before}");
        }
        let after = format!("let after = image.clone();\nassert_eq!(after.geometric_bounds(), {WANT});");
        assert_eq!(in_test(&format!("{PROJECTED}{after}")), 1, "CONTROL: copied after it");
    }
}
