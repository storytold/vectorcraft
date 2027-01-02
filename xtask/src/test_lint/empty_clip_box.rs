//! The `empty-clip-box` rule: the box of the outline of a clipping path, taken without asking whether the
//! outline is empty.
//!
//! An effect such as Offset Path can shrink a clipping path to nothing. `clip_outline` then gives an outline
//! without segments, and `bounding_box` gives a point at the origin of the page for it. Code that takes the
//! box for the region counts art over the origin as shown, though the clip group hides all of it.
//! `clip_region_box` in `crates/effects/src/preview.rs` gives `None` there, and so does
//! `craft_geom::path::drawn_curve_bounds`.
//!
//! The rule reads the code that ships. It reports `bounding_box` and `curve_bounds` of an outline that comes
//! straight from a call of `clip_outline` or one of its variants, and of one that a closure in the same chain
//! of calls takes from it (`clip_outline(path).map(|(outline, _)| outline.bounding_box())`). A check for
//! `elements().is_empty()` on that outline before the box exempts the chain, whatever it does with the
//! answer. The rule does not follow an outline through a `let`, a `match` arm, another function or a closure
//! that changes it.

use super::flow::{Span, arguments, receiver, unborrowed};
use super::loops::shipped;
use super::{File, Hit, Rule, calls_at, closure_params_end, contains, enclosing_open, is_ident, matching, skip_ws, split_args, words};

/// The functions that give the outline of a clipping path.
const OUTLINES: [&str; 6] =
    ["clip_outline", "clip_outline_for_output", "clip_outline_reserving", "clip_outline_with", "geometric_clip_outline", "reshaped_clip_outline"];

/// The functions and methods that give the box of a path, and a point at the origin for an empty one.
const BOXES: [&str; 2] = ["bounding_box", "curve_bounds"];

/// The methods that give on what their closure gives.
const GIVES: [&str; 6] = ["and_then", "filter_map", "flat_map", "map", "then", "or_else"];

/// The methods that give on the outline they are called on.
const KEEPS: [&str; 17] = [
    "as_ref",
    "cloned",
    "expect",
    "filter",
    "flatten",
    "inspect",
    "into_iter",
    "iter",
    "next",
    "ok_or",
    "ok_or_else",
    "or",
    "or_else",
    "unwrap",
    "unwrap_or",
    "unwrap_or_default",
    "unwrap_or_else",
];

/// The methods whose closure gets the error, and not the outline. The first closure of `map_or_else` does too.
const TAKES_ERROR: [&str; 4] = ["inspect_err", "map_err", "or_else", "unwrap_or_else"];

