//! The `bent-closing-edge` rule: open subpaths that are closed for their fill by setting `closed`.
//!
//! A fill closes an open subpath with a straight line. The first anchor of an open subpath can have an
//! incoming handle and the last one an outgoing handle, which the subpath does not draw. With `closed`
//! alone set, both handles bend the new edge, so the area differs from the fill.
//! `SubPath::closed_for_fill` moves these handles onto their anchors and closes the subpath.
//!
//! The rule reads the code that ships and reports three forms:
//!
//! - `closed` set from a measure of the area ([`MEASURES`]), or set to `true` in an `if` that has one in
//!   its condition;
//! - `closed = true` for each entry of a list of `subpaths`, directly in the body of a `for` loop or a
//!   `for_each` or `map` closure, or in an `if !sp.closed` in that body;
//! - `SubPath { closed: true, ..other }`, also with a measure as the value.
//!
//! It leaves out a block that also assigns `h_in` and `h_out`, or that assigns `h_in` and calls `pop` to
//! join ends that meet. It leaves out the subpaths of a path that `from_bezpath` makes, which has no such
//! handles. For `SubPath { closed: true, ..other }` it leaves out the value only when the handles are those of
//! `other` or of the new subpath, directly or through one local. It does not report `closed` set on one subpath
//! without a measure: Close Path and Join keep the handles, which the artist can see. It does not follow
//! `subpaths` through a local, or a measure that a local holds. It reads the condition of the innermost
//! block alone. It does not check which anchors get the handles, or whether an assignment puts a subpath of
//! another path into the one from `from_bezpath`.

use super::flow::{Callable, Source, Span, arguments, bare, binding, callables, plain_let, receiver, source, unborrowed, whole_call};
use super::loops::{loops, shipped};
use super::os_paths::grouping_paren;
use super::{
    File, Hit, Rule, arm_end, calls_at, closure_body_end, closure_body_start, closure_param_patterns, closure_params_end, contains, enclosing_block,
    enclosing_open, is_assignment, is_ident, matching, name_at, name_byte, norm, skip_ws, split_args, statement_start, words,
};

/// What tells whether a fill covers anything.
const MEASURES: [&str; 5] = ["encloses_area", "subpath_without_area", "fills_nothing", "area", "try_area"];

/// The methods whose closure gets each entry of a list to change.
const EACH: [&str; 2] = ["for_each", "map"];

/// The methods that add entries to a list.
const ADDS: [&str; 4] = ["push", "insert", "extend", "append"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let named = |name: &str| contains(&file.m, name.as_bytes());
    if !named("closed") || !["subpaths", "SubPath"].iter().chain(&MEASURES).any(|name| named(name)) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let all = callables(m);
    let passes = passes(m, &all);
    let set = words(m, b"closed", 0, m.len()).into_iter().filter(|&at| closes_for_fill(m, &all, &passes, at));
    let mut places: Vec<usize> = set.chain(words(m, b"SubPath", 0, m.len()).into_iter().filter(|&at| copies_closed(m, &all, at))).collect();
    places.sort_unstable();
    let note = "the handles past the ends of an open subpath bend the edge that closes it";
    places.into_iter().map(|at| file.hit(at, Rule::BentClosingEdge, "", note.to_owned())).collect()
}

/// Code that runs for each entry of a list of `subpaths`.
struct Pass {
    /// The name of the entry.
    entry: String,
    /// The body, without the braces around it.
    body: Span,
    /// Whether the entries can have handles past their ends.
    handles: bool,
}

