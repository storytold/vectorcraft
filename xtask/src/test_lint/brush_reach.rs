//! The `brush-reach` rule: a box that grows by the room of brush art without the live effects in that art.
//!
//! `vectorcraft_brush::reach`, `reach_within` and `reach_inside` measure how far a brush paints past a path
//! from the brush definition. The live effects in the brush art are not in that measure: an Offset Path in
//! it can paint much farther. `BrushArtBaker::reach` gives what they add. Code that leaves an object
//! out because its box with the plain reach is off a region loses the art that only the effects bring there.
//!
//! The rule reads the code that ships, except the brush crate, and reports each use of the three functions
//! by a path through `vectorcraft_brush`. It exempts a result that is compared with 0, which only
//! asks whether there is a brush. It also exempts uses whose owning function calls
//! `draws_live_brush_art`, `reach_past_paths`, `reach_past_paths_within`, `live_art_reach` or a method
//! `reach` with three or more arguments, as that of `BrushArtBaker`, in its own body, excluding nested
//! functions. The rule does not check which object those calls get, and it does not follow an imported
//! name or a result kept in a local that is only compared with 0.

use super::flow::{Span, callables};
use super::loops::shipped;
use super::{File, Hit, Rule, contains, matching, split_args, words};

/// The functions that measure brush art without its live effects.
const PLAIN: [&str; 3] = ["reach", "reach_within", "reach_inside"];

/// What a function calls that adds the live effects, besides `BrushArtBaker::reach`.
const LIVE: [&str; 4] = ["draws_live_brush_art", "reach_past_paths", "reach_past_paths_within", "live_art_reach"];

/// The path of the brush crate, before the name of a function in it.
const CRATE: &[u8] = b"vectorcraft_brush::";

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/") || file.path.starts_with("crates/brush/") || !contains(&file.m, CRATE) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    // A named closure has a scope, and it belongs to the function around it.
    let functions: Vec<Span> = callables(m).into_iter().filter(|c| c.scope.is_none()).map(|c| c.body).collect();
    let owner = |at| functions.iter().copied().filter(|&(from, to)| from < at && at < to).max();
    let adds_effects = |body: Span| {
        let (from, to) = body;
        let named = LIVE.iter().flat_map(|name| {
            words(m, name.as_bytes(), from, to).into_iter().filter(move |&at| m[at + name.len()..to].trim_ascii_start().starts_with(b"("))
        });
        let measured = words(m, b"reach", from, to).into_iter().filter(|&at| is_live_reach(m, at));
        named.chain(measured).any(|at| owner(at) == Some(body))
    };
    let mut hits = vec![];
    for name in PLAIN {
        for at in words(m, name.as_bytes(), 0, m.len()) {
            if !m[..at].ends_with(CRATE) || is_compared_with_zero(m, at + name.len()) || owner(at).is_none_or(adds_effects) {
                continue;
            }
            hits.push(file.hit(at, Rule::BrushReach, "", "the room of the brush art leaves out the live effects in it".to_owned()));
        }
    }
    hits
}

/// Is the `reach` at `at` a method call with three or more arguments, as `BrushArtBaker::reach` takes?
fn is_live_reach(m: &[u8], at: usize) -> bool {
    let name = at + b"reach".len();
    let open = name + m[name..].iter().take_while(|c| c.is_ascii_whitespace()).count();
    let called = m[..at].trim_ascii_end().ends_with(b".") && m.get(open) == Some(&b'(');
    let args = |close| split_args(m, open + 1, close).into_iter().filter(|&(from, to)| !m[from..to].trim_ascii().is_empty()).count();
    called && matching(m, open).is_some_and(|close| args(close) >= 3)
}

