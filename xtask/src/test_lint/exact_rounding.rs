//! The `exact-rounding` rule: an exact comparison of results that each round in their last bits.
//!
//! Two ways to reach one number round differently, so a test that leaves no room between them can fail
//! after a change to either way, or on another processor. The rule reports two comparisons in a test:
//!
//! - `culled.contains_rect(drawn)` in an assertion, when both boxes are measured from art
//!   ([`MEASURES`]). An edge that the two boxes share can be a last bit outside. An `assert_eq!` of
//!   `culled.union(drawn)` with `culled` asks for the same.
//! - `assert_eq!` of a value that the test reads with a `lerp` between two others.
//!
//! A box is followed through the locals, the functions and the closures of the file, and through a
//! `reduce` or `fold` that makes the union of boxes. A box that gets room (`inflate`) or another value,
//! one that is made of numbers and a containment that the condition denies are not reported.

use super::flow::{Callable, Span, arguments, binding, callables, called, is_method, locals, path_start, plain_closure, receiver, unborrowed};
use super::{
    File, Hit, Rule, calls_at, closure_body_start, contains, enclosing_open, is_assert_macro, is_assignment, is_ident, let_pattern_end, macro_calls,
    matching, norm, skip_ws, split_args, statement_end, words,
};

/// The functions that measure the box of art.
const MEASURES: &[&str] = &[
    "geometric_bounds",
    "geometric_bounds_with",
    "visual_bounds",
    "visual_bounds_with",
    "art_bounds",
    "art_bounds_on",
    "bounds_in_frame",
    "cull_bounds",
    "drawn_bounds",
    "effect_bounds",
    "reach_bounds",
    "reach_bounds_with",
];

/// The functions that mix two values.
const MIXES: &[&str] = &["lerp", "lerp_keep_model"];

/// Methods that give the box they are called on.
const SAME: &[&str] = &["unwrap", "expect", "unwrap_or_default", "unwrap_or_else", "ok_or", "ok_or_else", "clone"];

/// Functions of another file that give what their closure gives.
const RUNS: &[&str] = &["with_fonts_unchanged"];

/// How many locals and functions a value is followed through.
const STEPS: usize = 6;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    let has = |code: &[u8], names: &[&[u8]]| names.iter().any(|name| contains(code, name));
    if !has(m, &[b"contains_rect", b"lerp", b"union"]) {
        return vec![];
    }
    let art = Art { file, all: callables(m) };
    let mut hits = vec![];
    for t in &file.tests {
        let equals = has(&m[t.open..t.close], &[b"lerp", b"union"]);
        for call in macro_calls(m, t.open, t.close).iter().filter(|call| is_assert_macro(&call.name)) {
            let found = match call.args.as_slice() {
                [left, right, ..] if equals && call.name.ends_with("_eq") => art.equal(*left, *right).map(|(note, gates)| (note, gates, right.1)),
                [condition, ..] if call.name.ends_with("assert") => art.contained(*condition).map(|(note, gates)| (note, gates, condition.1)),
                _ => None,
            };
            if let Some((note, gates, end)) = found {
                let mut hit = file.hit(call.at, Rule::ExactRounding, &t.name, note.to_owned());
                hit.last = file.lines.of(end);
                hit.gates.extend(gates.into_iter().flat_map(|(from, to)| file.lines.of(from)..=file.lines.of(to)));
                hits.push(hit);
            }
        }
    }
    hits
}

struct Art<'a> {
    file: &'a File<'a>,
    all: Vec<Callable>,
}