/// The loops and closures of `m` that run over `subpaths`.
fn passes(m: &[u8], all: &[Callable]) -> Vec<Pass> {
    let counted = loops(m).into_iter().filter_map(|l| {
        let over = l.over(m)?;
        let pattern = m[l.start + "for".len()..over - "in".len()].trim_ascii();
        Some((pattern, (over, l.open), (l.open + 1, l.close)))
    });
    let each = calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && EACH.contains(&name.as_str())).filter_map(|(at, ..)| {
        let &[(from, to)] = arguments(m, at).as_slice() else { return None };
        let pipe = skip_ws(m, from);
        let pipe = if m[pipe..to].starts_with(b"move") { skip_ws(m, pipe + "move".len()) } else { pipe };
        let list = closure_params_end(m, pipe, to).filter(|_| m.get(pipe) == Some(&b'|'))?;
        let end = closure_body_end(m, pipe, to)? + 1;
        let body = closure_body_start(m, list, end);
        let inner = if m.get(body) == Some(&b'{') && matching(m, body) == Some(end - 1) { (body + 1, end - 1) } else { (body, end) };
        Some((&m[pipe + 1..list], receiver(m, at), inner))
    });
    // In the chain itself: `rows.iter().take(path.subpaths.len())` runs over other entries.
    let over_subpaths = |&(_, over, _): &(&[u8], Span, Span)| words(m, b"subpaths", over.0, over.1).into_iter().any(|at| is_outer(m, over, at));
    let found = counted.chain(each).filter(over_subpaths);
    found.filter_map(|(pattern, over, body)| Some(Pass { entry: entry_name(pattern)?, body, handles: !is_from_bezpath(m, all, over) })).collect()
}

/// Whether `at` is in no bracket that `span` opens, other than parentheses that only group.
fn is_outer(m: &[u8], span: Span, at: usize) -> bool {
    let mut inside = at;
    while let Some(open) = enclosing_open(m, inside).filter(|&open| open >= span.0) {
        if m[open] != b'(' || !grouping_paren(m, open) {
            return false;
        }
        inside = open;
    }
    true
}

/// The name in `sp`, `mut sp` or `sp: &mut SubPath`. `None` for another pattern.
fn entry_name(pattern: &[u8]) -> Option<String> {
    let text = String::from_utf8_lossy(pattern);
    let &[only] = closure_param_patterns(&text).as_slice() else { return None };
    let only = only.trim();
    let name = only.strip_prefix("mut ").unwrap_or(only).trim_start();
    (!name.is_empty() && name.bytes().all(name_byte)).then(|| name.to_owned())
}

/// Whether the subpath or the list at `place` is in a path that `from_bezpath` makes, directly or through
/// one local. A list with a `chain` can have entries of another path.
fn is_from_bezpath(m: &[u8], all: &[Callable], place: Span) -> bool {
    let (mut from, mut to) = bare(m, place);
    // `(&mut edge.subpaths).into_iter()` starts with a group too.
    while m[from..to].starts_with(b"(") && grouping_paren(m, from) {
        (from, to) = unborrowed(m, (from + 1, to));
    }
    let outer: Vec<String> = calls_at(m, from, to).into_iter().filter(|&(at, ..)| is_outer(m, (from, to), at)).map(|(_, name, _)| name).collect();
    if outer.iter().any(|name| name == "chain") {
        return false;
    }
    if outer.iter().any(|name| name == "from_bezpath") {
        return true;
    }
    let len = m[from..to].iter().take_while(|&&c| is_ident(c)).count();
    let local = &m[from..from + len];
    let Some(Source::Let(value)) = source(m, all, &String::from_utf8_lossy(local), from) else { return false };
    // A subpath that is added to the local can be from another path.
    let adds = |(at, name, method): (usize, String, bool)| {
        method
            && ADDS.contains(&name.as_str())
            && m[receiver(m, at).0..at].strip_prefix(local).is_some_and(|rest| rest.trim_ascii_start().starts_with(b"."))
    };
    whole_call(m, value).is_some_and(|(_, name)| name == "from_bezpath") && !calls_at(m, value.1, from).into_iter().any(adds)
}

