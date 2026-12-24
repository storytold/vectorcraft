//! The `written-id` rule: a test that looks an object up by an id it wrote out, when the document can
//! give that id to another object.
//!
//! `Document::new` counts ids from 2, after the 1 of its layer, and `Document::insert` does not raise
//! the count to the id of the object it takes. A bake (`bake_document`) gives the art it makes the next
//! ids, so with enough art `out.node(NodeId(900))` is a piece of another object. Call
//! `d.fix_next_id()` after the last `insert`, or `d.raise_next_id(10_000)` on the new document.
//!
//! The rule follows the document of a lookup back through locals to the bake and to `Document::new`,
//! also through the functions of the file that make a document, look an object up or count. An id is
//! written out as a number, or as a list of numbers that a loop or a closure goes through. A document
//! that it cannot follow, and one that the test takes an id from (`alloc_id`), is not reported. What a
//! closure does to the document counts when something runs the closure before the lookup or the bake.
//!
//! An object that a test inserts into a new document as `NodeId(1)` has the id of the layer, so a
//! lookup of 1 finds the layer. That is reported without a bake too.

use std::collections::BTreeMap;

use super::flow::{
    Callable, Source, Span, arguments, binding, callables, called, calls_of, holder, locals, receiver, runs, source, unborrowed, whole_call,
};
use super::{
    File, Hit, Rule, calls_at, closure_body_start, contains, enclosing_open, in_regions, int_literal, is_ident, matching, norm, skip_ws, split_args,
    words,
};

/// The functions that give a copy of a document with the art of its effects in it.
const BAKES: &[&str] = &["bake", "bake_document", "bake_document_placing_symbols"];

/// The methods of a document that look an object up.
const LOOKUPS: &[&str] = &["node", "node_mut", "index_path"];

/// The id of the layer of a new document.
const LAYER: u64 = 1;

/// How many locals and calls a document is followed through.
const STEPS: usize = 8;

/// Whether a new document gives an id out again.
#[derive(Clone, Default)]
struct Kept {
    /// `raise_next_id` counts past the id.
    raised: bool,
    /// `fix_next_id` ran after the document got the id.
    fixed: bool,
    /// The functions that made the document.
    through: Vec<Span>,
}

/// A call that a document or an id is followed through: the function or the closure that it runs, and
/// where it is. In a list the outermost call is first.
type Call = (usize, usize);

/// A bake that gives a document.
struct Bake {
    at: usize,
    /// The document that it reads.
    new: Span,
    /// The calls that lead to the code with `new`.
    calls: Vec<Call>,
    /// The functions between.
    through: Vec<Span>,
}

struct Search<'a> {
    file: &'a File<'a>,
    all: Vec<Callable>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"NodeId(") || !contains(m, b"Document::new") {
        return vec![];
    }
    let search = Search { file, all: callables(m) };
    // The first lookup of each document in each test.
    let mut found: BTreeMap<(usize, Option<usize>), Hit> = BTreeMap::new();
    for (at, name, method) in calls_at(m, 0, m.len()) {
        if !method || !LOOKUPS.contains(&name.as_str()) || !in_regions(&file.regions, at) {
            continue;
        }
        let Some(&id) = arguments(m, at).first() else { continue };
        let id = search.inner(id).unwrap_or(id);
        let (helper, places) = search.places(at, receiver(m, at), id);
        for (place, doc, id) in places {
            // The call that gives the id also gives what the document of the helper gets.
            let calls: Vec<Call> = helper.map(|callee| (callee, place)).into_iter().collect();
            let Some((document, note, through)) = search.numbers(id).into_iter().find_map(|id| search.reused(doc, id, &calls)) else { continue };
            let mut hit = file.hit(place, Rule::WrittenId, file.test_at(place), note);
            let around = file.tests.iter().find(|t| t.open < place && place < t.close).map(|t| (t.attr, t.close));
            for (from, to) in through.into_iter().chain(helper.map(|callee| search.all[callee].span)).chain(around) {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            }
            let first = found.entry((document, around.map(|(from, _)| from))).or_insert_with(|| hit.clone());
            if hit.line < first.line {
                *first = hit;
            }
        }
    }
    found.into_values().collect()
}