/// A note, and the `let` statements and functions that lead to the values.
type Found = Option<(&'static str, Vec<Span>)>;

/// The `let` behind a local.
struct Bound {
    /// From the `let` to the end of the statement.
    statement: Span,
    value: Span,
    /// The place of the local in a tuple pattern.
    index: Option<usize>,
}

impl Art<'_> {
    /// A box in the condition that has to contain another one, both measured.
    fn contained(&self, (from, to): Span) -> Found {
        let m = &self.file.m;
        calls_at(m, from, to).into_iter().filter(|(_, name, method)| *method && name == "contains_rect").find_map(|(at, _, _)| {
            let outer = receiver(m, at);
            // `!a.contains_rect(b)`, `!(a.contains_rect(b) && …)` and `!boxes.any(|b| a.contains_rect(b))`.
            let around = std::iter::successors(Some(outer.0), |&at| {
                let open = enclosing_open(m, at).filter(|&open| open >= from)?;
                let name = open - m[from..open].iter().rev().take_while(|&&c| is_ident(c)).count();
                Some(if name < open && m[..name].ends_with(b".") { receiver(m, name).0.max(from) } else { name })
            });
            let compared = matching(m, skip_ws(m, at + "contains_rect".len())).map(|close| skip_ws(m, close + 1));
            let compared = compared.is_some_and(|next| m[next..].starts_with(b"==") || m[next..].starts_with(b"!="));
            // `wide == a.contains_rect(b)`, and with `!=`.
            let denied = |at: usize| [&b"!"[..], b"==", b"!="].iter().any(|sign| m[from..at].trim_ascii_end().ends_with(sign));
            if compared || around.into_iter().any(denied) {
                return None;
            }
            self.both(outer, *arguments(m, at).first()?)
        })
    }

    fn both(&self, outer: Span, inner: Span) -> Found {
        let mut gates = self.measured(outer, 0, None)?;
        gates.extend(self.measured(inner, 0, None)?);
        Some(("needs one measured box to contain another without room for rounding", gates))
    }

    /// A side of an `assert_eq!` that is a mix, with one that the test reads; or `a.union(b)` with `a`,
    /// which is equal when `a` contains `b`, or with `b`.
    fn equal(&self, left: Span, right: Span) -> Found {
        let m = &self.file.m;
        let text = |(from, to): Span| norm(&m[from..to]);
        [(left, right), (right, left)].into_iter().find_map(|(side, other)| {
            if let Some((at, _)) = self.last_call(side).1.filter(|(at, name)| name == "union" && m[..*at].trim_ascii_end().ends_with(b".")) {
                let (one, two) = (receiver(m, at), *arguments(m, at).first()?);
                return self.both(one, two).filter(|_| [one, two].into_iter().any(|own| text(own) == text(other)));
            }
            let mut gates = self.mixed(side, 0)?;
            gates.extend(self.read(other, 0)?);
            Some(("compares a value exactly with a mix of two others", gates))
        })
    }

    /// The statements behind a value that the test reads from something it made: a field, an entry or
    /// what a call gives. `None` for numbers, a constant, a local with one of them, a name that a loop
    /// or a closure binds, and another mix.
    fn read(&self, span: Span, steps: usize) -> Option<Vec<Span>> {
        let m = &self.file.m;
        if steps > STEPS || calls_at(m, span.0, span.1).iter().any(|(_, name, _)| MIXES.contains(&name.as_str())) {
            return None;
        }
        if let Some(bound) = self.bound(span) {
            let mut through = self.read(self.entry(&bound)?, steps + 1)?;
            through.push(bound.statement);
            return Some(through);
        }
        let (from, to) = unborrowed(m, span);
        let alone = m[from..to].iter().all(|&c| is_ident(c) || c == b'*');
        (!alone && locals(m, span).iter().any(|(at, name)| self.is_made(*at, name, 0))).then(Vec::new)
    }

    /// Whether the local can hold something that the test made: not a name that a loop binds, and not one
    /// whose value is numbers, a constant or other such locals.
    fn is_made(&self, at: usize, name: &str, steps: usize) -> bool {
        let m = &self.file.m;
        if steps > STEPS || binding(m, &self.all, name, at).is_some_and(|(from, _)| m[from..].starts_with(b"for")) {
            return false;
        }
        self.bound((at, at + name.len())).and_then(|bound| self.entry(&bound)).is_none_or(|(from, to)| {
            let calls = calls_at(m, from, to).into_iter();
            locals(m, (from, to)).iter().any(|(at, name)| self.is_made(*at, name, steps + 1))
                || calls.into_iter().any(|(at, _, method)| method || path_start(m, at) == at)
        })
    }

    /// The value of the local: its entry when the `let` takes a written tuple apart.
    fn entry(&self, bound: &Bound) -> Option<Span> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, bound.value);
        match bound.index.filter(|_| m[from..to].starts_with(b"(") && matching(m, from) == Some(to - 1)) {
            Some(index) => split_args(m, from + 1, to - 1).get(index).copied(),
            None => Some((from, to)),
        }
    }

    /// The statements that lead to the mix, when the expression is a `lerp` between its two ends.
    fn mixed(&self, span: Span, steps: usize) -> Option<Vec<Span>> {
        let m = &self.file.m;
        if steps > STEPS {
            return None;
        }
        let (own, call) = self.last_call(span);
        let Some((at, name)) = call else {
            let bound = self.bound(own).filter(|bound| bound.index.is_none())?;
            let mut through = self.mixed(bound.value, steps + 1)?;
            through.push(bound.statement);
            return Some(through);
        };
        if !MIXES.contains(&name.as_str()) {
            return None;
        }
        let mut parts = arguments(m, at);
        if m[..at].trim_ascii_end().ends_with(b".") {
            parts.insert(0, receiver(m, at));
        }
        let text = |span: Span| {
            let (from, to) = unborrowed(m, span);
            norm(&m[from..to])
        };
        let [first, second, .., share] = parts[..] else { return None };
        // `0.0`, and `0.0_f32`.
        let share = text(share).replace('_', "");
        let number = share.strip_suffix("f32").or_else(|| share.strip_suffix("f64")).unwrap_or(&share);
        let between = number.parse::<f64>().map_or(true, |t| t > 0.0 && t < 1.0);
        (between && text(first) != text(second)).then(Vec::new)
    }

    /// The statements that lead to the box, when it is measured from art and has no room added. With an
    /// `index`, the box is that entry of the tuple that the expression gives.
    fn measured(&self, span: Span, steps: usize, index: Option<usize>) -> Option<Vec<Span>> {
        if steps > STEPS {
            return None;
        }
        let m = &self.file.m;
        let (from, to) = unborrowed(m, span);
        if from >= to {
            return None;
        }
        if let Some(index) = index.filter(|_| m[from] == b'(' && matching(m, from) == Some(to - 1)) {
            return self.measured(*split_args(m, from + 1, to - 1).get(index)?, steps + 1, None);
        }
        let (own, call) = self.last_call((from, to));
        let Some((at, name)) = call else {
            let bound = self.bound(own).filter(|_| index.is_none())?;
            let mut through = self.measured(bound.value, steps + 1, bound.index)?;
            through.push(bound.statement);
            return Some(through);
        };
        if MEASURES.contains(&name.as_str()) {
            return index.is_none().then(Vec::new);
        }
        let method = m[..at].trim_ascii_end().ends_with(b".");
        if method && matches!(name.as_str(), "reduce" | "fold") {
            // The boxes are measured in front of the call or in its closure.
            let calls = calls_at(m, from, to);
            let any = |wanted: &dyn Fn(&str) -> bool| calls.iter().any(|(_, name, _)| wanted(name));
            let boxes = any(&|name| name.starts_with("union")) && any(&|name| MEASURES.contains(&name));
            return (boxes && !any(&|name| matches!(name, "inflate" | "inset")) && index.is_none()).then(Vec::new);
        }
        if RUNS.contains(&name.as_str()) {
            let step = *arguments(m, at).first()?;
            return self.measured(last_of(m, (plain_closure(m, step)?, step.1)), steps + 1, index);
        }
        let own = called(self.file, &self.all, &name, at);
        let [only] = own.as_slice() else { return None };
        let own = &self.all[*only];
        if is_method(own) != method {
            return None;
        }
        let value = tail(m, own);
        let mut through = self.measured(value, steps + 1, index)?;
        through.push(value);
        Some(through)
    }

    /// The expression without the [`SAME`] calls and `?` at its end, and the call that gives the whole of
    /// it: where its name starts, and the name.
    fn last_call(&self, span: Span) -> (Span, Option<(usize, String)>) {
        let m = &self.file.m;
        let (from, mut to) = unborrowed(m, span);
        loop {
            to = from + m[from..to].trim_ascii_end().len();
            if m[from..to].ends_with(b"?") {
                to -= 1;
                continue;
            }
            let open = m[from..to].ends_with(b")").then(|| enclosing_open(m, to - 1)).flatten().filter(|&open| open > from);
            let Some(open) = open else { return ((from, to), None) };
            let end = from + m[from..open].trim_ascii_end().len();
            let at = end - m[from..end].iter().rev().take_while(|&&c| is_ident(c)).count();
            let Some(name) = std::str::from_utf8(&m[at..end]).ok().filter(|name| !name.is_empty()) else { return ((from, to), None) };
            let before = m[from..at].trim_ascii_end();
            if SAME.contains(&name) && before.ends_with(b".") {
                to = from + before.len() - 1;
                continue;
            }
            return ((from, to), Some((at, name.to_owned())));
        }
    }

    /// The `let` behind an expression that is one local. `None` when the local or a field of it gets
    /// another value before the expression.
    fn bound(&self, span: Span) -> Option<Bound> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, span);
        let from = if m[from..to].starts_with(b"*") { from + 1 } else { from };
        let name = std::str::from_utf8(&m[from..to]).ok().filter(|name| name.bytes().all(is_ident) && !name.is_empty())?;
        let (at, source) = binding(m, &self.all, name, from)?;
        if !m[at..].starts_with(b"let") {
            return None;
        }
        let start = at + "let".len();
        let equals = let_pattern_end(m, start);
        let end = statement_end(m, equals);
        let (statement, value) = ((at, end), (skip_ws(m, equals + 1), end));
        if words(m, name.as_bytes(), end, from).into_iter().any(|own| gets_value(m, own)) {
            return None;
        }
        if source.is_some() {
            return Some(Bound { statement, value, index: None });
        }
        // `let (drawn, culled) = …`, or `let Some(drawn) = … else { … };`
        let open = skip_ws(m, start);
        let is_own = |&(from, to): &Span| {
            let own = m[from..to].trim_ascii();
            own.strip_prefix(b"mut ").unwrap_or(own).trim_ascii() == name.as_bytes()
        };
        if m.get(open) == Some(&b'(') {
            let index = split_args(m, open + 1, matching(m, open)?).iter().position(is_own)?;
            return Some(Bound { statement, value, index: Some(index) });
        }
        let inside = open + "Some(".len();
        let refused = let_pattern_end(m, value.0);
        let some = m[open..].starts_with(b"Some(") && matching(m, inside - 1).is_some_and(|close| is_own(&(inside, close)));
        (some && m[refused..].starts_with(b"else")).then_some(Bound { statement, value: (value.0, refused), index: None })
    }
}