/// Whether the `closed` at `at` is a field that is set because the fill closes the subpath.
fn closes_for_fill(m: &[u8], all: &[Callable], passes: &[Pass], at: usize) -> bool {
    let after = skip_ws(m, at + "closed".len());
    let equals = if m.get(after) == Some(&b'|') { after + 1 } else { after };
    if !m[..at].trim_ascii_end().ends_with(b".") || !is_assignment(m, equals) {
        return false;
    }
    let Some((open, head)) = enclosing_block(m, at) else { return false };
    let block = (open + 1, matching(m, open).unwrap_or(m.len()));
    let place = receiver(m, at);
    // The innermost loop or closure whose entry is closed.
    let entry = |pass: &&Pass| pass.body.0 <= at && at < pass.body.1 && pass.entry.as_bytes() == &m[place.0..place.1];
    let pass = passes.iter().filter(entry).max_by_key(|pass| pass.body.0);
    if pass.map_or_else(|| is_from_bezpath(m, all, place), |pass| !pass.handles) {
        return false;
    }
    let value = (equals + 1, arm_end(m, equals + 1));
    let shut = m[value.0..value.1].trim_ascii() == b"true";
    // `if`, `else if` and `let changed = if`.
    let checked = || words(m, b"if", head, open).first().is_some_and(|&from| measures(m, (from, open)));
    if measures(m, value) || shut && checked() {
        return !sets_handles(m, block, &|_| true);
    }
    // In the body itself, or in its `if !sp.closed`. Another block can have another reason to close the subpath.
    let direct = |pass: &Pass| {
        let if_words = words(m, b"if", head, open);
        let still_open = if_words.last().filter(|&&from| norm(&m[from..open]) == format!("if!{}.closed", pass.entry));
        let around = if let Some(&from) = still_open { enclosing_block(m, from).map(|(open, _)| open) } else { Some(open) };
        around.is_some_and(|open| open < pass.body.0)
    };
    shut && pass.is_some_and(|pass| direct(pass) && !sets_handles(m, pass.body, &|_| true))
}

/// Whether the code measures an area.
fn measures(m: &[u8], (from, to): Span) -> bool {
    calls_at(m, from, to).iter().any(|(_, name, _)| MEASURES.contains(&name.as_str()))
}

/// Whether the code takes care of both handles itself: it assigns them to close the subpath with a straight
/// line, or it joins ends that meet, where it takes the last anchor away and gives its `h_in` to the first.
/// Only a handle or a `pop` at an offset that `counts` takes is one.
fn sets_handles(m: &[u8], (from, to): Span, counts: &dyn Fn(usize) -> bool) -> bool {
    let sets = |name: &[u8]| words(m, name, from, to).into_iter().any(|at| is_assignment(m, skip_ws(m, at + name.len())) && counts(at));
    sets(b"h_in") && (sets(b"h_out") || calls_at(m, from, to).iter().any(|(at, name, method)| *method && name == "pop" && counts(*at)))
}

/// Whether the `SubPath` at `at` starts a value that is closed and takes its anchors from another subpath.
fn copies_closed(m: &[u8], all: &[Callable], at: usize) -> bool {
    let open = skip_ws(m, at + "SubPath".len());
    let before = m[..at].trim_ascii_end();
    // The `SubPath` of a file format has other fields.
    let ours = before.strip_suffix(b"::").is_none_or(|path| path.ends_with(b"geom") || path.ends_with(b"geom::path"));
    let Some(close) = matching(m, open).filter(|_| ours && m.get(open) == Some(&b'{')) else { return false };
    let fields: Vec<Span> = split_args(m, open + 1, close).into_iter().map(|(from, to)| (skip_ws(m, from).min(to), to)).collect();
    let named = |name: &[u8]| {
        fields.iter().find_map(|&(from, to)| {
            let after = skip_ws(m, from + name.len());
            (m[from..to].starts_with(name) && m.get(after) == Some(&b':')).then_some((after + 1, to))
        })
    };
    // A pattern ends with `..` alone.
    let base = fields.iter().find(|&&(from, to)| m[from..to].strip_prefix(b"..").is_some_and(|base| !base.trim_ascii().is_empty()));
    let copies = base.is_some_and(|&(from, to)| !is_from_bezpath(m, all, (from + "..".len(), to)));
    let closed = named(b"closed").is_some_and(|value| m[value.0..value.1].trim_ascii() == b"true" || measures(m, value));
    closed && copies && named(b"anchors").is_none() && !base.is_some_and(|&(from, _)| straightens(m, all, at, from + "..".len()))
}