/// Is the call whose arguments open at `open` compared with 0?
fn is_compared_with_zero(m: &[u8], open: usize) -> bool {
    let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return false };
    let after = m[close + 1..].trim_ascii_start();
    let operand = ["<=", ">=", "==", "!=", "<", ">"].iter().find_map(|op| after.strip_prefix(op.as_bytes()));
    let Some(operand) = operand.map(<[u8]>::trim_ascii_start) else { return false };
    let (number, rest) = operand.split_at(operand.iter().take_while(|c| c.is_ascii_digit() || **c == b'.').count());
    // A sum such as `0.0 + margin` is another number.
    let ends = rest.trim_ascii_start().first().is_none_or(|c| b");,{}]&|=".contains(c));
    ends && number.starts_with(b"0") && number.iter().all(|c| matches!(c, b'0' | b'.'))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/eps/src/scene.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "brush-reach").collect()
    }

    fn lines_in(path: &str, src: &str) -> Vec<usize> {
        hits_in(path, src).iter().map(|h| h.line).collect()
    }

    /// `src` with `old` replaced by `new`.
    fn with(src: &str, old: &str, new: &str) -> String {
        let out = src.replace(old, new);
        assert_ne!(out, src, "{old}");
        out
    }

    const PLAIN: &str = "fn off(&self, n: &Node, b: Rect) -> bool {\n    let room = vectorcraft_brush::reach_within(&self.symbols, n);\n    !overlaps(b.inflate(room, room), self.region)\n}\n";

    #[test]
    fn a_box_that_grows_by_the_plain_reach_is_reported() {
        assert_eq!(lines_in(FILE, PLAIN), [2]);
        for call in ["reach(&self.symbols, n)", "reach_inside(&self.symbols, n, around)"] {
            assert_eq!(lines_in(FILE, &with(PLAIN, "reach_within(&self.symbols, n)", call)), [2], "{call}");
        }
        // Passed on as a value, and compared with a size.
        assert_eq!(lines_in(FILE, "fn rules() -> Rules {\n    Rules { reach: &vectorcraft_brush::reach }\n}\n"), [2]);
        assert_eq!(lines_in(FILE, "fn far(n: &Node) -> bool {\n    vectorcraft_brush::reach(&boxes(), n) > 0.5\n}\n"), [2]);
    }

    #[test]
    fn a_function_that_adds_the_effects_is_not_reported() {
        for live in [
            "self.brush_effects.reach(&self.symbols, &self.brushes, n)",
            "effects\n        .reach (symbols, brushes, n)",
            "baker.reach_past_paths (symbols, brushes, n)",
            "baker.reach_past_paths_within(symbols, brushes, n, &mut left)",
            "live_art_reach(symbols, n)",
        ] {
            let src = with(PLAIN, "    !overlaps", &format!("    let room = room + {live};\n    !overlaps"));
            assert_eq!(hits_in(FILE, &src), [], "{live}");
        }
        let src =
            with(PLAIN, "    let room", "    if draws_live_brush_art(&self.symbols, &self.brushes, n) {\n        return false;\n    }\n    let room");
        assert_eq!(hits_in(FILE, &src), []);
    }

    #[test]
    fn another_reach_or_another_function_does_not_add_the_effects() {
        let src = with(PLAIN, "    !overlaps", "    let room = room + room_of(n).reach(width, tip);\n    !overlaps");
        assert_eq!(lines_in(FILE, &src), [2]);
        let live = "fn other(&self, n: &Node) -> f64 {\n    self.brush_effects.reach(&self.symbols, &self.brushes, n)\n}\n";
        assert_eq!(lines_in(FILE, &format!("{PLAIN}{live}")), [2]);
        assert_eq!(lines_in(FILE, &with(PLAIN, "    !overlaps", &format!("{live}    !overlaps"))), [2]);
    }

    #[test]
    fn a_live_name_without_a_call_does_not_exempt_the_plain_reach() {
        let local = with(PLAIN, "    !overlaps", "    let reach_past_paths = 0.0;\n    !overlaps");
        assert_eq!(lines_in(FILE, &local), [2]);
        let param = with(PLAIN, "b: Rect)", "b: Rect, reach_past_paths: f64)");
        let param = with(&param, "b.inflate(room, room)", "b.inflate(room + reach_past_paths, room)");
        assert_eq!(lines_in(FILE, &param), [2]);
        let field = with(PLAIN, "b.inflate(room, room)", "b.inflate(room + self.reach_past_paths, room)");
        assert_eq!(lines_in(FILE, &field), [2]);
    }

    #[test]
    fn a_comparison_with_zero_is_not_reported() {
        for test in ["> 0.0", "<= 0.0", "== 0.0", "\n        > 0."] {
            let src = format!("fn brushed(n: &Node) -> bool {{\n    vectorcraft_brush::reach(&boxes(), n) {test}\n}}\n");
            assert_eq!(hits_in(FILE, &src), [], "{test}");
        }
        for test in ["> 0.0 + margin", "> 0.5", "> 0.0f64.max(margin)"] {
            let src = format!("fn far(n: &Node, margin: f64) -> bool {{\n    vectorcraft_brush::reach(&boxes(), n) {test}\n}}\n");
            assert_eq!(lines_in(FILE, &src), [2], "{test}");
        }
    }

    #[test]
    fn other_code_is_not_read() {
        for path in ["crates/brush/src/reach.rs", "crates/eps/src/tests.rs", "xtask/src/main.rs"] {
            assert_eq!(hits_in(path, PLAIN), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{PLAIN}}}\n")), []);
        assert_eq!(hits_in(FILE, &with(PLAIN, "vectorcraft_brush::reach_within", "vectorcraft_effects::type_reach_within")), []);
        assert_eq!(hits_in(FILE, &with(PLAIN, "vectorcraft_brush::reach_within", "vectorcraft_brush::instance_reach")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, PLAIN);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("brush-reach") && failed.contains("BrushArtBaker::reach"), "{failed}");
        let allowed = with(PLAIN, "    let room", "    // test-lint: allow brush-reach the plot draws no brush art\n    let room");
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