impl Search<'_> {
    /// Where the document and the number of a lookup at `at` are given: there, or in each call of the
    /// function or the closure that takes one of them as a parameter, which comes first.
    fn places(&self, at: usize, doc: Span, id: Span) -> (Option<usize>, Vec<(usize, Span, Span)>) {
        let parameter = |span: Span| {
            let (from, name) = self.name(span)?;
            let Some(Source::Param(callee, index)) = source(&self.file.m, &self.all, &name, from) else { return None };
            Some((callee, index))
        };
        let (doc_from, id_from) = (parameter(doc), parameter(id));
        let Some((callee, _)) = doc_from.or(id_from) else { return (None, vec![(at, doc, id)]) };
        let calls = calls_of(self.file, &self.all, callee).into_iter();
        let given = |from: Option<(usize, usize)>, own: Span, args: &[Span]| match from {
            Some((other, index)) if other == callee => args.get(index).copied(),
            _ => Some(own),
        };
        let places = calls.filter_map(|(call, args)| Some((call, given(doc_from, doc, &args)?, given(id_from, id, &args)?)));
        (Some(callee), places.collect())
    }

    /// The document of the lookup, when an object other than the one the test means can have the id
    /// `id` in it: where the document is made, what to say, and the functions between. `calls` leads to
    /// the lookup.
    fn reused(&self, doc: Span, id: u64, calls: &[Call]) -> Option<(usize, String, Vec<Span>)> {
        let bake = self.bake(doc, 0);
        if id == LAYER {
            let (new, inner, mut through) = bake.map_or((doc, vec![], vec![]), |Bake { new, calls, through, .. }| (new, calls, through));
            through.extend(self.kept(new, id, &[calls, &inner].concat(), 0)?.through);
            through.extend(self.inserted(new, 0)?.into_iter().find_map(|node| self.makes_one(node, None, 0))?);
            let note = "inserts an object as `NodeId(1)`, which is the id of the layer of a new document, and looks 1 up".to_owned();
            return Some((new.0, note, through));
        }
        let Bake { at, new, calls: inner, mut through } = bake?;
        let kept = self.kept(new, id, &[calls, &inner].concat(), 0).filter(|kept| id > LAYER && !kept.raised && !kept.fixed)?;
        through.extend(kept.through);
        Some((at, format!("looks up the object {id} after a bake that can give other art that id"), through))
    }

    /// What the call at `at` gives the parameter of `callee` that the expression is, or the expression.
    fn given(&self, callee: usize, at: usize, span: Span) -> Option<Span> {
        let m = &self.file.m;
        match self.name(span).and_then(|(from, name)| source(m, &self.all, &name, from)) {
            Some(Source::Param(owner, index)) if owner == callee => arguments(m, at).get(index).copied(),
            _ => Some(span),
        }
    }

    /// The bake that gives the document of the expression.
    fn bake(&self, span: Span, steps: usize) -> Option<Bake> {
        let m = &self.file.m;
        if let Some((from, name)) = self.name(span) {
            let Source::Let(value) = source(m, &self.all, &name, from).filter(|_| steps < STEPS)? else { return None };
            return self.bake(value, steps + 1);
        }
        let (from, to) = unborrowed(m, span);
        // The call can have an `.unwrap()` after it or a function around it.
        let bake = calls_at(m, from, to).into_iter().find(|(_, name, method)| !method && BAKES.contains(&name.as_str()));
        let named = bake.is_some();
        let (at, name) = bake.map(|(at, name, _)| (at, name)).or_else(|| whole_call(m, span)).filter(|_| steps < STEPS)?;
        let callees = called(self.file, &self.all, &name, at);
        // A function or a closure of the file with the name of a bake is followed like any other.
        if named && callees.is_empty() {
            return Some(Bake { at, new: *arguments(m, at).first()?, calls: vec![], through: vec![] });
        }
        let [callee] = callees[..] else { return None };
        let Bake { at: bake, new, calls: inner, mut through } = self.bake(self.result(callee)?, steps + 1)?;
        through.push(self.all[callee].span);
        let given = self.given(callee, at, new)?;
        // The function can change the document that it gets before the bake.
        if let Some((from, name)) = self.name(new).filter(|_| given != new) {
            let changes = |at: usize| {
                let rest = norm(&m[at + name.len()..from]);
                let changes = !rest.starts_with('.') || [".alloc_id(", ".fix_next_id(", ".raise_next_id("].iter().any(|call| rest.starts_with(call));
                changes && self.runs_before(at, from, 0)
            };
            if words(m, name.as_bytes(), self.all[callee].body.0, from).into_iter().any(changes) {
                return None;
            }
        }
        // The document that the call gives is written outside the function.
        let calls = if given == new { [&[(callee, at)][..], &inner].concat() } else { vec![] };
        Some(Bake { at: bake, new: given, calls, through })
    }

    /// Whether the code at `at` runs before `to`, as far as the closures around it tell: a closure that
    /// is not run first (`let unused = || d.fix_next_id();`) changes nothing.
    fn runs_before(&self, at: usize, to: usize, steps: usize) -> bool {
        let Some(own) = holder(&self.all, at) else { return true };
        let Callable { body, scope, .. } = self.all[own];
        scope.is_none()
            || contained(body, to)
            || steps < STEPS && runs(self.file, &self.all, own).into_iter().any(|run| run < to && self.runs_before(run, to, steps + 1))
    }

    /// Whether the document of the expression keeps `id` for the object that has it. `None` when the
    /// expression does not lead to `Document::new`, the document gives an id out for the test, or a
    /// function can change it (`add(&mut d)`). `calls` leads to the expression.
    fn kept(&self, span: Span, id: u64, calls: &[Call], steps: usize) -> Option<Kept> {
        let m = &self.file.m;
        if steps > STEPS {
            return None;
        }
        if let Some((from, name)) = self.name(span) {
            let Source::Let(value) = source(m, &self.all, &name, from)? else { return None };
            let mut kept = self.kept(value, id, calls, steps + 1)?;
            let lent = |at: usize| {
                let head = m[..at].trim_ascii_end().strip_suffix(b"mut");
                head.is_some_and(|head| head.trim_ascii_end().ends_with(b"&")) && self.runs_before(at, from, 0)
            };
            if words(m, name.as_bytes(), value.1, from).into_iter().any(lent) {
                return None;
            }
            for (at, call) in self.methods(&name, value, from) {
                match call.as_str() {
                    "alloc_id" => return None,
                    "fix_next_id" => kept.fixed = true,
                    "raise_next_id" => {
                        let next = arguments(m, at).first().and_then(|&(from, to)| number(&m[from..to]));
                        kept.raised |= next.is_none_or(|next| next > id);
                    }
                    "insert" => kept.fixed &= !arguments(m, at).get(2).is_some_and(|&node| self.writes(node, id, calls, 0)),
                    _ => {}
                }
            }
            return Some(kept);
        }
        let (at, name) = whole_call(m, span)?;
        if name == "new" && norm(&m[unborrowed(m, span).0..at]).ends_with("Document::") {
            return Some(Kept::default());
        }
        let [callee] = called(self.file, &self.all, &name, at)[..] else { return None };
        let mut kept = self.kept(self.result(callee)?, id, &[calls, &[(callee, at)]].concat(), steps + 1)?;
        kept.through.push(self.all[callee].span);
        Some(kept)
    }

    /// The methods called before `to` on the local `name` that has this value, without those in a
    /// closure that nothing runs first.
    fn methods(&self, name: &str, value: Span, to: usize) -> impl Iterator<Item = (usize, String)> {
        let m = &self.file.m;
        let own = calls_at(m, value.1, to).into_iter().filter(move |&(at, _, method)| {
            method && {
                let (from, end) = receiver(m, at);
                &m[from..end] == name.as_bytes() && source(m, &self.all, name, from) == Some(Source::Let(value)) && self.runs_before(at, to, 0)
            }
        });
        own.map(|(at, call, _)| (at, call))
    }

    /// The expression at the end of the body of a function or a closure.
    fn result(&self, callee: usize) -> Option<Span> {
        let m = &self.file.m;
        let Callable { body: (open, close), scope, .. } = self.all[callee];
        let from = if scope.is_some() { closure_body_start(m, open, close + 1) } else { open };
        if m[from] != b'{' {
            return Some((from, close + 1));
        }
        let close = matching(m, from)?;
        // A local after a block without a `;`: `for … { … } d`.
        let end = m[..close].trim_ascii_end().len();
        let local = end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
        if local < end && m[..local].trim_ascii_end().ends_with(b"}") {
            return Some((local, end));
        }
        let mut start = from + 1;
        let mut at = from + 1;
        while at < close {
            match m[at] {
                b'(' | b'[' | b'{' => at = matching(m, at)?,
                b';' => start = at + 1,
                _ => {}
            }
            at += 1;
        }
        Some((start, close))
    }

    /// Whether the expression makes an object with the id `id`: `NodeId(id)`, or a function that gets
    /// the number first (`group(id)`), also in the `let` of a local, in what a call gives a parameter,
    /// or in a function of the file. A parameter has what the call in `calls` gives it, and what every
    /// call gives it when `calls` has none of its function.
    fn writes(&self, span: Span, id: u64, calls: &[Call], steps: usize) -> bool {
        let m = &self.file.m;
        let first = |at: usize| arguments(m, at).first().is_some_and(|&arg| self.numbers(arg).contains(&id));
        let here = calls_at(m, span.0, span.1).into_iter().any(|(at, _, method)| !method && first(at));
        let local = |(at, name): (usize, String)| match source(m, &self.all, &name, at) {
            Some(Source::Let(value)) => self.writes(value, id, calls, steps + 1),
            Some(Source::Param(callee, index)) => {
                let written = |args: &[Span], calls: &[Call]| {
                    args.get(index).is_some_and(|&arg| self.numbers(arg).contains(&id) || self.writes(arg, id, calls, steps + 1))
                };
                match calls.iter().rposition(|&(own, _)| own == callee) {
                    // Its arguments are written where the calls before it lead.
                    Some(last) => written(&arguments(m, calls[last].1), &calls[..last]),
                    None => calls_of(self.file, &self.all, callee).into_iter().any(|(_, args)| written(&args, calls)),
                }
            }
            None => false,
        };
        let function = |(call, callee): (usize, usize)| {
            let body = self.all[callee].body;
            let made = calls_at(m, body.0, body.1).into_iter().filter(|(_, name, _)| name == "NodeId");
            let mut ids = made.filter_map(|(at, ..)| self.given(callee, call, *arguments(m, at).first()?));
            ids.any(|given| self.numbers(given).contains(&id))
        };
        here || steps < STEPS && (locals(m, span).into_iter().any(local) || self.functions(span).into_iter().any(function))
    }

    /// The calls of the expression that run functions and closures of the file, without the one around
    /// it, and what they run.
    fn functions(&self, span: Span) -> Vec<(usize, usize)> {
        let calls = calls_at(&self.file.m, span.0, span.1).into_iter().filter(|(_, _, method)| !method);
        let first = calls.filter_map(|(at, name, _)| Some((at, *called(self.file, &self.all, &name, at).first()?)));
        first.filter(|&(at, callee)| !contained(self.all[callee].span, at)).collect()
    }

    /// The objects that the new document of the expression gets. They all come after the layer it starts
    /// with, or the result is `None`.
    fn inserted(&self, span: Span, steps: usize) -> Option<Vec<Span>> {
        let m = &self.file.m;
        if steps > STEPS {
            return None;
        }
        let Some((from, name)) = self.name(span) else {
            let (at, name) = whole_call(m, span)?;
            let [callee] = called(self.file, &self.all, &name, at)[..] else { return Some(vec![]) };
            let nodes = self.inserted(self.result(callee)?, steps + 1)?.into_iter();
            return Some(nodes.filter_map(|node| self.given(callee, at, node)).collect());
        };
        let Source::Let(value) = source(m, &self.all, &name, from)? else { return None };
        let replaced = |at: usize| {
            let rest = norm(&m[at + name.len()..from]);
            rest.strip_prefix(".layers").is_some_and(|rest| {
                let one = rest.starts_with('[').then(|| rest.split_once(']')).flatten();
                let set = one.map_or(rest, |(_, rest)| rest).strip_prefix('=').is_some_and(|rest| !rest.starts_with('='));
                set || one.is_none() && ![".len()", ".iter()", ".first()", ".last()"].iter().any(|call| rest.starts_with(call))
            })
        };
        if words(m, name.as_bytes(), value.1, from).into_iter().any(|at| replaced(at) && self.runs_before(at, from, 0)) {
            return None;
        }
        let mut nodes = self.inserted(value, steps + 1)?;
        for (at, _) in self.methods(&name, value, from).filter(|(_, call)| call == "insert") {
            let [parent, index, node] = arguments(m, at)[..] else { continue };
            // An object without a parent is a layer, which can come before the first one.
            if norm(&m[parent.0..parent.1]) == "None" && number(&m[index.0..index.1]).is_none_or(|index| index == 0) {
                return None;
            }
            nodes.push(node);
        }
        Some(nodes)
    }

    /// The functions between, when the expression makes an object with the id `NodeId(1)`, also in a
    /// local or a function of the file. `call` is the call that runs the function around the expression,
    /// and that function.
    fn makes_one(&self, span: Span, call: Option<(usize, usize)>, steps: usize) -> Option<Vec<Span>> {
        let m = &self.file.m;
        let written = calls_at(m, span.0, span.1).into_iter().any(|(at, name, _)| {
            // `Node::path(NodeId(1), …)`, not `d.node(NodeId(1))`.
            let made = || {
                let open = enclosing_open(m, at)?;
                let call = m[..open].trim_ascii_end();
                let start = call.len() - call.iter().rev().take_while(|&&c| is_ident(c)).count();
                Some(m[..start].ends_with(b"Node::") && &call[start..] != b"layer")
            };
            let id = || {
                let id = *arguments(m, at).first()?;
                call.map_or(Some(id), |(call, callee)| self.given(callee, call, id))
            };
            name == "NodeId" && made() == Some(true) && id().is_some_and(|id| self.numbers(id) == [LAYER])
        });
        if written || steps == STEPS {
            return written.then(Vec::new);
        }
        let local = |(at, name): (usize, String)| match source(m, &self.all, &name, at) {
            Some(Source::Let(value)) => self.makes_one(value, call, steps + 1),
            _ => None,
        };
        let function = |(at, callee): (usize, usize)| {
            let mut through = self.makes_one(self.all[callee].body, Some((at, callee)), steps + 1)?;
            through.push(self.all[callee].span);
            Some(through)
        };
        locals(m, span).into_iter().find_map(local).or_else(|| self.functions(span).into_iter().find_map(function))
    }

    /// The number of the id that the expression makes: `id` of `NodeId(id)`.
    fn inner(&self, span: Span) -> Option<Span> {
        let (at, _) = whole_call(&self.file.m, span).filter(|(_, name)| name == "NodeId")?;
        arguments(&self.file.m, at).first().copied()
    }

    /// The numbers that the expression can be, also in a `NodeId`: one written out, that of a local, or
    /// each of a list that a `for` or a closure goes through (`for id in [1, 2]`, `[1, 2].map(|id| …)`).
    fn numbers(&self, span: Span) -> Vec<u64> {
        let m = &self.file.m;
        let span = self.inner(span).unwrap_or(span);
        if let Some(one) = number(&m[span.0..span.1]) {
            return vec![one];
        }
        let Some((from, name)) = self.name(span) else { return vec![] };
        let list = match binding(m, &self.all, &name, from) {
            Some((_, Some(Source::Let(value)))) => return if value.1 <= from { self.numbers(value) } else { vec![] },
            Some((at, None)) if m[at..].starts_with(b"for") => words(m, b"in", at, from).first().map(|&word| skip_ws(m, word + "in".len())),
            Some((at, None)) if m[at] == b'|' => {
                let call = m[..at].trim_ascii_end().strip_suffix(b"(").map(<[u8]>::trim_ascii_end);
                call.map(|call| receiver(m, call.len() - call.iter().rev().take_while(|&&c| is_ident(c)).count()).0)
            }
            _ => None,
        };
        let Some(open) = list.filter(|&at| m[at] == b'[') else { return vec![] };
        let each = matching(m, open).map_or(vec![], |close| split_args(m, open + 1, close));
        let each = each.into_iter().map(|one| self.inner(one).unwrap_or(one));
        each.map(|(from, to)| number(&m[from..to])).collect::<Option<_>>().unwrap_or_default()
    }

    /// The local that the whole expression names, without its `&` and a `.clone()`, and where it is.
    fn name(&self, span: Span) -> Option<(usize, String)> {
        let m = &self.file.m;
        let (from, to) = unborrowed(m, span);
        let text = m[from..to].strip_suffix(b".clone()").unwrap_or(&m[from..to]);
        let name = std::str::from_utf8(text).ok()?;
        let first = name.bytes().next()?;
        (name.bytes().all(is_ident) && !first.is_ascii_digit()).then(|| (from, name.to_owned()))
    }
}

