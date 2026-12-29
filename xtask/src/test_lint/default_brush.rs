//! The `default-brush` rule: a test that takes a brush of the default library by its position.
//!
//! `vectorcraft_brush::defaults()[0]` is "3 pt. Round" until someone adds a brush in front of it or
//! sorts the list. The test then runs on a brush of another type: an assertion about what that type
//! does fails for no fault of the code under test, and an `if let BrushKind::Calligraphic(c) = &mut
//! lib[0].kind` passes over its edit without a word. Documents name the brushes they use, so a test
//! can take the brush by its name or by its kind.
//!
//! The rule reads, in test code, the lists that `vectorcraft_brush::defaults()` and
//! `vectorcraft_brush::library(&d)` give, directly or through a local, and reports each `[0]`,
//! `first()`, `last()`, `get(0)`, `remove(0)`, `swap_remove(0)`, `pop()`, `iter().next()` and
//! `iter().nth(0)` of them. The library of a document counts in two cases:
//!
//! - `d` is a local that holds `Document::new(…)`, `Document::new_with_mode(…)`, a clone of such a
//!   local or what a function of the file that makes one returns, and nothing can have stored brushes in
//!   it: `d` has no `mut`, or the code before the read stores no brushes in any document.
//! - The entry's `kind` is the value of an `if let` without an `else`, whatever the document: the test
//!   goes on when the brush is of another type.
//!
//! These are not reported:
//!
//! - An assertion about the `name` of an entry, which tests the order or says which brush is there,
//!   and the other uses of that entry of the same list.
//! - An entry of a list that the test has changed, and one that the test replaces (`lib[0] = nib`).
//! - A slice, a loop, or a search with `find` or `position`.
//! - The library of a document that the rule cannot follow, outside such an `if let`.
//!
//! The other lists of a new document have no such rule. It has no symbols or patterns of its own, and
//! tests take a swatch or a graphic style by position as a base whose name and paint they replace.

use std::cell::OnceCell;

use super::flow::{Callable, Span, arguments, callables, called, path_start, plain_let, unborrowed, whole_call};
use super::shared_process::type_head;
use super::{
    File, Hit, Rule, block_close, bound_at, calls_at, contains, enclosing_open, guard_arg_count, in_regions, inner_binding, is_assert_macro,
    is_assignment, is_ident, let_binding, let_pattern_end, macro_calls, matching, norm, skip_ws, split_args, statement_end, use_leaves, words,
};

/// How many locals and functions the rule follows from a document to `Document::new`.
const FUEL: usize = 8;

/// The methods of a list that leave its entries in place.
const READS: &[&str] = &["as_slice", "clone", "contains", "get", "is_empty", "iter", "len", "to_vec"];

/// The methods that give the entries of a list, or a list or an iterator of all of them in order.
const PASSES: &[&str] = &["as_slice", "clone", "cloned", "copied", "into_iter", "iter", "iter_mut", "to_vec"];

/// An expression that takes an entry of a list by its position.
#[derive(Clone, Copy)]
struct Entry {
    span: Span,
    /// `None` for the last entry.
    index: Option<usize>,
}

/// A name that a document can be changed through.
struct Document {
    name: String,
    /// Whether the name is a `&mut` parameter, so that `insert(d)` lends the document.
    reference: bool,
}

struct Source<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    callables: OnceCell<Vec<Callable>>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m[..];
    if !contains(m, b"brush") && !file.path.starts_with("crates/brush/") {
        return vec![];
    }
    let source = Source { file, m, callables: OnceCell::new() };
    let lists = ["defaults", "library"].into_iter().flat_map(|name| words(m, name.as_bytes(), 0, m.len()).into_iter().map(move |at| (at, name)));
    lists
        .filter(|&(at, name)| in_regions(&file.regions, at) && source.of_brushes(at, name))
        .flat_map(|(at, name)| source.taken_from(at, name))
        .collect()
}