/// The methods that go on with their argument where there is no outline.
const FALLBACKS: [&str; 4] = ["or", "or_else", "unwrap_or", "unwrap_or_else"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !contains(&file.m, b"clip_outline") || !BOXES.iter().any(|name| contains(&file.m, name.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut hits = vec![];
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !BOXES.contains(&name.as_str()) {
            continue;
        }
        let path = if method {
            receiver(m, at)
        } else {
            match arguments(m, at).as_slice() {
                [path] => unborrowed(m, *path),
                _ => continue,
            }
        };
        // A function has the chain in its argument, after its name.
        let Some(chain) = outline_chain(m, path).filter(|&chain| !asks_empty(m, chain, at.max(chain.1))) else { continue };
        let note = format!("`{name}` gives a point at the origin for an outline that an effect empties");
        let mut hit = file.hit(at, Rule::EmptyClipBox, "", note);
        hit.gates.extend(file.lines.of(chain.0.min(at))..=file.lines.of(chain.0.max(at)));
        hits.push(hit);
    }
    hits
}

/// Whether the chain checks the measured outline for emptiness before taking its box.
fn asks_empty(m: &[u8], chain: Span, before: usize) -> bool {
    words(m, b"is_empty", chain.0, before).into_iter().any(|at| {
        let (start, end) = receiver(m, at);
        let Some(checked) = m[start..end].strip_suffix(b".elements()").and_then(parameter) else { return false };
        // The measured outline and a check in an earlier closure both come from a prefix of the chain.
        closure_receiver(m, checked, start)
            .is_some_and(|input| input.0 == chain.0 && input.1 <= chain.1 && gives_outline(m, input) && !takes_another(m, (input.1, chain.1)))
    })
}

/// Whether a method in this part of a chain can give another outline that nothing asks for its emptiness:
/// `or_else(|| clip_outline(other))`.
fn takes_another(m: &[u8], (from, to): Span) -> bool {
    calls_at(m, from, to).into_iter().any(|(at, name, method)| {
        let of_chain = || enclosing_open(m, at) == enclosing_open(m, from);
        let other = |&(from, to): &Span| {
            words(m, b"is_empty", from, to).is_empty() && OUTLINES.iter().any(|outline| !words(m, outline.as_bytes(), from, to).is_empty())
        };
        method && FALLBACKS.contains(&name.as_str()) && of_chain() && arguments(m, at).iter().any(other)
    })
}

/// The expression that gives `path` from an outline: `path` itself, or for a parameter of a closure the
/// expression whose method takes the closure. `None` when it gives no outline of a clipping path.
fn outline_chain(m: &[u8], path: Span) -> Option<Span> {
    let chain = match parameter(&m[path.0..path.1]) {
        Some(name) => closure_receiver(m, name, path.0)?,
        None => path,
    };
    gives_outline(m, chain).then_some(chain)
}

/// The name that `path` is, or whose first field it is, as in `outline` and `region.0`.
fn parameter(path: &[u8]) -> Option<&[u8]> {
    let path = path.trim_ascii();
    let name = path.strip_suffix(b".0").unwrap_or(path).trim_ascii_end();
    (!name.is_empty() && name.iter().all(|&c| is_ident(c))).then_some(name)
}

/// Whether the expression gives the outline of a clipping path.
fn gives_outline(m: &[u8], chain: Span) -> bool {
    OUTLINES.iter().any(|outline| words(m, outline.as_bytes(), chain.0, chain.1).into_iter().any(|at| gives(m, chain, at)))
}

/// Whether `chain` gives the outline of the call at `at`, which is in the chain itself or in a closure whose
/// value the chain goes on with.
fn gives(m: &[u8], chain: Span, mut at: usize) -> bool {
    loop {
        let open = enclosing_open(m, at);
        let inner = open.filter(|&open| open >= chain.0);
        let end = inner.and_then(|open| matching(m, open)).unwrap_or(chain.1);
        let beside = |pos: usize| enclosing_open(m, pos) == open;
        let kept = calls_at(m, at + 1, end).iter().all(|(pos, name, _)| !beside(*pos) || KEEPS.contains(&name.as_str()));
        // A statement or a block after the call: its value goes elsewhere.
        if !kept || (at + 1..end).any(|pos| matches!(m[pos], b';' | b'{') && beside(pos)) {
            return false;
        }
        let Some(open) = inner else { return true };
        at = match method_before(m, open) {
            Some((method, name)) if m[open] == b'(' && GIVES.contains(&name) => method,
            // The block of a closure.
            _ if m[open] == b'{' => open,
            _ => return false,
        };
        if m[at] == b'{' && !m[..at].trim_ascii_end().ends_with(b"|") {
            return false;
        }
    }
}

/// What the method is called on that takes the innermost closure around `at` with a parameter `name`.
fn closure_receiver(m: &[u8], name: &[u8], at: usize) -> Option<Span> {
    let mut inner = at;
    loop {
        let open = enclosing_open(m, inner)?;
        if let Some((pipe, end)) = argument_closure_params(m, open, inner)
            && !words(m, name, pipe, end).is_empty()
        {
            // A `let` in the closure can give the name to another path.
            let rebound = words(m, b"let", end, at).into_iter().any(|start| {
                let equals = (start..at).find(|&pos| m[pos] == b'=').unwrap_or(at);
                !words(m, name, start, equals).is_empty()
            });
            let is_first = || m[open + 1..pipe].iter().all(|&c| c != b',');
            let gets_error = |method: &str| TAKES_ERROR.contains(&method) || method == "map_or_else" && is_first();
            let taker = method_before(m, open).filter(|(_, method)| !rebound && !gets_error(method));
            return taker.map(|(method, _)| receiver(m, method));
        }
        inner = open;
    }
}

/// The parameter list of the closure argument containing `at`, when that argument is a closure.
fn argument_closure_params(m: &[u8], open: usize, at: usize) -> Option<Span> {
    if m[open] != b'(' {
        return None;
    }
    let close = matching(m, open)?;
    let (start, _) = split_args(m, open + 1, close).into_iter().find(|&(start, end)| start <= at && at < end)?;
    let first = skip_ws(m, start);
    let pipe = if m[first..].starts_with(b"move") { skip_ws(m, first + "move".len()) } else { first };
    if m.get(pipe) != Some(&b'|') {
        return None;
    }
    closure_params_end(m, pipe, at).map(|end| (pipe, end))
}

/// The name of the method whose arguments open at `open`, and where the name starts.
fn method_before(m: &[u8], open: usize) -> Option<(usize, &str)> {
    let head = m[..open].trim_ascii_end();
    let from = head.iter().rposition(|&c| !is_ident(c)).map_or(0, |last| last + 1);
    let name = std::str::from_utf8(&head[from..]).ok().filter(|name| !name.is_empty())?;
    m[..from].trim_ascii_end().ends_with(b".").then_some((from, name))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/flatten/src/apply.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "empty-clip-box").collect()
    }

    /// The lines of the hits in a function with `body`, which starts on line 2.
    fn lines(body: &str) -> Vec<usize> {
        hits_in(FILE, &format!("fn region(n: &Node, path: &Node) -> Option<Rect> {{\n    {body}\n}}\n")).iter().map(|h| h.line).collect()
    }

    const PLAIN: &str = "effects::clip_outline(path).map(|(outline, _)| outline.bounding_box())";

    #[test]
    fn the_box_of_an_outline_that_can_be_empty_is_reported() {
        for body in [
            PLAIN,
            "effects::clip_outline(path).map(|(outline, _)| craft_geom::Shape::bounding_box(&outline).intersect(shown))",
            "effects::clip_outline(path).map(|(outline, _)| craft_geom::path::curve_bounds(&outline))",
            "effects::clip_outline(path).map(|region| region.0.bounding_box())",
            "effects::clip_outline(path).map(|region| craft_geom::path::curve_bounds(&region.0))",
            "effects::clip_outline_for_output(path).map(move |(outline, _)| { outline.bounding_box() })",
            "n.clipping_path().and_then(|c| effects::clip_outline(c)).map(|(outline, _)| outline.bounding_box())",
            "n.clipping_path().and_then(|c| { effects::clip_outline(c) }).map(|(outline, _)| outline.bounding_box())",
            "effects::clip_outline(path).filter(|_| !art.is_empty()).map(|(outline, _)| outline.bounding_box())",
            "effects::clip_outline(path).filter(|_| !other.elements().is_empty()).map(|(p, _)| p.bounding_box())",
            "effects::clip_outline(path).filter(|_| !p.elements().is_empty()).map(|(p, _)| p.bounding_box())",
            concat!(
                "effects::clip_outline(path).filter(|_| effects::clip_outline(other).is_some_and(|(q, _)| !q.elements().is_empty()))",
                ".map(|(p, _)| p.bounding_box())",
            ),
            "effects::clip_outline(path).map_or(fallback, |(p, _)| p.bounding_box())",
            "effects::clip_outline(path).map_or_else(|| fallback(), |(p, _)| p.bounding_box())",
            "effects::clip_outline(path).map_or_else(|| fallback(), |(p, _)| (!other.elements().is_empty()).then(|| p.bounding_box()))",
            "effects::clip_outline(path).filter(|_| n.visible).as_ref().map(|(outline, _)| outline.bounding_box())",
            "n.clipping_path().and_then(effects::clip_outline).map(|(outline, _)| outline.bounding_box())",
            "effects::clip_outline(path).is_some_and(|(outline, _)| hides(outline.bounding_box()))",
            // The check is of the first outline, and the box can be of the second one.
            concat!(
                "effects::clip_outline(path).filter(|(p, _)| !p.elements().is_empty()).or_else(|| effects::clip_outline(other))",
                ".map(|(p, _)| p.bounding_box())",
            ),
            concat!(
                "effects::clip_outline(path).filter(|(p, _)| !p.elements().is_empty()).or(effects::clip_outline(other))",
                ".map(|(p, _)| p.bounding_box())",
            ),
            "effects::clip_outline(path).ok_or(frame).map_or_else(|frame| frame.area(), |(p, _)| p.bounding_box())",
            "Some(effects::geometric_clip_outline(path)?.0.bounding_box())",
            "Some(craft_geom::Shape::bounding_box(&effects::clip_outline(path)?.0))",
            "Some(effects::clip_outline(path).unwrap_or(fallback).0.bounding_box())",
            "Some(effects::clip_outline(path).unwrap_or_else(|| fallback()).0.bounding_box())",
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
        // A chain over several lines is reported at the box.
        assert_eq!(lines("effects::clip_outline(path)\n        .map(|(outline, _)| outline.bounding_box())"), [3]);
    }

    #[test]
    fn an_outline_that_is_checked_is_not_reported() {
        for body in [
            "effects::preview::clip_region_box(path)",
            "effects::clip_outline(path).and_then(|(outline, _)| craft_geom::path::drawn_curve_bounds(&outline, false))",
            "effects::clip_outline(path).filter(|(p, _)| !p.elements().is_empty()).map(|(p, _)| p.bounding_box())",
            "effects::clip_outline(path).filter(|region| !region.0.elements().is_empty()).map(|region| region.0.bounding_box())",
            "effects::clip_outline(path).filter(|(q, _)| !q.elements().is_empty()).map(|(p, _)| p.bounding_box())",
            "Some(craft_geom::Shape::bounding_box(&effects::clip_outline(path).filter(|(p, _)| !p.elements().is_empty())?.0))",
            // The check comes after the other outline, or each outline has its own.
            concat!(
                "effects::clip_outline(path).or_else(|| effects::clip_outline(other)).filter(|(p, _)| !p.elements().is_empty())",
                ".map(|(p, _)| p.bounding_box())",
            ),
            concat!(
                "effects::clip_outline(path).filter(|(p, _)| !p.elements().is_empty())",
                ".or_else(|| effects::clip_outline(other).filter(|(p, _)| !p.elements().is_empty())).map(|(p, _)| p.bounding_box())",
            ),
            "effects::clip_outline(path).and_then(|(p, _)| (!p.elements().is_empty()).then(|| p.bounding_box()))",
            "effects::clip_outline(path).map_or_else(|| fallback(), |(p, _)| (!p.elements().is_empty()).then(|| p.bounding_box()))",
        ] {
            assert_eq!(lines(body), [0usize; 0], "{body}");
        }
    }

    #[test]
    fn the_box_of_another_path_is_not_reported() {
        for body in [
            // Another path, in a closure that has an outline.
            "effects::clip_outline(path).map(|(outline, _)| keep(outline, frame.bounding_box()))",
            // A path of a chain that only asks for an outline.
            "art.iter().filter(|n| effects::clip_outline(n).is_some()).filter_map(|n| n.path()).map(|p| p.bounding_box()).next()",
            "frame(effects::clip_outline(path)).map(|frame| frame.bounding_box())",
            "effects::clip_outline(path).map(|(p, _)| { let p = frame(p); p.bounding_box() })",
            // A closure between the outline and the box gives another path.
            "effects::clip_outline(path).map(|_| frame).map(|frame| frame.bounding_box())",
            "n.clipping_path().and_then(|c| { effects::clip_outline(c)?; frame(c) }).map(|frame| frame.bounding_box())",
            "n.clipping_path().and_then(|c| if effects::clip_outline(c).is_some() { frame(c) } else { None }).map(|f| f.bounding_box())",
            // A closure that gets the error, when there is no outline.
            "effects::clip_outline(path).ok_or(frame).map_err(|frame| frame.bounding_box()).err()",
            "effects::clip_outline(path).ok_or(frame).inspect_err(|frame| { frame.bounding_box(); }).ok()",
            "effects::clip_outline(path).ok_or(frame).map_or_else(|frame| frame.bounding_box(), |(p, _)| safe_box(&p))",
            // A closure that a function takes, and not a method of the outline.
            "measure(|outline| outline.bounding_box(), effects::clip_outline(path))",
        ] {
            assert_eq!(lines(body), [0usize; 0], "{body}");
        }
    }

    #[test]
    fn code_that_does_not_ship_is_not_read() {
        let src = format!("fn region(path: &Node) -> Option<Rect> {{\n    {PLAIN}\n}}\n");
        assert_eq!(hits_in(FILE, &src).len(), 1);
        assert_eq!(hits_in("crates/flatten/src/apply/tests.rs", &src), []);
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let src =
            "fn region(path: &Node) -> Option<Rect> {\n    effects::clip_outline(path)\n        .map(|(outline, _)| outline.bounding_box())\n}\n";
        let found = hits_in(FILE, src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        // A change to the line of the outline counts, and one to the head of the function does not.
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("empty-clip-box") && failed.contains("clip_region_box"), "{failed}");
        let allowed = src.replace("        .map", "        // test-lint: allow empty-clip-box the path has no effects\n        .map");
        assert_ne!(allowed, src);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