/// Whether the name at `at`, or a field of it, gets a value: `b = …`, `b.x0 -= …`.
fn gets_value(m: &[u8], at: usize) -> bool {
    let place = m[at..].iter().take_while(|&&c| is_ident(c) || c == b'.').count();
    let next = skip_ws(m, at + place);
    let compound = matches!(m.get(next), Some(b'+' | b'-' | b'*' | b'/')) && m.get(next + 1) == Some(&b'=');
    compound || is_assignment(m, next)
}

/// The last expression of a function or a closure.
fn tail(m: &[u8], callable: &Callable) -> Span {
    let (open, close) = callable.body;
    let from = if callable.scope.is_some() { closure_body_start(m, open, close + 1) } else { open };
    last_of(m, (from, close + 1))
}

/// The last expression of a block, or the whole expression when it is not one block.
fn last_of(m: &[u8], (from, to): Span) -> Span {
    let Some(close) = matching(m, from).filter(|&close| m[from] == b'{' && m[close + 1..to.max(close + 1)].trim_ascii().is_empty()) else {
        return (from, to);
    };
    let mut from = from + 1;
    loop {
        let end = statement_end(&m[..close], from);
        if end >= close {
            return (skip_ws(m, from).min(close), close);
        }
        from = end + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "exact-rounding").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    const DRAWN: &str = "let drawn = expand(&n).geometric_bounds().unwrap();\n";
    const CULLED: &str = "let culled = cull_bounds(&symbols, &n).unwrap();\n";
    /// Both boxes from one closure.
    const MEASURED: &str = "let measured = |n: Node| {\n    let drawn = expand(&n).geometric_bounds().unwrap();\n    \
                            (drawn, cull_bounds(&symbols, &n).unwrap())\n};\n";
    const REACH: &str = "fn reach(n: &Node) -> Rect {\n    n.visual_bounds().unwrap()\n}\n";

    #[test]
    fn a_measured_box_that_has_to_contain_another_is_reported() {
        let both = format!("{DRAWN}{CULLED}");
        for body in [
            format!("{both}assert!(culled.contains_rect(drawn), \"{{culled:?}}\");"),
            format!("{both}assert!(drawn.x1 > 5.0 && culled.contains_rect(drawn));"),
            format!("{both}assert!(drawn != culled && (culled.contains_rect(drawn)));"),
            format!("{CULLED}assert!(!empty && nodes.iter().all(|n| culled.contains_rect(n.visual_bounds().unwrap())));"),
            format!("{both}let art = &drawn;\nassert!(culled.contains_rect(*art));"),
            "assert!(a.visual_bounds()?.contains_rect(b.geometric_bounds_with(&symbols).expect(\"art\")));".to_owned(),
            "let Some(drawn) = n.visual_bounds() else { panic!(\"art\") };\nassert!(m.art_bounds().unwrap().contains_rect(drawn));".to_owned(),
            format!("{MEASURED}let (drawn, culled) = measured(image);\nassert!(culled.contains_rect(drawn));"),
            "let reach = |n: &Node| cull_bounds(&symbols, n).unwrap();\nassert!(reach(&a).contains_rect(reach(&b)));".to_owned(),
            format!(
                "{CULLED}let drawn = copies.iter().filter_map(|c| c.visual_bounds()).reduce(|a, b| a.union(b)).unwrap_or_else(|| panic!(\"art\"));\n\
                 assert!(culled.contains_rect(drawn));"
            ),
            format!(
                "{CULLED}let drawn = copies.iter().fold(None, |all, c| union_opt(all, cull_bounds(&symbols, c))).unwrap();\n\
                 assert!(culled.contains_rect(drawn));"
            ),
            format!("{both}assert_eq!(culled.union(drawn), culled, \"it holds the art\");"),
            format!("{both}assert_eq!(drawn.union(culled), culled);"),
            format!("{both}assert_eq!(culled.union /* the art */ (drawn), culled);"),
            "let culled = cull_bounds(&symbols, &n);\nlet drawn = n.visual_bounds();\nassert!(culled.unwrap().contains_rect(drawn.unwrap()));"
                .to_owned(),
            "let (whole, cull) = with_fonts_unchanged(|| {\n    let r = Renderer::new();\n    (art_bounds(&d), r.effect_bounds(&symbols, &n))\n});\n\
             let (whole, cull) = (whole.unwrap(), cull.unwrap());\nassert!(cull.contains_rect(whole) && cull.height() > whole.height());"
                .to_owned(),
            "let cull = with_fonts_unchanged(move || cull_bounds(&symbols, &n));\nassert!(cull.unwrap().contains_rect(n.visual_bounds().unwrap()));"
                .to_owned(),
            "let page = clip.geometric_bounds().ok_or(\"no page\")?;\nassert!(page.contains_rect(n.geometric_bounds().ok_or(\"no art\")?));"
                .to_owned(),
        ] {
            assert_eq!(in_test(&body), 1, "{body}");
        }
        let helper = format!("{REACH}#[test]\nfn t() {{\n    assert!(reach(&a).contains_rect(reach(&b)));\n}}\n");
        assert_eq!(hits(&helper).len(), 1, "a function of the file");
    }

    #[test]
    fn a_box_with_room_or_of_numbers_is_not_reported() {
        let both = format!("{DRAWN}{CULLED}");
        for body in [
            format!("{both}assert!(culled.inflate(1e-9, 1e-9).contains_rect(drawn));"),
            format!("{both}assert!(culled.contains_rect(drawn.inset(1e-9)));"),
            format!("{both}let room = culled.inflate(1e-9, 1e-9);\nassert!(room.contains_rect(drawn));"),
            format!(
                "{MEASURED}let (drawn, mut culled) = measured(image);\nculled = culled.inflate(1e-9, 1e-9);\nassert!(culled.contains_rect(drawn));"
            ),
            format!("{DRAWN}let mut culled = cull_bounds(&symbols, &n).unwrap();\nculled.x0 -= 1e-9;\nassert!(culled.contains_rect(drawn));"),
            format!("{both}assert!(!culled.contains_rect(drawn));"),
            format!("{both}assert!(!(culled.contains_rect(drawn) && drawn.contains_rect(culled)));"),
            format!("{CULLED}assert!(!nodes.iter().any(|n| culled.contains_rect(n.visual_bounds().unwrap())));"),
            format!("{both}assert!(culled.contains_rect(drawn) == wide);"),
            format!("{both}assert!(wide == culled.contains_rect(drawn));"),
            format!("{both}assert!(wide != (culled.contains_rect(drawn)));"),
            format!("{both}assert_eq!(culled.contains_rect(drawn), wide);"),
            format!("{both}let inside = culled.contains_rect(drawn);"),
            format!("{both}assert_eq!(culled.union(drawn), page);"),
            format!(
                "{CULLED}let drawn = copies.iter().fold(None, |all, c| union_opt(all, c.visual_bounds().map(|b| b.inset(1e-9)))).unwrap();\n\
                 assert!(culled.contains_rect(drawn));"
            ),
            format!("{DRAWN}assert!(Rect::new(0.0, 0.0, 9.0, 9.0).contains_rect(drawn));"),
            format!("{DRAWN}let page = doc.artboards[0].rect;\nassert!(page.contains_rect(drawn));"),
            // The entry of the tuple that is made of numbers.
            "let (page, art) = (Rect::new(0.0, 0.0, 9.0, 9.0), n.visual_bounds().unwrap());\nassert!(page.contains_rect(art));".to_owned(),
            // The boxes of controls on the screen.
            "assert!(panel.rect(\"Swatches\").contains_rect(panel.rect(\"Ink\")));".to_owned(),
            format!("{DRAWN}for page in pages {{\n    assert!(page.contains_rect(drawn));\n}}"),
        ] {
            assert_eq!(in_test(&body), 0, "{body}");
        }
        let method = format!("{REACH}#[test]\nfn t() {{\n    assert!(page.reach().contains_rect(reach(&b)));\n}}\n");
        assert!(hits(&method).is_empty(), "a method with the name of a function of the file");
    }

    #[test]
    fn a_value_compared_with_a_mix_of_two_others_is_reported() {
        for (body, found) in [
            ("assert_eq!(inked.stops[3].color, Color::lerp(&black, &cyan, 0.5));", 1),
            ("assert_eq!(from.lerp(to, t), anchors[1].p, \"at {t}\");", 1),
            ("let half = Color::lerp(&black, &cyan, 0.5);\nassert_eq!(stop.color, half);", 1),
            ("let mid = inked.stops[3].color;\nassert_eq!(mid, Color::lerp(&black, &cyan, 0.5));", 1),
            // An end of the mix, a mix of a value with itself, and a distance.
            ("assert_eq!(stop.color, Color::lerp(&black, &cyan, 0.0));", 0),
            ("assert_eq!(stop.color, Color::lerp(&black, &cyan, 1.0));", 0),
            ("assert_eq!(anchors[1].p, a.lerp(b, 0.0_f32));", 0),
            ("assert_eq!(anchors[1].p, a.lerp(b, 1f64));", 0),
            ("assert_eq!(anchors[1].p, a.lerp(b, 0.5_f64));", 1),
            ("assert_eq!(stop.color, green.lerp(&green, 0.3));", 0),
            ("assert!(apart(stop.color, Color::lerp(&black, &cyan, 0.5)) < 1e-6);", 0),
            ("assert_ne!(stop.color, Color::lerp(&black, &cyan, 0.5));", 0),
            // The `lerp` is under test.
            ("assert_eq!(Color::lerp(&black, &white, 0.5), Color::gray(0.5));", 0),
            ("let want = Color::gray(0.5);\nassert_eq!(Color::lerp(&black, &white, 0.5), want);", 0),
            ("for (t, want) in [(0.25, a), (0.5, b)] {\n    assert_eq!(p.lerp(q, t), want);\n}", 0),
            ("let w = 10.0;\nassert_eq!(a.lerp(b, 0.5), Point::new(w / 2.0, 0.0));", 0),
            ("let w = 10.0;\nlet x = w / 2.0;\nassert_eq!(a.lerp(b, 0.5), Point::new(x, 0.0));", 0),
            ("let w = made.width();\nlet x = w / 2.0;\nassert_eq!(a.lerp(b, 0.5), Point::new(x, 0.0));", 1),
            ("for case in cases {\n    assert_eq!(p.lerp(q, case.t), case.want);\n}", 0),
            ("let (half, _) = (Color::gray(0.5), stop.color);\nassert_eq!(Color::lerp(&black, &white, 0.5), half);", 0),
            ("assert_eq!(a.lerp(&b, 0.25), b.lerp(&a, 0.75));", 0),
        ] {
            assert_eq!(in_test(body), found, "{body}");
        }
    }

    #[test]
    fn the_hit_is_the_assertion_with_what_leads_to_its_boxes() {
        let src = format!(
            "{REACH}#[test]\nfn t() {{\nlet other = 1;\nlet drawn =\n    reach(&n);\n{CULLED}assert!(\n    culled\n        .contains_rect(drawn),\n    \
             \"art\"\n);\n}}\n"
        );
        let found = hits(&src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(10, "t", "needs one measured box to contain another without room for rounding")]);
        for (line, changed) in [(1, false), (2, true), (5, false), (6, false), (7, true), (8, true), (9, true), (10, true), (12, true), (14, false)] {
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("exact-rounding") && failed.contains("inflate(1e-9, 1e-9)"), "{failed}");
        let allowed = src.replace("assert!(", "// test-lint: allow exact-rounding both boxes are the same call\nassert!(");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