impl Source<'_> {
    fn callables(&self) -> &[Callable] {
        self.callables.get_or_init(|| callables(self.m))
    }

    /// Whether the call of `name` at `at` is the one of the brush crate.
    fn of_brushes(&self, at: usize, name: &str) -> bool {
        let m = self.m;
        let open = skip_ws(m, at + name.len());
        let head = m[..at].trim_ascii_end();
        if m.get(open) != Some(&b'(') || head.ends_with(b"fn") || head.ends_with(b".") {
            return false;
        }
        let path = String::from_utf8_lossy(&m[path_start(m, at)..at]).into_owned();
        // `let defaults = || [7];` hides the function.
        if path.is_empty() && bound_at(m, name.as_bytes(), at) {
            return false;
        }
        // A call without a path runs no method.
        let function = |c: &&Callable| c.scope.is_none() && c.name == name && type_head(m, c.span.0).is_none();
        let functions = || self.callables().iter().filter(function).map(|c| c.span.0).collect::<Vec<_>>();
        if self.file.path.starts_with("crates/brush/") {
            return ["", "crate::", "super::", "crate::defaults::"].contains(&path.as_str()) && functions().is_empty();
        }
        match path.as_str() {
            "vectorcraft_brush::" => true,
            "brush::" => self.imported("brush", at, &["vectorcraft_brush as brush", "vectorcraft_brush::self as brush"], &[]),
            "" => self.imported(name, at, &[&format!("vectorcraft_brush::{name}")], &functions()),
            _ => false,
        }
    }

    /// Whether `name` at `at` is one of the imports `leaves`. The `use` of an inner block or module
    /// hides one around it, and so does an item of the name that starts at one of `others`. A
    /// `use super::brush;` only passes on the one around it.
    fn imported(&self, name: &str, at: usize, leaves: &[&str], others: &[usize]) -> bool {
        let m = self.m;
        let imports = words(m, b"use", 0, m.len()).into_iter().filter_map(|from| {
            let tree = String::from_utf8_lossy(&m[from + "use".len()..statement_end(m, from)]).into_owned();
            // One space between words, as around `as`, and none beside a bracket or a `::`.
            let tree = tree.split_whitespace().collect::<Vec<_>>().join(" ").replace(", ", ",").replace("{ ", "{").replace(" }", "}");
            let gives = |leaf: &String| match leaf.rsplit_once(" as ") {
                Some((_, own)) => own == name,
                None => {
                    let (module, own) = leaf.trim_end_matches("::self").rsplit_once("::").unwrap_or(("", leaf));
                    own == name && !module.split("::").all(|part| ["super", "self", "crate"].contains(&part))
                }
            };
            let own: Vec<String> = use_leaves(&tree).into_iter().filter(gives).collect();
            (!own.is_empty()).then(|| (from, own.iter().any(|leaf| leaves.contains(&leaf.as_str()))))
        });
        let found = imports.chain(others.iter().map(|&from| (from, false)));
        let around = found.filter_map(|(from, brush)| {
            let open = enclosing_open(m, from);
            (open < Some(at) && at < block_close(m, from)).then_some((open, brush))
        });
        around.max().is_some_and(|(_, brush)| brush)
    }

    /// The entries that the test takes by position from the list that the call at `at` gives.
    fn taken_from(&self, at: usize, name: &str) -> Vec<Hit> {
        let m = self.m;
        let start = path_start(m, at);
        let Some(end) = matching(m, skip_ws(m, at + name.len())).map(|close| close + 1) else { return vec![] };
        let mut gates = vec![start];
        let mut entries = match self.taken(end) {
            Some((end, index)) => vec![Entry { span: (start, end), index }],
            None => {
                let Some((bound, list)) = self.bound(start, end) else { return vec![] };
                gates.push(bound);
                self.all_taken(&list, bound, start)
            }
        };
        // `lib.first()` and `lib.get(0)` are the `lib[0]` that an assertion names.
        let checked: Vec<_> = entries.iter().filter(|entry| self.is_checked(entry.span)).map(|entry| entry.index).collect();
        entries.retain(|entry| !checked.contains(&entry.index));
        if name == "library" && !entries.is_empty() {
            match arguments(m, at).first().and_then(|&document| self.new_document(document, FUEL)) {
                Some(made) => gates.push(made),
                None => entries.retain(|entry| self.passes_over(entry.span)),
            }
        }
        let list = if name == "defaults" { "the default library" } else { "the brush library of a document" };
        let hit = |Entry { span: (from, to), .. }: Entry| {
            let note = format!("takes a brush of {list} by its position: `{}`", norm(&m[from..to]));
            let mut hit = self.file.hit(from, Rule::DefaultBrush, self.file.test_at(from), note);
            hit.last = self.file.lines.of(to);
            hit.gates.extend(gates.iter().map(|&at| self.file.lines.of(at)));
            hit
        };
        entries.into_iter().map(hit).collect()
    }

    /// The end of the expression that takes one entry by position from the list that ends at `at`, and
    /// the entry's index: `None` for the last one.
    fn taken(&self, mut at: usize) -> Option<(usize, Option<usize>)> {
        let m = self.m;
        // `3`, `1_0`, `3usize` and `0x1`
        let number = |(from, to): Span| {
            let digits: String = m[from..to].trim_ascii().iter().filter(|&&c| c != b'_').map(|&c| char::from(c)).collect();
            let digits = digits.strip_suffix("usize").unwrap_or(&digits);
            let radix = [("0x", 16), ("0o", 8), ("0b", 2)].into_iter().find_map(|(prefix, radix)| Some((digits.strip_prefix(prefix)?, radix)));
            let (digits, radix) = radix.unwrap_or((digits, 10));
            usize::from_str_radix(digits, radix).ok()
        };
        let mut skipped = 0usize;
        loop {
            at = skip_ws(m, at);
            if m.get(at) == Some(&b'[') {
                let close = matching(m, at)?;
                return Some((close + 1, Some(number((at + 1, close))?)));
            }
            let (method, args, end) = self.method(at)?;
            match method {
                "first" | "first_mut" | "next" => return Some((end, Some(skipped))),
                "last" | "last_mut" | "pop" => return Some((end, None)),
                "get" | "get_mut" | "nth" | "remove" | "swap_remove" => return Some((end, Some(skipped.saturating_add(number(args)?)))),
                "skip" => (at, skipped) = (end, skipped.saturating_add(number(args)?)),
                _ if PASSES.contains(&method) => at = end,
                _ => return None,
            }
        }
    }

    /// The method called on the value that ends at `at`, its arguments and the end of the call.
    fn method(&self, at: usize) -> Option<(&str, Span, usize)> {
        let m = self.m;
        let dot = skip_ws(m, at);
        let from = skip_ws(m, dot + 1);
        let name = m.get(from..).filter(|_| m[dot] == b'.')?.iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_ws(m, from + name);
        let close = matching(m, open).filter(|_| m[open] == b'(')?;
        Some((std::str::from_utf8(&m[from..from + name]).ok()?, (open + 1, close), close + 1))
    }

    /// The `let` that binds the list at `start..end` alone, as it is or copied, and the name it gets.
    fn bound(&self, start: usize, mut end: usize) -> Option<(usize, String)> {
        while let Some((method, _, after)) = self.method(end) {
            if !PASSES.contains(&method) {
                return None;
            }
            end = after;
        }
        let m = self.m;
        let at = words(m, b"let", m[..start].iter().rposition(|&c| c == b';' || c == b'}' || c == b'{').unwrap_or(0), start).pop()?;
        let (name, value) = plain_let(m, at)?;
        (unborrowed(m, value) == (start, end)).then_some((at, name))
    }

    /// The entries that the code after the `let` at `bound` takes by position from `list`, up to where it
    /// changes the list, without the ones that it has replaced.
    fn all_taken(&self, list: &str, bound: usize, value: usize) -> Vec<Entry> {
        let m = self.m;
        let (mut entries, mut replaced) = (vec![], vec![]);
        // The length of the list is not known here, so `lib[13]` can be the replaced `lib.last()`.
        let own_brush = |replaced: &[Option<usize>], index: Option<usize>| replaced.iter().any(|r| *r == index || r.is_none() != index.is_none());
        let own = |at: usize| let_binding(m, list.as_bytes(), at) == Some(bound) && inner_binding(m, list, at).is_none_or(|inner| inner < bound);
        for at in words(m, list.as_bytes(), statement_end(m, value), block_close(m, bound)) {
            let head = m[..at].trim_ascii_end();
            if head.ends_with(b".") && !head.ends_with(b"..") || head.ends_with(b"::") || !own(at) {
                continue;
            }
            let after = at + list.len();
            let taken = self.taken(after);
            match taken {
                // `lib[0] = nib;` and `*lib.first_mut().unwrap() = nib;` put another brush there.
                Some((end, index)) if is_assignment(m, skip_ws(m, self.unwrapped(end))) => {
                    replaced.push(index);
                    continue;
                }
                Some((end, index)) if !own_brush(&replaced, index) => entries.push(Entry { span: (at, end), index }),
                None if is_assignment(m, skip_ws(m, after)) => break,
                _ => {}
            }
            let changes = |method: &str| !READS.contains(&method) && !["first", "first_mut", "last", "last_mut"].contains(&method);
            if self.method(after).is_some_and(|(method, ..)| changes(method)) || taken.is_none() && head.ends_with(b"mut") {
                break;
            }
        }
        entries
    }

    /// The end of the entry that ends at `to`, with the `unwrap()` after a `first()`.
    fn unwrapped(&self, to: usize) -> usize {
        self.method(to).filter(|(method, ..)| ["unwrap", "expect"].contains(method)).map_or(to, |(_, _, end)| end)
    }

    /// Whether an assertion reads the name of the entry at `from..to`.
    fn is_checked(&self, (from, to): Span) -> bool {
        let m = self.m;
        // `lib.first().map(|b| b.name.as_str())`
        if self.method(to).is_some_and(|(method, (open, close), _)| method == "map" && !words(m, b"name", open, close).is_empty()) {
            return self.in_assertion(from);
        }
        let field = skip_ws(m, self.unwrapped(to));
        m.get(field) == Some(&b'.')
            && words(m, b"name", field, m.len().min(field + 64)).first() == Some(&skip_ws(m, field + 1))
            && self.in_assertion(from)
    }

    /// Whether `at` is in what an assertion checks, not in its message.
    fn in_assertion(&self, at: usize) -> bool {
        let mut asserts = macro_calls(self.m, 0, self.m.len()).into_iter().filter(|a| is_assert_macro(&a.name));
        asserts.any(|a| {
            // Which arguments of another macro (`assert_matches!`) are its message is not known: the
            // first one is not.
            let checked = guard_arg_count(&a.name).max(1);
            a.args.iter().take(checked).any(|&(from, to)| from <= at && at < to)
        })
    }

    /// Whether the kind of the entry at `from..to` is the value of an `if let` without an `else`.
    fn passes_over(&self, (from, to): Span) -> bool {
        let m = self.m;
        let kind = m[skip_ws(m, self.unwrapped(to))..].strip_prefix(b".kind").map(|rest| m.len() - rest.len());
        let Some(end) = kind.map(|end| skip_ws(m, end)) else { return false };
        // The block comes next, or after more conditions (`&& c.size < 9.0`).
        let mut open = end;
        if m[open..].starts_with(b"&&") {
            while let Some(c) = m.get(open).filter(|c| !b"{;}".contains(c)) {
                open = if b"([".contains(c) { matching(m, open).unwrap_or(open) + 1 } else { open + 1 };
            }
        }
        let Some(close) = matching(m, open).filter(|_| m[open] == b'{') else { return false };
        // The `let` whose value starts with the entry.
        let from_let = words(m, b"let", from.saturating_sub(400), from).pop().filter(|&at| {
            let equals = let_pattern_end(m, at + "let".len());
            m.get(equals) == Some(&b'=') && unborrowed(m, (equals + 1, end)).0 == from
        });
        let conditional = from_let.is_some_and(|at| [&b"if"[..], b"&&"].iter().any(|word| m[..at].trim_ascii_end().ends_with(word)));
        let after = &m[skip_ws(m, close + 1)..];
        conditional && !(after.starts_with(b"else") && !after.get(4).copied().is_some_and(is_ident))
    }

    /// Where the document in `span` is made, when it is a local with the default brushes.
    fn new_document(&self, span: Span, fuel: usize) -> Option<usize> {
        let m = self.m;
        let fuel = fuel.checked_sub(1)?;
        let (at, end) = unborrowed(m, span);
        let name = std::str::from_utf8(&m[at..end]).ok().filter(|name| !name.is_empty() && name.bytes().all(is_ident))?;
        let bound = let_binding(m, name.as_bytes(), at)?;
        if inner_binding(m, name, at).is_some_and(|inner| inner > bound) {
            return None;
        }
        let equals = let_pattern_end(m, bound + "let".len());
        let value = unborrowed(m, (equals + 1, statement_end(m, equals)));
        // The place of the name in `let (mut d, id) = doc_line();`.
        let place = tuple(m, unborrowed(m, (bound + "let".len(), equals)));
        let named = |(from, to): Span| m[from..to].trim_ascii().split(|&c| c == b' ').next_back() == Some(name.as_bytes());
        let place = place.map(|parts| parts.into_iter().position(named));
        if m.get(equals) != Some(&b'=') || place == Some(None) {
            return None;
        }
        let new = self.gives_document(value, place.flatten(), fuel);
        // A local stays as it was made when its `let` has no `mut`, also not in a `&mut own` that it holds.
        let fixed = words(m, b"mut", bound, statement_end(m, equals)).is_empty();
        (new && (fixed || self.keeps_brushes((value.1, at), &[Document { name: name.to_owned(), reference: false }], &mut vec![]))).then_some(bound)
    }

    /// Whether the expression in `span`, or the part of a tuple at `place` in it, is a new document with
    /// the default brushes.
    fn gives_document(&self, span: Span, place: Option<usize>, fuel: usize) -> bool {
        let m = self.m;
        if let Some(parts) = tuple(m, span) {
            return place.and_then(|place| parts.get(place)).is_some_and(|&part| self.gives_document(part, None, fuel));
        }
        if place.is_none() && self.new_document(span, fuel).is_some() {
            return true;
        }
        if norm(&m[span.0..span.1]).ends_with(".clone()") {
            let dot = m[..span.1].iter().rposition(|&c| c == b'.').unwrap_or(span.0);
            return self.new_document((span.0, dot), fuel).is_some();
        }
        let Some((at, name)) = whole_call(m, span) else { return false };
        if makes_document(m, at, &name) {
            return place.is_none();
        }
        let Some(fuel) = fuel.checked_sub(1) else { return false };
        let [callee] = called(self.file, self.callables(), &name, at)[..] else { return false };
        self.returned(callee).is_some_and(|value| self.gives_document(value, place, fuel))
    }

    /// The expression that ends the body of the function or closure `callee`, when nothing returns before.
    fn returned(&self, callee: usize) -> Option<Span> {
        let m = self.m;
        let callee = &self.callables()[callee];
        // The body of a closure starts at the `|` after its parameters.
        let open = if callee.scope.is_some() { skip_ws(m, callee.body.0 + 1) } else { callee.body.0 };
        if !words(m, b"return", open, callee.body.1).is_empty() {
            return None;
        }
        if m.get(open) != Some(&b'{') {
            return Some((open, callee.body.1 + 1));
        }
        let close = matching(m, open)?;
        let (mut from, mut at) = (open + 1, open + 1);
        while at < close {
            let end = if b"([{".contains(&m[at]) { matching(m, at)? } else { at };
            if m[end] == b';' || m[end] == b'}' {
                from = end + 1;
            }
            at = end + 1;
        }
        Some(unborrowed(m, (from, close))).filter(|(from, to)| from < to)
    }

    /// Whether the code in `span`, with the functions of the file that it calls, stores no brushes in a
    /// document, and lends the documents `names` to no method and no function of another file that can
    /// change them. Which document a `store` writes to is not followed.
    fn keeps_brushes(&self, (from, to): Span, names: &[Document], seen: &mut Vec<usize>) -> bool {
        let m = self.m;
        let stores = ["unknown", "DOC_KEY"].iter().any(|word| !words(m, word.as_bytes(), from, to).is_empty());
        if stores || names.iter().any(|d| words(m, d.name.as_bytes(), from, to).into_iter().any(|at| self.changes(d, at))) {
            return false;
        }
        calls_at(m, from, to).into_iter().filter(|(_, _, method)| !method).all(|(at, call, _)| {
            !["store", "append"].contains(&call.as_str())
                && called(self.file, self.callables(), &call, at).into_iter().all(|callee| {
                    if seen.contains(&callee) {
                        return true;
                    }
                    seen.push(callee);
                    self.keeps_brushes(self.callables()[callee].body, &self.changeable(callee), seen)
                })
        })
    }

    /// The names that the function or closure `callee` can change a document through: its parameters
    /// and its `mut` locals.
    fn changeable(&self, callee: usize) -> Vec<Document> {
        let m = self.m;
        let callee = &self.callables()[callee];
        let head = norm(&m[callee.span.0..callee.body.0]);
        // `d: &mut Document`, `d: &'a mut Document`, and `|d|`, whose type is not written.
        let reference = |name: &str| {
            let typed = head.match_indices(&format!("{name}:")).find(|&(at, _)| !head[..at].ends_with(|c: char| c == '_' || c.is_alphanumeric()));
            typed.is_none_or(|(at, colon)| {
                let kind = &head[at + colon.len()..];
                let kind = &kind[..kind.find([',', ')', '|']).unwrap_or(kind.len())];
                kind.starts_with('&') && kind.contains("mut")
            })
        };
        let params = callee.params.iter().map(|name| Document { name: name.clone(), reference: reference(name) });
        let bindings = words(m, b"mut", callee.body.0, callee.body.1).into_iter().filter(|&at| !m[..at].trim_ascii_end().ends_with(b"&"));
        let locals = bindings.map(|at| {
            let from = skip_ws(m, at + "mut".len());
            let to = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
            Document { name: String::from_utf8_lossy(&m[from..to]).into_owned(), reference: false }
        });
        params.chain(locals).filter(|d| !d.name.is_empty()).collect()
    }

    /// Whether the code at `at` gives the document `d` another value, or lends it for a change to
    /// anything but a function of the file, whose body [`keeps_brushes`](Self::keeps_brushes) reads.
    fn changes(&self, d: &Document, at: usize) -> bool {
        let m = self.m;
        let (head, after) = (m[..at].trim_ascii_end(), skip_ws(m, at + d.name.len()));
        if head.ends_with(b".") {
            return false;
        }
        // `&mut d`, and `&mut *d` of a `d` that is a reference.
        let lent = head.strip_suffix(b"*").unwrap_or(head).trim_ascii_end().ends_with(b"&mut") && m.get(after) != Some(&b'.');
        // `insert(d)`, where `d` is a `&mut Document`.
        let given = d.reference && matches!(head.last(), Some(b'(' | b',')) && matches!(m.get(after), Some(b')' | b','));
        if !lent && !given {
            return is_assignment(m, after) && !head.ends_with(b"let") && !head.ends_with(b"mut");
        }
        let call = enclosing_open(m, at).filter(|&open| m[open] == b'(').map(|open| m[..open].trim_ascii_end());
        let callee = call.map(|call| (call.len() - call.iter().rev().take_while(|&&c| is_ident(c)).count(), call.len()));
        match callee {
            Some((from, to)) if from < to => {
                let own = String::from_utf8_lossy(&m[from..to]);
                m[..from].trim_ascii_end().ends_with(b".") || called(self.file, self.callables(), &own, from).is_empty()
            }
            // `add::<Brush>(d)`
            Some((_, to)) if m[..to].ends_with(b">") => true,
            // `(d, id)` only passes the document on.
            _ => lent,
        }
    }
}