/// Whether `at` is in the span.
fn contained((from, to): Span, at: usize) -> bool {
    from <= at && at <= to
}

/// The number that the text is: `900`, `10_000`, `7u64` or `0x384`.
fn number(text: &[u8]) -> Option<u64> {
    int_literal(std::str::from_utf8(text.trim_ascii()).ok()?)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "written-id").collect()
    }

    /// A function that makes a document with one object, and two that look one up.
    const HELPERS: &str = "fn doc_with(n: Node) -> Document {\n    let mut d = Document::new(9.0, 9.0);\n    let l = d.layers[0].id;\n    \
         d.insert(Some(l), 0, n).unwrap();\n    d\n}\n\
         fn bounds(d: &Document, id: u64) -> Rect {\n    d.node(NodeId(id)).unwrap().bounds()\n}\n\
         fn square() -> Node {\n    Node::path(NodeId(1), PathData::default(), Appearance::default())\n}\n";

    /// The notes of a test with this body after [`HELPERS`].
    fn notes(body: &str) -> Vec<String> {
        hits(&format!("{HELPERS}#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|hit| hit.note).collect()
    }

    fn after_a_bake(id: u64) -> Vec<String> {
        vec![format!("looks up the object {id} after a bake that can give other art that id")]
    }

    const NEW: &str = "let mut d = Document::new(9.0, 9.0);\nlet l = d.layers[0].id;\nd.insert(Some(l), 0, group(900)).unwrap();\n";
    const BAKED: &str = "let out = bake_document(&d).unwrap();\n";

    #[test]
    fn a_lookup_by_a_written_id_after_a_bake_is_found() {
        for lookup in [
            "assert!(out.node(NodeId(900)).is_some());",
            "assert_eq!(out.index_path(vectorcraft_doc::NodeId(900)), None);",
            "let id = 900;\nassert!(out.node(NodeId(id)).is_some());",
            "let id = NodeId(900);\nassert!(out.node(id).is_some());",
            "for id in [NodeId(900), NodeId(910)] {\nassert!(out.node(id).is_some());\n}",
            "let live = |id: NodeId| out.node(id).is_some();\nassert!(live(NodeId(900)));",
            "for id in [900, 910] {\nassert!(out.node(NodeId(id)).is_some());\n}",
            "let [a, b] = [900, 910].map(|id| out.node(NodeId(id)).unwrap());",
            "let live = |id: u64| out.node(NodeId(id)).is_some();\nassert!(live(900));",
            "assert_eq!(bounds(&out, 900), Rect::ZERO);",
            "let look = bounds;\nassert_eq!(look(&out, 900), Rect::ZERO);",
            "assert!(out.node(NodeId(0x384)).is_some());",
            "assert_eq!(bounds(&out, 0b11_1000_0100_u64), Rect::ZERO);",
            "for id in [900usize, 0o1616] {\nassert!(out.node(NodeId(id)).is_some());\n}",
            "assert!(out.node(NodeId(900)).is_some());\nassert!(out.node(NodeId(901)).is_some());",
        ] {
            assert_eq!(notes(&format!("{NEW}{BAKED}{lookup}")), after_a_bake(900), "{lookup}");
        }
        for made in [
            "let out = bake_document(&doc_with(group(900))).unwrap();",
            "let d = doc_with(group(900));\nlet out = crate::bake_document(&d).unwrap();",
            "let d = doc_with(group(900));\nlet out = with_allowance(0, || bake(&d, None)).unwrap();",
            "let make = |n: Node| {\nlet mut d = Document::new(9.0, 9.0);\nd.insert(None, 0, n).unwrap();\nd\n};\nlet out = bake(&make(group(900)), None).unwrap();",
            "let baked = |n: Node| bake_document(&doc_with(n)).unwrap();\nlet out = baked(group(900));",
            "let baked = |d: &Document| {\nlet out = bake_document(d).unwrap();\nout\n};\nlet out = baked(&doc_with(group(900)));",
            "let bake = |d: &Document| bake(d, None).unwrap();\nlet out = bake(&doc_with(group(900)));",
            "let bake = |d: &Document| bake_document(d);\nlet out = bake(&doc_with(group(900))).unwrap();",
            "let bake = |d: &Document| bake_document(d);\nlet d = doc_with(group(900));\nlet out = with_allowance(0, || bake(&d)).unwrap();",
            "let d = Document::new(9.0, 9.0);\nlet d = bake_document_placing_symbols(&d, true, ALL).unwrap();\nlet out = d.clone();",
        ] {
            assert_eq!(notes(&format!("{made}\nassert!(out.node(NodeId(900)).is_some());")), after_a_bake(900), "{made}");
        }
        assert_eq!(notes(&format!("{NEW}assert!(bake_document(&d).unwrap().node(NodeId(900)).is_some());")), after_a_bake(900));
    }

    #[test]
    fn a_document_that_keeps_the_id_and_one_that_is_not_followed_pass() {
        let looked_up = "assert!(out.node(NodeId(900)).is_some());";
        for (between, found) in [
            ("", 1),
            ("d.fix_next_id();\n", 0),
            ("d.raise_next_id(10_000);\n", 0),
            ("d.raise_next_id(901);\n", 0),
            ("d.raise_next_id(900);\n", 1),
            ("d.raise_next_id(next);\n", 0),
            ("d.raise_next_id(0x2);\n", 1),
            ("d.raise_next_id(0x2710);\n", 0),
            // A closure counts when something runs it before the bake.
            ("let unused = || d.fix_next_id();\n", 1),
            ("let _ = || d.fix_next_id();\n", 1),
            ("let unused = || d.raise_next_id(10_000);\n", 1),
            ("let unused = || d.alloc_id();\n", 1),
            ("let unused = || add(&mut d, group(910));\n", 1),
            ("let mut fix = || d.fix_next_id();\nlet unused = || fix();\n", 1),
            ("let mut fix = || d.fix_next_id();\nfix();\n", 0),
            ("let mut fix = || d.fix_next_id();\nlet mut run = || fix();\nrun();\n", 0),
            ("let mut fix = || d.fix_next_id();\nlet run = &mut fix;\nrun();\n", 0),
            ("[1].iter().for_each(|_| d.fix_next_id());\n", 0),
            ("d.fix_next_id();\nlet unused = || d.insert(Some(l), 0, group(900)).unwrap();\n", 0),
            ("d.fix_next_id();\nlet mut add = || d.insert(Some(l), 0, group(900)).unwrap();\nadd();\n", 1),
            ("d.fix_next_id();\nd.insert(Some(l), 0, group(910)).unwrap();\n", 0),
            ("d.fix_next_id();\nd.insert(Some(l), 0, group(900)).unwrap();\n", 1),
            ("d.fix_next_id();\nlet n = group(900);\nd.insert(Some(l), 0, n).unwrap();\n", 1),
            ("d.raise_next_id(10_000);\nd.insert(Some(l), 0, group(900)).unwrap();\n", 0),
            ("let id = d.alloc_id();\n", 0),
            ("other.fix_next_id();\n", 1),
            ("let d = read(&d);\n", 0),
            ("add(&mut d, group(910));\n", 0),
            ("d.fix_next_id();\nd.insert(Some(l), 0, nine()).unwrap();\n", 1),
            ("d.fix_next_id();\nd.insert(Some(l), 0, square()).unwrap();\n", 0),
            ("let path = |x: f64, id: u64| Node::path(NodeId(id), at(x));\nd.fix_next_id();\nd.insert(Some(l), 0, path(5.0, 900)).unwrap();\n", 1),
            ("d.fix_next_id();\nd.insert(Some(l), 900, rect(11, 900.0)).unwrap();\n", 0),
            ("let baked = |d: &Document| {\nlet mut d = d.clone();\nd.fix_next_id();\nbake_document(&d).unwrap()\n};\n", 1),
        ] {
            let nine = "fn nine() -> Node {\nNode::group(NodeId(900), vec![])\n}\n";
            assert_eq!(notes(&format!("{nine}{NEW}{between}{BAKED}{looked_up}")).len(), found, "{between}");
        }
        // Fixed in the function that makes the document, before and after it gets the object.
        for (fixed, found) in [
            (HELPERS.replace("    let l = d", "    d.fix_next_id();\n    let l = d"), 1),
            (HELPERS.replace("    d\n", "    d.fix_next_id();\n    d\n"), 0),
        ] {
            assert_ne!(fixed, HELPERS);
            let made = "let out = bake_document(&doc_with(group(900))).unwrap();";
            assert_eq!(hits(&format!("{fixed}#[test]\nfn t() {{\n{made}\n{looked_up}\n}}\n")).len(), found, "{fixed}");
        }
        // In the function that bakes the document it gets.
        for (first, found) in [
            ("", 1),
            ("d.walk(|_| ());", 1),
            ("d.raise_next_id(10_000);", 0),
            ("fix(&mut d);", 0),
            ("let unused = || d.fix_next_id();", 1),
            ("let mut run = || d.fix_next_id();\nrun();", 0),
        ] {
            // The name of a function that bakes makes no difference.
            for name in ["baked", "bake"] {
                let baked =
                    format!("let {name} = |mut d: Document| {{\n{first}\nbake_document(&d).unwrap()\n}};\nlet out = {name}(doc_with(group(900)));");
                assert_eq!(notes(&format!("{baked}\n{looked_up}")).len(), found, "{name}: {first}");
            }
        }
        for body in [
            format!("{NEW}assert!(d.node(NodeId(900)).is_some());"),
            format!("{NEW}{BAKED}assert!(d.node(NodeId(900)).is_some());"),
            format!("{NEW}{BAKED}let id = l.0;\nassert!(out.node(NodeId(id)).is_some());"),
            format!("{NEW}{BAKED}assert!(out.node(l).is_some());\nassert!(out.node(NodeId(1)).is_some());"),
            format!("{NEW}{BAKED}for (id, n) in [(900, 1)] {{\nassert!(out.node(NodeId(id)).is_some());\n}}"),
        ] {
            assert_eq!(notes(&body), Vec::<String>::new(), "{body}");
        }
        let raised = HELPERS.replace("    let l = d", "    d.raise_next_id(10_000);\n    let l = d");
        assert_ne!(raised, HELPERS);
        let test = format!("#[test]\nfn t() {{\nlet out = bake_document(&doc_with(group(900))).unwrap();\n{looked_up}\n}}\n");
        assert_eq!([hits(&format!("{HELPERS}{test}")).len(), hits(&format!("{raised}{test}")).len()], [1, 0], "in the function that makes it");
    }

    /// `make` and `check` insert an object after the count is fixed, with the id that they get.
    #[test]
    fn an_object_that_another_call_of_the_function_inserts_does_not_count() {
        let insert = "let mut d = Document::new(9.0, 9.0);\nlet l = d.layers[0].id;\nd.insert(Some(l), 0, group(900)).unwrap();\n\
                      d.fix_next_id();\nd.insert(Some(l), 0, n).unwrap();\n";
        let tests = |helper: &str, a: &str, b: &str| {
            let found = hits(&format!("{HELPERS}{helper}#[test]\nfn a() {{\n{a}\n}}\n#[test]\nfn b() {{\n{b}\n}}\n"));
            found.iter().map(|hit| hit.test.clone()).collect::<Vec<_>>()
        };
        let make = format!("fn make(n: Node) -> Document {{\n{insert}d\n}}\nfn outer(n: Node) -> Document {{\nmake(n)\n}}\n");
        let baked = "fn baked(n: Node) -> Document {\nbake_document(&make(n)).unwrap()\n}\n";
        for made in ["bake_document(&make(ID)).unwrap()", "bake_document(&outer(ID)).unwrap()", "baked(ID)"] {
            let test = |id: &str| format!("let out = {};\nassert!(out.node(NodeId(900)).is_some());", made.replace("ID", id));
            let found = tests(&format!("{make}{baked}"), &test("group(910)"), &test("group(900)"));
            assert_eq!(found, ["b"], "{made}");
        }
        let check =
            format!("fn check(id: u64, n: Node) {{\n{insert}let out = bake_document(&d).unwrap();\nassert!(out.node(NodeId(id)).is_some());\n}}\n");
        assert_eq!(tests(&check, "check(900, group(910));", "check(900, group(900));"), ["b"]);
    }

    #[test]
    fn an_object_with_the_id_of_the_layer_is_found() {
        let one = ["inserts an object as `NodeId(1)`, which is the id of the layer of a new document, and looks 1 up"];
        let d = "let mut d = Document::new(9.0, 9.0);\nlet l = d.layers[0].id;\n";
        let looked_up = "assert!(d.node(NodeId(1)).is_some());";
        for insert in [
            "d.insert(Some(l), 0, Node::group(NodeId(1), vec![])).unwrap();",
            "d.insert(Some(l), 0, Node::group(NodeId(10), vec![Arc::new(square())])).unwrap();",
            "let n = square();\nd.insert(Some(l), 0, n).unwrap();\nd.fix_next_id();",
            "d.insert(Some(d.layers[0].id), 0, square()).unwrap();",
            "d.insert(\n    Some(NodeId(1)),\n    0,\n    square(),\n).unwrap();",
            "let layer = d.default_layer();\nd.insert(layer, 0, square()).unwrap();",
            "d.insert(None, 1, layer(5)).unwrap();\nd.insert(Some(l), 0, square()).unwrap();",
            "d.insert(Some(l), 0, group(10)).unwrap();\nd.insert(Some(NodeId(10)), 0, square()).unwrap();",
            "let one = |id: u64| Node::group(NodeId(id), vec![]);\nd.insert(Some(l), 0, one(1)).unwrap();",
            "d.insert(Some(l), 0, Node::group(NodeId(0x1), vec![])).unwrap();",
            "let unused = || d.layers.clear();\nd.insert(Some(l), 0, square()).unwrap();",
        ] {
            assert_eq!(notes(&format!("{d}{insert}\n{looked_up}")), one, "{insert}");
        }
        assert_eq!(notes(&format!("let d = doc_with(square());\n{looked_up}")), one);
        assert_eq!(notes("let d = bake_document(&doc_with(square())).unwrap();\nassert!(d.node(NodeId(1)).is_some());"), one);
        for passes in [
            "d.insert(Some(l), 0, Node::group(NodeId(10), vec![])).unwrap();",
            "let n = square();",
            "let unused = || d.insert(Some(l), 0, square()).unwrap();",
            "d.insert(Some(NodeId(1)), 0, Node::group(NodeId(10), vec![])).unwrap();",
            "d.insert(None, 0, square()).unwrap();",
            "let top = d.insert(None, 0, layer(5)).unwrap();\nd.insert(Some(top), 0, square()).unwrap();",
            "d.insert(\n    None,\n    0,\n    layer(5),\n).unwrap();\nd.insert(Some(NodeId(5)), 0, square()).unwrap();",
            "let one = |id: u64| Node::group(NodeId(id), vec![]);\nd.insert(Some(l), 0, one(7)).unwrap();",
            "d.layers.truncate(0);\nd.insert(Some(l), 0, square()).unwrap();",
            "d.layers = vec![own()];\nd.insert(Some(l), 0, square()).unwrap();",
            "d.layers[0] = own();\nd.insert(Some(l), 0, square()).unwrap();",
        ] {
            assert_eq!(notes(&format!("{d}{passes}\n{looked_up}")), Vec::<String>::new(), "{passes}");
        }
        let layers = "assert_eq!(d.layers.len(), 1);\nassert!(d.layers[0] == own());\nd.insert(Some(l), 0, square()).unwrap();";
        assert_eq!(notes(&format!("{d}{layers}\n{looked_up}")), one, "the layer is only read");
        let bare = HELPERS.replace("    d.insert(", "    d.layers.clear();\n    d.insert(");
        assert_ne!(bare, HELPERS);
        for made in ["let d = doc_with(square());", "let d = doc_with(group(7));"] {
            let test = format!("#[test]\nfn t() {{\n{made}\n{looked_up}\n}}\n");
            let other = "#[test]\nfn other() {\nlet d = doc_with(square());\n}\n";
            let found = [hits(&format!("{HELPERS}{test}{other}")).len(), hits(&format!("{bare}{test}{other}")).len()];
            assert_eq!(found, [usize::from(made.contains("square")), 0], "{made}");
        }
    }

    #[test]
    fn a_change_of_the_test_or_of_the_function_that_makes_the_document_counts() {
        let src = format!(
            "{HELPERS}#[test]\nfn t() {{\nlet out = bake_document(&doc_with(group(900))).unwrap();\nassert_eq!(bounds(&out, 900), Rect::ZERO);\n}}\n"
        );
        let found = hits(&src);
        assert_eq!(found.iter().map(|h| (h.line, h.test.as_str())).collect::<Vec<_>>(), [(16, "t")]);
        for (line, changed) in [(4, true), (15, true), (16, true), (8, true), (11, false)] {
            assert_eq!(touches(&found[0], Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
        // Two tests through one function with the bake: the second counts on its own.
        let check = "fn check(id: u64) {\nlet out = bake_document(&doc_with(group(id))).unwrap();\nassert!(out.node(NodeId(id)).is_some());\n}\n";
        let two = hits(&format!("{HELPERS}{check}#[test]\nfn a() {{\ncheck(900);\n}}\n#[test]\nfn b() {{\ncheck(910);\n}}\n"));
        assert_eq!(two.iter().map(|h| h.test.as_str()).collect::<Vec<_>>(), ["a", "b"]);
        // The function that makes the object with the id of the layer.
        let one = hits(&format!("{HELPERS}#[test]\nfn t() {{\nlet d = doc_with(square());\nassert!(d.node(NodeId(1)).is_some());\n}}\n"));
        for (line, changed) in [(11, true), (8, false)] {
            assert_eq!(touches(&one[0], Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("written-id") && failed.contains("fix_next_id()"), "{failed}");
        let allowed = src.replace("assert_eq!(b", "// test-lint: allow written-id the bake makes no art\nassert_eq!(b");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