/// The first name of the expression from `from`: `s` of `(s.anchors[0])`, `(*s).anchors` and `(&mut s).anchors`.
fn first_name(m: &[u8], from: usize) -> Span {
    let mut at = from;
    loop {
        at += m[at..].iter().take_while(|&&c| c.is_ascii_whitespace() || b"(&*".contains(&c)).count();
        let (start, end) = name_at(m, at);
        if &m[start..end] != b"mut" {
            return (start, end);
        }
        at = end;
    }
}

/// Whether the block around the `SubPath` at `at` sets the handles of the subpath that it copies, which starts at
/// `base`, or those of the copy.
fn straightens(m: &[u8], all: &[Callable], at: usize, base: usize) -> bool {
    let Some((open, _)) = enclosing_block(m, at) else { return false };
    let block = (open + 1, matching(m, open).unwrap_or(m.len()));
    let copy = words(m, b"let", block.0, at).pop().and_then(|bound| plain_let(m, bound)).filter(|(_, value)| value.0 <= at && at < value.1);
    let (from, to) = first_name(m, base);
    let copied = String::from_utf8_lossy(&m[from..to]).into_owned();
    let root = |at: usize| first_name(m, receiver(m, at).0);
    let is_either = |at: usize| {
        let (from, to) = root(at);
        m[from..to] == *copied.as_bytes() || copy.as_ref().is_some_and(|(copy, _)| m[from..to] == *copy.as_bytes())
    };
    // The `a` of `if let Some(a) = s.anchors.last_mut()` is an anchor of `s`.
    let is_anchor = |at: usize| {
        let (from, to) = root(at);
        binding(m, all, &String::from_utf8_lossy(&m[from..to]), from).is_some_and(|(bound, _)| {
            let end = m[bound..].iter().position(|c| b";{".contains(c)).map_or(m.len(), |len| bound + len);
            words(m, b"anchors", statement_start(m, 0, bound), end).into_iter().any(is_either)
        })
    };
    sets_handles(m, block, &|at| is_either(at) || is_anchor(at))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/flatten/src/apply.rs";

    fn hits(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "bent-closing-edge").collect()
    }

    /// The lines of the hits in a function with `body`, whose first line is 1.
    fn lines(body: &str) -> Vec<usize> {
        hits(FILE, &format!("fn closed(path: &mut PathData, bp: &BezPath, rule: FillRule) {{\n{body}\n}}\n")).iter().map(|h| h.line - 1).collect()
    }

    #[test]
    fn a_subpath_closed_by_a_measure_of_its_area_is_reported() {
        for body in [
            "for sp in path.subpaths.iter_mut().filter(|s| !s.closed) {\nsp.closed = po::encloses_area(sp);\n}",
            "let sp = &mut path.subpaths[0];\nsp.closed = !subpath_without_area(sp, rule);",
            "let sp = &mut path.subpaths[0];\nsp.closed |= po::encloses_area(sp)\n    || po::area(&PathData::single(sp.clone()), rule) > 0.0;",
            "if po::encloses_area(&path.subpaths[0]) {\npath.subpaths[0].closed = true;\n}",
            "if path.is_empty() {} else if !subpath_without_area(&path.subpaths[0], rule) {\npath.subpaths[0].closed = true;\n}",
            "let shut = if po::encloses_area(&path.subpaths[0]) {\npath.subpaths[0].closed = true;\ntrue\n} else { false };",
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
    }

    #[test]
    fn a_list_of_subpaths_closed_as_a_whole_is_reported() {
        for body in [
            "let mut edge = path.clone();\nedge.subpaths.iter_mut().for_each(|s| s.closed = true);",
            "path.subpaths.iter_mut()\n.for_each(move |sp| sp.closed = true);",
            "path.subpaths.iter_mut().for_each(|sp| if !sp.closed {\nsp.closed = true; });",
            "path.subpaths\n.iter_mut().filter(|s| !s.closed).for_each(|s: &mut SubPath| { s.closed = true; });",
            "for sp in &mut path.subpaths {\nsp.closed = true;\n}",
            "for sp in (&mut path.subpaths) {\nsp.closed = true;\n}",
            "(&mut path.subpaths).into_iter()\n.for_each(|sp| sp.closed = true);",
            "for sp in &mut path.subpaths { if !sp.closed {\nsp.closed = true;\n} }",
            "for sp in &mut path.subpaths { sp.anchors[0].h_in = sp.anchors[0].p;\nsp.closed = true;\n}",
            "let mut edge = PathData::from_bezpath(bp); edge.subpaths.push(line);\nedge.subpaths.iter_mut().for_each(|s| s.closed = true);",
            "let path = &*path;\nlet shut = path.subpaths.iter().cloned().map(|mut s| { s.closed = true; s }).collect();",
            "let mut edge = joined(path, &PathData::from_bezpath(bp));\nedge.subpaths.iter_mut().for_each(|s| s.closed = true);",
            "let mut edge = PathData::from_bezpath(bp);\nedge.subpaths.iter_mut().chain(&mut path.subpaths).for_each(|s| s.closed = true);",
        ] {
            assert_eq!(lines(body), [2], "{body}");
        }
    }

    #[test]
    fn a_closed_copy_of_a_subpath_is_reported() {
        for value in [
            "SubPath { closed: true, ..s.clone() }",
            "craft_geom::SubPath { closed: true, ..s.clone() }",
            "craft_geom::path::SubPath { closed: true, ..s.clone() }",
            "SubPath { closed: po::encloses_area(s), ..s.clone() }",
        ] {
            assert_eq!(lines(&format!("let s = &path.subpaths[0];\nlet shut = {value};")), [2], "{value}");
        }
        let straight =
            "let mut s = path.subpaths[0].clone(); { s.anchors[0].h_in = s.anchors[0].p; HOUT }\nlet shut = SubPath { closed: true, ..s };";
        assert_eq!(lines(&straight.replace("HOUT", "")), [2], "the last handle still bends the edge");
        let both = straight.replace("HOUT", "if let Some(a) = s.anchors.last_mut() { a.h_out = a.p; }");
        assert_eq!(lines(&both), [0; 0], "both handles are on their anchors");
        assert_eq!(lines(&both.replace("..s }", "..other.clone() }")), [2], "the handles of another subpath");
        for (last, found) in [
            ("s.anchors[n].h_out = s.anchors[n].p;", 0),
            ("(s.anchors[n]).h_out = s.anchors[n].p;", 0),
            ("(*s).anchors[n].h_out = s.anchors[n].p;", 0),
            ("(&mut s).anchors[n].h_out = s.anchors[n].p;", 0),
            ("let last = &mut s.anchors[n]; last.h_out = last.p;", 0),
            ("for a in &mut s.anchors { a.h_out = a.p; }", 0),
            ("s.anchors.iter_mut().for_each(|a| a.h_out = a.p);", 0),
            ("s.anchors.pop();", 0),
            // The last handle of `s` still bends the edge.
            ("other.anchors[n].h_out = other.anchors[n].p;", 1),
            ("(other.anchors[n]).h_out = other.anchors[n].p;", 1),
            ("if let Some(a) = other.anchors.last_mut() { a.h_out = a.p; }", 1),
            ("for a in &mut other.anchors { a.h_out = a.p; }", 1),
            ("other.anchors.pop();", 1),
        ] {
            assert_eq!(lines(&straight.replace("HOUT", last)).len(), found, "{last}");
        }
        let copy = "let mut shut = SubPath { closed: true, ..s.clone() };\nlet last = shut.anchors.len() - 1;\n\
                    shut.anchors[0].h_in = shut.anchors[0].p;\nshut.anchors[last].h_out = shut.anchors[last].p;";
        assert_eq!(lines(copy), [0; 0], "the handles of the copy");
        assert_eq!(lines(&format!("{both}\nlet other = || {{ SubPath {{ closed: true, ..path.subpaths[1].clone() }} }};")), [3], "another block");
    }

    #[test]
    fn subpaths_without_handles_past_their_ends_are_not_reported() {
        for body in [
            "let mut edge = craft_geom::PathData::from_bezpath(bp);\nedge.subpaths.iter_mut().for_each(|sp| sp.closed = true);",
            "let meets = |bp: &BezPath| {\nlet mut edge = PathData::from_bezpath(bp);\nfor sp in &mut edge.subpaths {\nsp.closed = true;\n}\n};",
            "let mut edge = PathData::from_bezpath(bp);\nfor sp in (&mut edge.subpaths) {\nsp.closed = true;\n}",
            "let mut edge = PathData::from_bezpath(bp);\n(&mut edge.subpaths).into_iter().for_each(|sp| sp.closed = true);",
            "let shut = PathData::from_bezpath(bp).subpaths.into_iter().map(|mut s| { s.closed = true; s });",
            "let mut edge = PathData::from_bezpath(bp);\nfor sp in &mut edge.subpaths {\nif po::encloses_area(sp) {\nsp.closed = true;\n}\n}",
            "let mut edge = PathData::from_bezpath(bp);\nedge.subpaths[0].closed = po::encloses_area(&edge.subpaths[0]);",
            "let shut = SubPath { closed: true, ..PathData::from_bezpath(bp).subpaths.remove(0) };",
            "for sp in &mut path.subpaths {\nif let Some(l) = sp.anchors.pop() { sp.anchors[0].h_in = l.h_in; }\nsp.closed = true;\n}",
            "for sp in &mut path.subpaths {\nstraighten(|a, b| { a.h_in = a.p; b.h_out = b.p; });\nsp.closed = true;\n}",
            "for sp in &mut path.subpaths {\nif po::encloses_area(sp) {\nsp.anchors[0].h_in = sp.anchors[0].p;\nif let Some(a) = sp.anchors.last_mut() { a.h_out = a.p; }\nsp.closed = true;\n}\n}",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    #[test]
    fn subpaths_closed_for_another_reason_are_not_reported() {
        for body in [
            "path.subpaths[0].closed = true;",
            "for sp in &mut path.subpaths {\nif ends_meet(sp) {\nsp.closed = true;\n}\n}",
            "for sp in &mut path.subpaths {\nlast.closed = true;\nsp.closed = false;\n}",
            "for sp in &mut path.subpaths {\nif po::encloses_area(sp) {\n*sp = sp.closed_for_fill();\n}\n}",
            "polys.iter_mut().for_each(|p| p.closed = true);",
            "for row in rows.iter_mut().take(path.subpaths.len()) {\nrow.closed = true;\n}",
            "path.subpaths.iter_mut().for_each(|sp| sp.closed = closed);",
            "path.subpaths.iter_mut().for_each(close);",
            "let same = path.subpaths[0].closed == po::encloses_area(&path.subpaths[0]);",
            "let square = SubPath { anchors: corners(), closed: true };",
            "let square = SubPath { anchors: corners(), closed: true, ..SubPath::default() };",
            "let shut = cd::SubPath { closed: true, ..s.clone() };",
            "let shut = matches!(path.subpaths[0], SubPath { closed: true, .. });",
        ] {
            assert_eq!(lines(body), [0; 0], "{body}");
        }
    }

    const LOOP: &str = "fn closed(path: &mut PathData) {\n    for sp in &mut path.subpaths {\n        sp.closed = true;\n    }\n}\n";

    #[test]
    fn only_code_that_ships_is_read() {
        assert_eq!(hits(FILE, LOOP).len(), 1);
        assert_eq!(hits(FILE, &format!("#[cfg(test)]\nmod tests {{\n{LOOP}}}\n")).len(), 0);
        assert_eq!(hits("crates/flatten/src/apply/tests.rs", LOOP).len(), 0);
    }

    #[test]
    fn a_hit_takes_a_reason() {
        let found = hits(FILE, LOOP);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        assert!(touches(&found[0], Some(&[3].into())) && !touches(&found[0], Some(&[1].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("bent-closing-edge") && failed.contains("closed_for_fill"), "{failed}");
        let allowed = LOOP
            .replace("        sp.closed", "        // test-lint: allow bent-closing-edge the loops are drawn with these handles\n        sp.closed");
        assert_ne!(allowed, LOOP);
        assert_eq!(hits(FILE, &allowed).len(), 0);
    }
}