/// The parts of `(d, id)`, when that is the whole of `span`.
fn tuple(m: &[u8], span: Span) -> Option<Vec<Span>> {
    let (from, to) = unborrowed(m, span);
    let whole = m.get(from) == Some(&b'(') && matching(m, from) == Some(to - 1);
    whole.then(|| split_args(m, from + 1, to - 1))
}

/// Whether the call at `at` is `Document::new` or `Document::new_with_mode`.
fn makes_document(m: &[u8], at: usize, name: &str) -> bool {
    let path = &m[path_start(m, at)..at];
    ["new", "new_with_mode"].contains(&name) && (path == b"Document::" || path.ends_with(b"::Document::"))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits_in(path: &str, src: &str) -> Vec<super::Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "default-brush").collect()
    }

    fn hits(src: &str) -> Vec<super::Hit> {
        hits_in("crates/x/src/tests.rs", src)
    }

    const FILE: &str = "fn doc_line() -> (Document, NodeId) {\n    let mut d = Document::new(9.0, 9.0);\n    let id = d.alloc_id();\n    (d, id)\n}\n\
        fn copied() -> Document {\n    let (d, _) = doc_line();\n    d\n}\n\
        fn stored() -> Document {\n    let mut d = Document::new(9.0, 9.0);\n    vectorcraft_brush::store(&mut d, &[nib()]);\n    d\n}\n\
        fn put(d: &mut Document) {\n    vectorcraft_brush::append(d, &[nib()]);\n}\n\
        fn renamed(d: &mut Document) {\n    let doc = d;\n    vectorcraft_brush::store(doc, &[nib()]);\n}\n\
        fn prepare(d: &mut Document) {\n    kit::add_brushes(d);\n}\n\
        fn lent<'a>(d: &'a mut Document) {\n    kit::add_brushes(&mut *d);\n}\n\
        fn pair() -> (Document, Document) {\n    let d = Document::new(9.0, 9.0);\n    (d, load(FILE).unwrap())\n}\n\
        fn or_blank(d: Option<Document>) -> Document {\n    d.unwrap_or_else(|| Document::new(9.0, 9.0))\n}\n\
        fn lengthen(d: &mut Document) {\n    d.layers[0].visible = true;\n}\n";

    fn in_test(body: &str) -> usize {
        hits(&format!("{FILE}#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_default_brush_taken_by_position_is_reported() {
        for body in [
            "let b = vectorcraft_brush::defaults()[0].clone();",
            "let b = vectorcraft_brush::defaults().first().unwrap();",
            "let b = vectorcraft_brush::defaults().iter().nth(3).unwrap();",
            "let b = vectorcraft_brush::defaults()\n    .iter()\n    .skip(2)\n    .next()\n    .unwrap();",
            "let mut lib = vectorcraft_brush::defaults().to_vec();\nlib[0].name = \"Mine\".into();",
            "let d = Document::new(9.0, 9.0);\nlet b = vectorcraft_brush::library(&d).remove(0);",
            "let d = vectorcraft_doc::Document::new_with_mode(9.0, 9.0, mode);\nlet known = vectorcraft_brush::library(&d)[0].name.clone();",
            "let (mut d, id) = doc_line();\nd.node_mut(id).unwrap().visible = true;\nlet mut lib = vectorcraft_brush::library(&d);\nlet mut b = lib[0].clone();\nlib.push(b);",
            "let d = copied();\nlet lib = vectorcraft_brush::library(&d);\nassert_eq!(lib.len(), 14);\nlet b = lib.last().unwrap();",
            "let mut d = Document::new(9.0, 9.0);\nlengthen(&mut d);\nlet b = &vectorcraft_brush::library(&d)[1];",
            "let a = Document::new(9.0, 9.0);\nlet d = a.clone();\nlet b = &vectorcraft_brush::library(&d)[1];",
            "use vectorcraft_brush::{self as brush, Brush};\nlet b = brush::defaults()[0].clone();",
            "use vectorcraft_brush::{Brush, defaults};\nlet b = defaults()[0].clone();",
            // The document is one that the rule cannot follow, but another type of brush goes unseen.
            "edit(|d| {\nlet mut lib = vectorcraft_brush::library(d);\nif let BrushKind::Calligraphic(c) = &mut lib[0].kind {\nc.size = 9.0;\n}\n});",
            "edit(|d| {\nlet mut lib = vectorcraft_brush::library(d);\nlib[0].name = \"X\".into();\nif let BrushKind::Calligraphic(c) = &mut lib[0].kind {\nc.size = 9.0;\n}\n});",
            "edit(|d| {\nlet mut lib = vectorcraft_brush::library(d);\nif let BrushKind::Calligraphic(c) = &mut lib.first_mut().unwrap().kind {\nc.size = 9.0;\n}\n});",
            "edit(|d| {\nlet mut lib = vectorcraft_brush::library(d);\nif let BrushKind::Calligraphic(c) = &mut lib[0].kind && c.size < max(9.0, 2.0) {\nc.size = 9.0;\n}\n});",
            "let lib = vectorcraft_brush::defaults();\nassert_eq!(lib[0].name, \"3 pt. Round\");\nlet b = &lib[3];",
            "let lib = vectorcraft_brush::defaults();\nassert_eq!(lib.get(0).unwrap().name, \"3 pt. Round\");\nlet b = lib.get(1).unwrap();",
            "let lib = vectorcraft_brush::defaults();\nassert_eq!(lib[0].name, \"3 pt. Round\");\nlet b = lib.iter().skip(1).next().unwrap();",
            // Another entry is replaced.
            "let mut lib = vectorcraft_brush::defaults().to_vec();\nlib[0] = nib();\nlet b = &lib[1];",
            // The brushes are stored in another document: `d` has no `mut`.
            "let d = Document::new(9.0, 9.0);\nlet mut other = Document::new(9.0, 9.0);\nvectorcraft_brush::store(&mut other, &[nib()]);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let d = Document::new(9.0, 9.0);\nlet mut other = Document::new(9.0, 9.0);\nvectorcraft_brush::store(&mut other, &vectorcraft_brush::library(&d));\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let d = Document::new(9.0, 9.0);\nedit(|d| vectorcraft_brush::store(d, &[nib()]));\nlet b = &vectorcraft_brush::library(&d)[0];",
            "use vectorcraft_brush::defaults;\nimpl Kit {\nfn defaults(&self) -> Brush {\ndefaults()[0].clone()\n}\n}",
            // The `let` is in another block than the call.
            "use vectorcraft_brush::defaults;\n{\nlet defaults = || [7];\n}\nlet b = defaults()[0].clone();",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
        assert_eq!(in_test("let lib = vectorcraft_brush::defaults();\nlet a = lib[0].clone();\nlet b = lib[1].clone();"), 2, "each entry");
        for index in ["0x1", "0b1", "0o1", "0x0_1usize"] {
            let body = format!("let lib = vectorcraft_brush::defaults();\nassert_eq!(lib[0].name, \"3 pt. Round\");\nlet b = &lib[{index}];");
            assert_eq!(in_test(&body), 1, "the assertion is about another entry: {index}");
            assert_eq!(in_test(&body.replace("lib[0]", "lib[1]")), 0, "{index}");
        }
        for message in [
            "assert!(ready, \"brush: {}\", lib[0].name);",
            "assert_eq!(n, 14, \"brush: {}\", lib[0].name);",
            "assert_brush!(ready, \"brush: {}\", lib[0].name);",
        ] {
            let body = format!("let lib = vectorcraft_brush::defaults();\n{message}\nlet b = &lib[0];");
            assert_eq!(in_test(&body), 2, "a name in a message is not checked: {message}");
        }
        assert_eq!(hits_in("crates/brush/src/tests.rs", "#[test]\nfn t() {\nlet b = defaults()[0].clone();\n}\n").len(), 1);
        let passed_on =
            "use vectorcraft_brush as brush;\nmod tests {\nuse super::brush;\n#[test]\nfn t() {\nlet b = brush::defaults()[0].clone();\n}\n}\n";
        assert_eq!(hits(passed_on).len(), 1, "an import of the module around");
    }

    #[test]
    fn a_brush_taken_another_way_or_from_another_library_is_not_reported() {
        for body in [
            "let b = vectorcraft_brush::defaults().iter().find(|b| b.name == \"Chain\").unwrap();",
            "let b = vectorcraft_brush::find(&d, \"Chain\").unwrap();",
            "let lib = vectorcraft_brush::defaults();\nlet i = lib.iter().position(|b| b.name == \"Chain\").unwrap();\nlet b = &lib[i];",
            "for b in vectorcraft_brush::defaults() {}",
            "let few = &vectorcraft_brush::defaults()[..2];",
            // The order of the library is what the test is about.
            "assert_eq!(vectorcraft_brush::defaults()[0].name, \"3 pt. Round\");",
            "let lib = vectorcraft_brush::defaults();\nassert_eq!(lib.first().map(|b| b.name.as_str()), Some(\"3 pt. Round\"));\nlet b = &lib[0];",
            "let lib = vectorcraft_brush::defaults();\nassert_eq!(lib.get(0).unwrap().name, \"3 pt. Round\");\nlet b = &lib[0];",
            "let lib = vectorcraft_brush::defaults();\nassert_eq!(lib[3].name, \"Flat\");\nlet b = lib.iter().skip(1).nth(2).unwrap();",
            "let lib = vectorcraft_brush::defaults();\nassert!(lib[0].name == \"3 pt. Round\", \"another brush is first\");\nlet b = &lib[0];",
            "let lib = vectorcraft_brush::defaults();\nassert_matches!(lib[0].name.as_str(), \"3 pt. Round\");\nlet b = &lib[0];",
            // The library is not the default one.
            "let d = stored();\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nvectorcraft_brush::store(&mut d, &[nib()]);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nput(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nkit::add_brushes(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nprepare(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nclip.import_into(&mut d, &choices).unwrap();\nlet b = vectorcraft_brush::library(&d).last().unwrap().clone();",
            "let put = |d| kit::add_brushes(d);\nlet mut d = Document::new(9.0, 9.0);\nput(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nlent(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let (d, loaded) = pair();\nlet b = &vectorcraft_brush::library(&loaded)[0];",
            "let d = or_blank(read_back(&doc));\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let make = || {\nlet mut d = Document::new(9.0, 9.0);\nkit::add_brushes(&mut d);\nd\n};\nlet d = make();\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nd.unknown.insert(\"brushes\".into(), json!([]));\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nd = read_back(&d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let d = read_back(&doc);\nlet BrushKind::Art(a) = &vectorcraft_brush::library(&d)[0].kind else { panic!(\"art\") };",
            "let lib = vectorcraft_brush::library(&s.doc().unwrap().doc);\nlet b = &lib[0];",
            "edit(|d| {\nlet lib = vectorcraft_brush::library(d);\nif let BrushKind::Art(a) = &lib[0].kind {\nread(a);\n} else {\npanic!(\"art\");\n}\n});",
            // The test changes the list first, or replaces the entry.
            "let mut lib = vectorcraft_brush::defaults().to_vec();\nlib.insert(0, nib());\nlet b = &lib[0];",
            "let mut lib = vectorcraft_brush::defaults().to_vec();\nlib[0] = nib();\nlet b = &lib[0];",
            "let mut lib = vectorcraft_brush::defaults().to_vec();\n*lib.first_mut().unwrap() = nib();\nlet b = &lib[0];",
            "let mut lib = vectorcraft_brush::defaults().to_vec();\n*lib.last_mut().unwrap() = nib();\nlet b = &lib[13];",
            "let mut lib = vectorcraft_brush::defaults().to_vec();\nlib[13] = nib();\nlet b = lib.last().unwrap();",
            "let mut lib = vectorcraft_brush::defaults().to_vec();\nlib = nibs();\nlet b = &lib[0];",
            // A closure can store in the document that it is given.
            "let put = |d: &mut Document| vectorcraft_brush::store(d, &[nib()]);\nlet mut d = Document::new(9.0, 9.0);\nput(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nlet put = |d: &mut Document| vectorcraft_brush::store(d, &[nib()]);\nput(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nd.edit(|d| vectorcraft_brush::store(d, &[nib()]));\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nd.edit(|t| vectorcraft_brush::store(t, &[nib()]));\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nrenamed(&mut d);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nlet put = |t: &mut Document| vectorcraft_brush::store(t, &[nib()]);\nd.edit(put);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut d = Document::new(9.0, 9.0);\nlet mut other = Document::new(9.0, 9.0);\nvectorcraft_brush::store(&mut other, &[nib()]);\nd.clone_from(&other);\nlet b = &vectorcraft_brush::library(&d)[0];",
            "let mut own = Document::new(9.0, 9.0);\nlet (d, n) = (&mut own, 1);\nvectorcraft_brush::store(d, &[nib()]);\nlet b = &vectorcraft_brush::library(d)[0];",
            "let mut own = Document::new(9.0, 9.0);\nlet d = &mut own;\nvectorcraft_brush::store(d, &[nib()]);\nlet b = &vectorcraft_brush::library(d)[0];",
            // Other lists of the same name.
            "let b = parser::defaults()[0].clone();",
            "let b = defaults()[0].clone();",
            "let b = brush::defaults()[0].clone();",
            "use vectorcraft_brush::defaults;\nassert!(!defaults().is_empty());\nlet defaults = || [7];\nassert_eq!(defaults()[0], 7);",
            "use vectorcraft_brush::defaults;\n{\nuse parser::defaults;\nlet b = defaults()[0].clone();\n}",
            "use vectorcraft_brush::defaults;\n{\nfn defaults() -> [u8; 1] {\n[7]\n}\nlet b = defaults()[0];\n}",
            "{\nuse vectorcraft_brush::defaults;\n}\nlet b = defaults()[0].clone();",
            "let nib = brush_library().remove(0);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
        assert!(hits("fn check_order() {\n    assert_eq!(vectorcraft_brush::defaults()[0].name, \"3 pt. Round\");\n}\n").is_empty(), "a helper");
        assert!(hits_in("crates/x/src/lib.rs", "fn first() -> Brush {\n    vectorcraft_brush::defaults()[0].clone()\n}\n").is_empty(), "not a test");
    }

    #[test]
    fn the_hit_covers_the_list_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet d = Document::new(9.0, 9.0);\nlet lib = vectorcraft_brush::library(&d);\nlet n = 1;\nlet b = lib[0].clone();\n}\n";
        let found = hits(src);
        let notes = found.iter().map(|h| (h.line, h.note.as_str())).collect::<Vec<_>>();
        assert_eq!(notes, [(6, "takes a brush of the brush library of a document by its position: `lib[0]`")]);
        for (line, touched) in [(3, true), (4, true), (5, false), (6, true)] {
            assert_eq!(touches(&found[0], Some(&[line].into())), touched, "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("default-brush") && failed.contains("vectorcraft_brush::find"), "{failed}");
        let allowed = src.replace("let b", "// test-lint: allow default-brush the order is under test\nlet b");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
