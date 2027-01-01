//! The `default-swatch` rule: a test that adds a swatch under a name that a new document already has.
//!
//! `Document::new` gives a document the default swatches, and a link to a swatch finds the first
//! one of its name. A swatch that a test pushes as "Orange" is therefore never used: the test reads
//! the default "Orange", whose color, `global` and `spot` can differ from the ones it wrote. The
//! command `swatch.new` gives the new swatch a free name instead ("Orange 2"), so a later "Orange"
//! is the default one there too.
//!
//! The rule reads the default names from `base_swatches` in `crates/color/src/swatch.rs`. The names in
//! the default color groups count for `swatch.new` only: a link looks in the groups last, so a pushed
//! swatch comes first. The rule reports, in test code:
//!
//! - `d.swatches.push(…)` and `d.swatches.extend(…)` where `d` is a local that holds
//!   `Document::new(…)`, `Document::new_with_mode(…)`, a clone of such a local, or what a function of
//!   the file that calls one of them returns. The name can be a literal, a constant or local of the
//!   file, an item of an array that a loop or an iterator closure goes through, or an argument of a
//!   function of the file.
//! - `swatch.new` with a name, a literal or a local, that the test uses again after the command in a
//!   statement that mentions a swatch.
//!
//! These are not reported:
//!
//! - `d.swatches.insert(0, …)`, which puts the swatch before the default one.
//! - A test that changes the palette in another way before it adds the swatch (`clear`, `retain`, an
//!   assignment, `swatch.delete`), or that opens a document or a library.
//! - `swatch.new` in a test that also names a numbered copy ("Orange 2"), which tests the numbering.
//! - A document or a name that the rule cannot follow.

use std::collections::BTreeSet;
use std::sync::OnceLock;

use super::{
    File, Hit, Rule, calls_at, closure_params_end, contains, enclosing_open, in_regions, inner_binding, is_assignment, is_ident, item_at,
    let_binding, let_pattern_end, literals_in, loop_body, mask, matching, norm, norm_words, shadow_binding, skip_ws, split_args, statement_end,
    unescape, words,
};

type Span = (usize, usize);

/// How many locals, functions and arrays one value is followed through.
const FUEL: usize = 6;

/// The file that defines the default palette.
const PALETTE: &str = include_str!("../../../crates/color/src/swatch.rs");

/// The names of the default swatches outside the color groups.
fn default_names() -> &'static BTreeSet<String> {
    static NAMES: OnceLock<BTreeSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| names_in(PALETTE, false))
}

/// The names that `swatch.new` finds taken in a new document: the default swatches, the color groups
/// and their swatches. The grays ("K=50") are left out.
fn taken_names() -> &'static BTreeSet<String> {
    static NAMES: OnceLock<BTreeSet<String>> = OnceLock::new();
    NAMES.get_or_init(|| names_in(PALETTE, true))
}

/// The names in `base_swatches` in `src`: its string literals, without the colors (`#ed1c24`) and the
/// formatted names of the grays. Without `grouped`, only the literals before `let groups`.
fn names_in(src: &str, grouped: bool) -> BTreeSet<String> {
    let m = mask(src);
    let body = words(&m, b"fn", 0, m.len()).into_iter().filter_map(|at| item_at(&m, at)).find(|(name, ..)| *name == b"base_swatches");
    let Some((_, _, open, close)) = body else { return BTreeSet::new() };
    let groups = words(&m, b"groups", open, close).first().copied().filter(|_| !grouped);
    literals_in(src.as_bytes(), &m, open, groups.unwrap_or(close))
        .into_iter()
        .map(|text| unescape(&String::from_utf8_lossy(&text)))
        .filter(|text| !text.starts_with('#') && !text.contains('{'))
        .collect()
}

/// A function of the file: its name, its `fn`, its parameters (inside the brackets) and its body.
struct Function {
    name: String,
    at: usize,
    params: Span,
    body: Span,
}

struct Source<'a> {
    file: &'a File<'a>,
    m: &'a [u8],
    functions: Vec<Function>,
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m[..];
    if !contains(m, b".swatches") && !contains(file.src, b"\"swatch.new\"") {
        return vec![];
    }
    let functions = words(m, b"fn", 0, m.len()).into_iter().filter_map(|at| {
        let (name, _, open, close) = item_at(m, at)?;
        let list = (at..open).find(|&p| m[p] == b'(')?;
        Some(Function { name: String::from_utf8_lossy(name).into_owned(), at, params: (list + 1, matching(m, list)?), body: (open + 1, close) })
    });
    let source = Source { file, m, functions: functions.collect() };
    let mut hits = source.pushes();
    hits.extend(source.commands());
    hits
}

impl Source<'_> {
    /// The swatches pushed onto the palette of a new document.
    fn pushes(&self) -> Vec<Hit> {
        let m = self.m;
        let mut hits: Vec<Hit> = vec![];
        for at in words(m, b"swatches", 0, m.len()) {
            let Some(receiver) = m[..at].trim_ascii_end().strip_suffix(b".").filter(|_| in_regions(&self.file.regions, at)) else { continue };
            let Some((method, args)) = self.method(at + "swatches".len()) else { continue };
            // A field of another value (`group.palette.swatches`) or a call is not a local.
            let name = self.last_name(receiver.trim_ascii_end().len());
            if !["push", "extend"].contains(&method) || name.is_empty() {
                continue;
            }
            let mut names = self.swatch_names(args, FUEL);
            names.retain(|(text, _)| default_names().contains(text));
            if names.is_empty() {
                continue;
            }
            let Some(made) = self.new_document(name, at, FUEL) else { continue };
            for (text, literal) in names {
                let note = format!("adds a swatch named \"{text}\", which a new document already has: a link to \"{text}\" finds the default one");
                let mut hit = self.file.hit(literal, Rule::DefaultSwatch, self.file.test_at(literal), note);
                hit.gates.extend([at, made].map(|p| self.file.lines.of(p)));
                // One name can reach several pushes.
                match hits.iter_mut().find(|other| other.line == hit.line && other.note == hit.note) {
                    Some(other) => other.gates.extend(hit.gates),
                    None => hits.push(hit),
                }
            }
        }
        hits
    }

    /// The swatches `swatch.new` adds under a name that the test writes again later.
    fn commands(&self) -> Vec<Hit> {
        let mut hits = vec![];
        for t in &self.file.tests {
            let literals = self.literals((t.open, t.close));
            for (i, (command, _)) in literals.iter().enumerate().filter(|(_, (_, text))| text == "swatch.new") {
                // `"swatch.new", json!({"name": "Orange", …})`: the name is a field of the object that follows.
                // It is inside the brackets around the command: a list of commands can give the next one an object.
                let within = enclosing_open(self.m, *command).and_then(|open| matching(self.m, open)).unwrap_or(t.close);
                let Some(brace) = (*command..within).find(|&p| matches!(self.m[p], b'{' | b';')).filter(|&p| self.m[p] == b'{') else { continue };
                let Some(end) = matching(self.m, brace) else { continue };
                // A command that the test expects to fail adds no swatch.
                let after = norm(&self.m[end..statement_end(self.m, end)]);
                if [".is_err()", ".unwrap_err()", ".expect_err("].iter().any(|refused| after.contains(refused)) {
                    continue;
                }
                let field = literals[i + 1..].iter().position(|(at, text)| {
                    text == "name"
                        && *at < end
                        && enclosing_open(self.m, *at) == Some(brace)
                        && norm(&self.m[*at..end]).trim_start_matches([' ', '"']).starts_with(':')
                });
                let Some((key, _)) = field.and_then(|field| literals.get(i + 1 + field)) else { continue };
                let Some(value) = split_args(self.m, brace + 1, end).into_iter().find(|&(from, to)| from <= *key && *key < to) else { continue };
                let Some(colon) = self.literal_end(*key).map(|close| skip_ws(self.m, close + 1)) else { continue };
                let value = self.trimmed((colon + 1, value.1));
                // The value is a literal or a local alone.
                let local = self.plain_name(value);
                let whole = self.m[value.0] == b'"' && self.literal_end(value.0).is_some_and(|close| close + 1 == value.1);
                if !whole && local.is_empty() {
                    continue;
                }
                let reads = if whole { vec![] } else { self.reads(local, value.0, (end, t.close)) };
                for (name, name_at) in self.texts(value, FUEL).into_iter().filter(|(name, _)| taken_names().contains(name)) {
                    let numbered = literals.iter().any(|(_, text)| text.strip_prefix(name.as_str()).is_some_and(is_number));
                    let again = literals.iter().filter(|(at, text)| *at > end && *text == name).map(|(at, _)| *at).chain(reads.iter().copied());
                    let again: Vec<usize> = again.filter(|&at| self.about_a_swatch(at, (end, t.close))).collect();
                    if numbered || again.is_empty() || !self.keeps_palette((t.open, brace)) {
                        continue;
                    }
                    let note = format!(
                        "`swatch.new` names the swatch \"{name} 2\", since a new document has a \"{name}\": the later \"{name}\" is the default one"
                    );
                    let mut hit = self.file.hit(name_at, Rule::DefaultSwatch, &t.name, note);
                    hit.gates.extend(again.into_iter().chain([*command, value.0]).map(|at| self.file.lines.of(at)));
                    hits.push(hit);
                }
            }
        }
        hits
    }

    /// Where the code in `span` reads the local `name` that `at` reads.
    fn reads(&self, name: &str, at: usize, (from, to): Span) -> Vec<usize> {
        let m = self.m;
        let bound = shadow_binding(m, name, at);
        let mut uses = words(m, name.as_bytes(), from, to);
        uses.retain(|&p| {
            let before = m[..p].trim_ascii_end();
            let after = &m[skip_ws(m, p + name.len())..];
            // `w.name`, `Swatch { name: … }`, and the place that binds another local of the name.
            let field = before.ends_with(b".") || after.starts_with(b":") && !after.starts_with(b"::");
            let binds = before.ends_with(b"|") || [&b"let"[..], b"mut", b"for"].iter().any(|word| before.ends_with(word));
            !field && !binds && shadow_binding(m, name, p) == bound
        });
        uses
    }

    /// Whether the statement around `at`, inside `span`, is about swatches: another object can have
    /// the name of a swatch, such as the "Black" plate.
    fn about_a_swatch(&self, at: usize, (from, to): Span) -> bool {
        let start = self.m[from..at].iter().rposition(|&c| c == b';').map_or(from, |p| from + p + 1);
        let end = self.m[at..to].iter().position(|&c| c == b';').map_or(to, |p| at + p);
        contains(&self.m[start..end].to_ascii_lowercase(), b"swatch") || self.literals((start, end)).iter().any(|(_, text)| text.contains("swatch"))
    }

    /// The method called on the value that ends at `at`, and the span of its arguments.
    fn method(&self, at: usize) -> Option<(&str, Span)> {
        let m = self.m;
        let from = skip_ws(m, skip_ws(m, at) + usize::from(m.get(skip_ws(m, at)) == Some(&b'.')));
        let end = from + m[from..].iter().take_while(|&&c| is_ident(c)).count();
        let open = skip_ws(m, end);
        let close = matching(m, open).filter(|_| m[open] == b'(')?;
        (from > skip_ws(m, at)).then_some((std::str::from_utf8(&m[from..end]).ok()?, (open + 1, close)))
    }

    /// The plain local whose name ends at `end`, or an empty string for a field, a path or a call.
    fn last_name(&self, end: usize) -> &str {
        let from = end - self.m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
        let field = self.m[..from].trim_ascii_end().last().is_some_and(|&c| c == b'.' || c == b':');
        if field { "" } else { std::str::from_utf8(&self.m[from..end]).unwrap_or_default() }
    }

    /// The only function of the file named `name`.
    fn function(&self, name: &str) -> Option<&Function> {
        let mut named = self.functions.iter().filter(|f| f.name == name);
        named.next().filter(|_| named.next().is_none())
    }

    /// The value of the `let` that binds `name` alone at `at`, without the statement's `;`.
    fn local(&self, name: &str, at: usize) -> Option<Span> {
        let bound = let_binding(self.m, name.as_bytes(), at)?;
        if inner_binding(self.m, name, at).is_some_and(|inner| inner > bound) {
            return None;
        }
        let equals = let_pattern_end(self.m, bound + "let".len());
        (self.m.get(equals) == Some(&b'=')).then(|| self.trimmed((equals + 1, statement_end(self.m, bound))))
    }

    /// Where `name` gets a new document whose default swatches are all there when `at` runs.
    fn new_document(&self, name: &str, at: usize, fuel: usize) -> Option<usize> {
        let value = self.local(name, at)?;
        let since = value.1;
        let reassigned = words(self.m, name.as_bytes(), since, at).into_iter().any(|p| {
            let after = skip_ws(self.m, p + name.len());
            is_assignment(self.m, after) && !self.m[..p].trim_ascii_end().ends_with(b".")
        });
        (!reassigned && self.gives_document(value, fuel.checked_sub(1)?) && self.keeps_palette((value.0, at))).then_some(value.0)
    }

    /// Whether the expression in `span` is a new document with the default swatches.
    fn gives_document(&self, (from, to): Span, fuel: usize) -> bool {
        let text = norm(&self.m[from..to]);
        if let Some(name) = text.strip_suffix(".clone()").filter(|name| name.bytes().all(is_ident)) {
            return self.new_document(name, from, fuel).is_some();
        }
        let open = from + self.m[from..to].iter().take_while(|&&c| is_ident(c) || c == b':').count();
        if self.m.get(open) != Some(&b'(') || matching(self.m, open).is_none_or(|close| close + 1 != to) {
            return false;
        }
        let path = norm(&self.m[from..open]);
        let new = |path: &str| ["Document::new", "Document::new_with_mode"].iter().any(|new| path == *new || path.ends_with(&format!("::{new}")));
        if new(&path) {
            return true;
        }
        let Some(f) = self.function(&path).filter(|_| fuel > 0 && let_binding(self.m, path.as_bytes(), from).is_none()) else { return false };
        let returns = norm(&self.m[f.params.1 + 1..f.body.0 - 1]);
        if !returns.contains("Document") || !self.keeps_palette(f.body) {
            return false;
        }
        // The function makes the document itself, or passes on one that another function makes.
        calls_at(self.m, f.body.0, f.body.1).into_iter().any(|(at, name, method)| {
            let end = at + name.len();
            let path = at - self.m[..at].iter().rev().take_while(|&&c| is_ident(c) || c == b':').count();
            !method
                && (new(&norm(&self.m[path..end]))
                    || matching(self.m, end).is_some_and(|close| path == at && self.gives_document((at, close + 1), fuel - 1)))
        })
    }

    /// Whether the code in `span` leaves the default swatches of its documents as they are: it only
    /// adds to `.swatches` or reads it, and runs no command that deletes, renames or replaces any.
    /// The functions of the file that it calls are read too.
    fn keeps_palette(&self, span: Span) -> bool {
        let mut spans = vec![span];
        let mut next = 0;
        while let Some(&(from, to)) = spans.get(next) {
            if !self.keeps_palette_itself((from, to)) {
                return false;
            }
            for (_, name, _) in calls_at(self.m, from, to) {
                if let Some(f) = self.function(&name).filter(|f| !spans.contains(&f.body)) {
                    spans.push(f.body);
                }
            }
            next += 1;
        }
        true
    }

    /// [`keeps_palette`](Self::keeps_palette) without the functions that `span` calls.
    fn keeps_palette_itself(&self, (from, to): Span) -> bool {
        const KEEP: [&str; 11] = ["push", "extend", "insert", "iter", "len", "is_empty", "first", "last", "get", "contains", "clone"];
        /// The starts of the commands that take a default swatch away or show another document, and of
        /// the `file.new` parameters that bring another palette.
        const CHANGES: [&str; 14] = [
            "profile",
            "preset",
            "swatch.delete",
            "swatch.edit",
            "swatch.merge",
            "swatch.move",
            "swatch.newGroup",
            "swatch.library",
            "document.open",
            "file.open",
            "file.place",
            "file.newFromTemplate",
            "file.revert",
            "file.recovery",
        ];
        let m = self.m;
        let fields = words(m, b"swatches", from, to).into_iter().all(|at| {
            if m[..at].trim_ascii_end().ends_with(b".") {
                return self.method(at + "swatches".len()).is_some_and(|(method, _)| KEEP.contains(&method));
            }
            // `Document { swatches: …, ..Document::new(…) }`
            enclosing_open(m, at).is_none_or(|open| m[open] != b'{' || !m[..open].trim_ascii_end().ends_with(b"Document"))
        });
        let commands = self.literals((from, to)).into_iter().all(|(_, text)| !CHANGES.iter().any(|command| text.starts_with(command)));
        fields
            && commands
            && calls_at(m, from, to).into_iter().all(|(at, name, method)| {
                if method {
                    return !["add_document", "swatch_mut", "swatches_iter_mut", "remove_swatch", "replace_document"].contains(&name.as_str());
                }
                // A function of another file that is given the document can change its palette.
                let args = matching(m, skip_ws(m, at + name.len())).map(|close| (at + name.len(), close));
                let given = args.is_some_and(|(open, close)| norm(&m[open..close]).contains("&mut"));
                let words = ["swatch", "palette", "open_", "delete", "remove", "footer_drop"];
                self.function(&name).is_some() || !given || !words.iter().any(|word| name.contains(word))
            })
    }

    /// The names of the swatches in `span`, each with the place where its literal is written.
    fn swatch_names(&self, span: Span, fuel: usize) -> Vec<(String, usize)> {
        let m = self.m;
        let Some(fuel) = fuel.checked_sub(1) else { return vec![] };
        let (from, to) = self.trimmed(span);
        let mut out: Vec<(String, usize)> = self.name_fields((from, to)).into_iter().flat_map(|field| self.texts(field, fuel)).collect();
        // `spot("Orange", color)`, where a function of the file makes the swatch.
        for (at, name, method) in calls_at(m, from, to) {
            let Some(f) = self.function(&name).filter(|_| !method) else { continue };
            for field in self.name_fields(f.body) {
                if let Some(arg) = self.parameter(f, self.plain_name(field)).and_then(|index| self.argument(at + name.len(), index)) {
                    out.extend(self.texts(arg, fuel));
                }
            }
        }
        // `let ink = Swatch { … }; d.swatches.push(ink)`
        if out.is_empty()
            && let Some(value) = self.local(self.plain_name((from, to)), from)
        {
            out = self.swatch_names(value, fuel);
        }
        out
    }

    /// The values of the `name` fields of the `Swatch { … }` literals in `span`.
    fn name_fields(&self, (from, to): Span) -> Vec<Span> {
        let m = self.m;
        let literals = words(m, b"Swatch", from, to).into_iter().map(|at| skip_ws(m, at + "Swatch".len())).filter(|&open| m.get(open) == Some(&b'{'));
        literals
            .filter_map(|open| {
                let mut fields = split_args(m, open + 1, matching(m, open)?).into_iter().map(|field| self.trimmed(field));
                fields.find_map(|(from, to)| {
                    let label = skip_ws(m, from + "name".len());
                    match &norm(&m[from..to])[..] {
                        "name" => Some((from, to)),
                        text if text.starts_with("name:") => Some(self.trimmed((label + 1, to))),
                        _ => None,
                    }
                })
            })
            .collect()
    }

    /// The strings that the expression in `span` can be.
    fn texts(&self, span: Span, fuel: usize) -> Vec<(String, usize)> {
        let m = self.m;
        let Some(fuel) = fuel.checked_sub(1) else { return vec![] };
        let (from, to) = self.trimmed(span);
        // `"Orange".into()`, `String::from("Orange")`
        let from = if norm(&m[from..to]).starts_with("String::from(") {
            (from..to).find(|&p| m[p] == b'(').map_or(from, |p| skip_ws(m, p + 1))
        } else {
            from
        };
        if m.get(from) == Some(&b'"') {
            return self.literals((from, to)).into_iter().take(1).map(|(at, text)| (text, at)).collect();
        }
        let name = self.plain_name((from, to));
        if name.is_empty() {
            return vec![];
        }
        if let Some(value) = self.local(name, from) {
            return self.texts(value, fuel);
        }
        if let Some(bound) = inner_binding(m, name, from) {
            return self.items(name, bound).into_iter().flat_map(|item| self.texts(item, fuel)).collect();
        }
        if let Some(f) = self.functions.iter().rev().find(|f| f.body.0 <= from && from < f.body.1)
            && let Some(index) = self.parameter(f, name)
            && self.function(&f.name).is_some()
        {
            let calls =
                calls_at(m, 0, m.len()).into_iter().filter(|(at, called, method)| !method && *called == f.name && *at > f.at + "fn".len() + 1);
            let calls = calls.chain(calls_at(m, 0, f.at).into_iter().filter(|(_, called, method)| !method && *called == f.name));
            return calls.filter_map(|(at, called, _)| self.argument(at + called.len(), index)).flat_map(|arg| self.texts(arg, fuel)).collect();
        }
        // `const WARM: &str = "Orange";`
        let constant = words(m, b"const", 0, m.len()).into_iter().find(|&at| m[skip_ws(m, at + 5)..].starts_with(name.as_bytes()));
        let value = constant.filter(|&at| norm(&m[at + 5..statement_end(m, at)]).starts_with(&format!("{name}:")));
        let value = value.and_then(|at| (at..statement_end(m, at)).find(|&p| m[p] == b'=').map(|equals| (equals + 1, statement_end(m, at))));
        value.map(|value| self.texts(value, fuel)).unwrap_or_default()
    }

    /// The values that the loop or closure at `bound` gives `name`, when it goes through an array.
    fn items(&self, name: &str, bound: usize) -> Vec<Span> {
        let m = self.m;
        let (pattern, from, to) = if m[bound..].starts_with(b"for") {
            let Some(kw) = words(m, b"in", bound + 3, m.len()).into_iter().find(|&kw| enclosing_open(m, kw) == enclosing_open(m, bound)) else {
                return vec![];
            };
            let iter = skip_ws(m, kw + 2);
            let Some((open, _)) = loop_body(m, iter) else { return vec![] };
            ((bound + 3, kw), iter, open)
        } else if m[bound] == b'|' {
            // `[…].map(|name| …)`: the array is where the chain of calls before the closure starts.
            let Some(end) = closure_params_end(m, bound, m.len()) else { return vec![] };
            let Some(call) = enclosing_open(m, bound).filter(|&open| m[open] == b'(') else { return vec![] };
            let method = call - m[..call].iter().rev().take_while(|&&c| is_ident(c)).count();
            if !["map", "for_each", "flat_map"].iter().any(|each| each.as_bytes() == &m[method..call]) {
                return vec![];
            }
            let Some(dot) = m[..method].trim_ascii_end().strip_suffix(b".").map(<[u8]>::len) else { return vec![] };
            ((bound + 1, end), self.chain_start(dot), dot)
        } else {
            return vec![];
        };
        let (from, to) = self.trimmed((from, to));
        // `for (name, color) in colors`, where `colors` is an array.
        let root = from + m[from..to].iter().take_while(|&&c| is_ident(c)).count();
        let array = match m.get(from) {
            Some(b'[') => Some(from),
            _ if m[from..].starts_with(b"vec!") => Some(skip_ws(m, from + 4)),
            _ => std::str::from_utf8(&m[from..root]).ok().and_then(|root| self.local(root, from)).map(|(start, _)| start),
        };
        let Some(open) = array.filter(|&open| m.get(open) == Some(&b'[')) else { return vec![] };
        let Some(close) = matching(m, open) else { return vec![] };
        // What each call after the array does to an item: `zip` and `enumerate` put it in a pair.
        let mut path = vec![];
        let mut at = if open == from || m[from..].starts_with(b"vec!") { close + 1 } else { root };
        while skip_ws(m, at) < to {
            let Some((method, (_, end))) = self.method(at) else { return vec![] };
            match method {
                "iter" | "into_iter" | "copied" | "cloned" | "rev" => {}
                "zip" => path.push(0),
                "enumerate" => path.push(1),
                _ => return vec![],
            }
            at = end + 1;
        }
        let mut pattern = self.trimmed(pattern);
        for index in path.into_iter().rev() {
            let Some(part) = self.part(pattern, index) else { return vec![] };
            pattern = part;
        }
        split_args(m, open + 1, close).into_iter().filter_map(|item| self.matched(pattern, item, name)).collect()
    }

    /// The part of `item` that `pattern`, a name or a tuple of patterns, binds to `name`.
    fn matched(&self, pattern: Span, item: Span, name: &str) -> Option<Span> {
        let (from, to) = self.trimmed(pattern);
        if norm_words(&self.m[from..to]).trim_start_matches("mut ") == name {
            return Some(item);
        }
        let open = Some(from).filter(|&from| self.m[from] == b'(')?;
        let parts = split_args(self.m, open + 1, matching(self.m, open)?);
        let index = parts.iter().position(|&(from, to)| !words(self.m, name.as_bytes(), from, to).is_empty())?;
        self.matched(parts[index], self.part(item, index)?, name)
    }

    /// The part at `index` of the tuple in `span`.
    fn part(&self, span: Span, index: usize) -> Option<Span> {
        let (from, _) = self.trimmed(span);
        let close = matching(self.m, from).filter(|_| self.m[from] == b'(')?;
        split_args(self.m, from + 1, close).get(index).map(|&part| self.trimmed(part))
    }

    /// Where the chain of calls that ends at `end` starts (`[…].into_iter().zip(…)`).
    fn chain_start(&self, mut end: usize) -> usize {
        let m = self.m;
        loop {
            end = m[..end].trim_ascii_end().len();
            match m[..end].last() {
                Some(b')' | b']') => match enclosing_open(m, end - 1) {
                    Some(open) => end = open,
                    None => return end,
                },
                Some(&c) if is_ident(c) => {
                    let from = end - m[..end].iter().rev().take_while(|&&c| is_ident(c)).count();
                    match m[..from].trim_ascii_end().strip_suffix(b".") {
                        Some(before) => end = before.len(),
                        None => return from,
                    }
                    continue;
                }
                _ => return end,
            }
            // An array starts the chain, unless it is an index or the argument of a macro.
            if m[end] == b'[' && !m[..end].last().is_some_and(|&c| is_ident(c) || matches!(c, b'!' | b')' | b']')) {
                return end;
            }
        }
    }

    /// The name of the plain local that is all of `span`, after `&`, `*`, brackets and the calls that
    /// copy a string; an empty string for anything else.
    fn plain_name(&self, span: Span) -> &str {
        let (mut from, to) = self.trimmed(span);
        while from < to && matches!(self.m[from], b'&' | b'*' | b'(' | b' ' | b'\n') {
            from += 1;
        }
        let end = from + self.m[from..to].iter().take_while(|&&c| is_ident(c)).count();
        let rest = norm(&self.m[end..to]);
        let mut rest = rest.trim_start_matches(')');
        while let Some(after) = [".into()", ".to_string()", ".to_owned()", ".clone()", ".as_str()"].iter().find_map(|call| rest.strip_prefix(call)) {
            rest = after;
        }
        if rest.is_empty() { std::str::from_utf8(&self.m[from..end]).unwrap_or_default() } else { "" }
    }

    /// The index of the parameter `name` of `f`.
    fn parameter(&self, f: &Function, name: &str) -> Option<usize> {
        let mut params = split_args(self.m, f.params.0, f.params.1).into_iter();
        params.position(|(from, to)| {
            let param = norm_words(&self.m[from..to]);
            !name.is_empty() && param.split_once(':').is_some_and(|(label, _)| label.trim_start_matches("mut ") == name)
        })
    }

    /// The argument at `index` of the call whose name ends at `end`.
    fn argument(&self, end: usize, index: usize) -> Option<Span> {
        let open = skip_ws(self.m, end);
        let close = matching(self.m, open).filter(|_| self.m[open] == b'(')?;
        split_args(self.m, open + 1, close).get(index).copied()
    }

    /// The string literals in a span: the opening quote and the text of each.
    fn literals(&self, (from, to): Span) -> Vec<(usize, String)> {
        let mut out = vec![];
        let mut at = from;
        while let Some(open) = (at..to).find(|&p| self.m[p] == b'"') {
            let Some(close) = self.literal_end(open) else { break };
            out.push((open, unescape(&String::from_utf8_lossy(&self.file.src[open + 1..close]))));
            at = close + 1;
        }
        out
    }

    /// The closing quote of the literal that opens at `open`.
    fn literal_end(&self, open: usize) -> Option<usize> {
        (open + 1..self.m.len()).find(|&p| self.m[p] == b'"')
    }

    /// `span` without the whitespace at its ends.
    fn trimmed(&self, (from, to): Span) -> Span {
        let start = skip_ws(self.m, from).min(to);
        (start, start + self.m[start..to].trim_ascii_end().len())
    }
}

/// Whether `text` is a space and digits, as in the end of "Orange 2".
fn is_number(text: &str) -> bool {
    text.strip_prefix(' ').is_some_and(|digits| !digits.is_empty() && digits.bytes().all(|c| c.is_ascii_digit()))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::{default_names, names_in, taken_names};

    /// The line and the note of each `default-swatch` hit of `src`.
    fn hits(src: &str) -> Vec<(usize, String)> {
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        hits.into_iter().filter(|h| h.rule.id() == "default-swatch").map(|h| (h.line, h.note)).collect()
    }

    /// How many hits a test with `body` has.
    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    /// `d.swatches.push(…)` of a swatch whose `name` field is `name`.
    fn push(name: &str) -> String {
        format!("d.swatches.push(Swatch {{ name: {name}, paint: Paint::solid(ink), global: true, spot: true }});")
    }

    const DOCUMENT: &str = "let mut d = Document::new(100.0, 100.0);\n";

    #[test]
    fn the_names_come_from_the_default_palette_without_its_color_groups() {
        let names = default_names();
        for name in ["[None]", "White", "Black", "Orange", "Teal", "White, Black", "Sunset"] {
            assert!(names.contains(name), "{name} is a default swatch");
        }
        for other in ["Bright Red", "Grays", "Brights", "K=50", "#ed1c24", "Brand"] {
            assert!(!names.contains(other), "{other} is not one");
        }
        let changed =
            "fn base_swatches() -> V {\n    let s = vec![solid(\"Moss\", \"#334400\")];\n    let groups = vec![solid(\"Fern\", \"#00ff00\")];\n}\n";
        assert_eq!(names_in(changed, false).into_iter().collect::<Vec<_>>(), ["Moss"]);
        assert_eq!(names_in(changed, true).into_iter().collect::<Vec<_>>(), ["Fern", "Moss"]);
        assert!(taken_names().contains("Bright Red") && taken_names().contains("Grays") && taken_names().is_superset(names));
    }

    /// The spot ink "Orange" was never read: the link found the default process color.
    #[test]
    fn a_pushed_swatch_with_a_default_name_is_found_and_a_free_name_passes() {
        let src = format!("#[test]\nfn t() {{\n{DOCUMENT}{}\n}}\n", push("\"Orange\".into()"));
        let note = "adds a swatch named \"Orange\", which a new document already has: a link to \"Orange\" finds the default one";
        assert_eq!(hits(&src), [(4, note.to_owned())]);
        assert!(hits(&src.replace("Orange", "Brand Orange")).is_empty());
        assert!(hits(&src.replace("swatches.push(", "swatches.insert(0, ")).is_empty(), "first in the list, it is the one a link finds");
        assert!(hits(&src.replace("Document::new(100.0, 100.0)", "opened()")).is_empty(), "not known to be a new document");
        let shipped = lint_file("crates/x/src/lib.rs", &src.replace("#[test]\n", ""), &Ctx::default());
        assert!(shipped.iter().all(|h| h.rule.id() != "default-swatch"), "shipped code");
    }

    #[test]
    fn every_way_to_write_the_name_is_read() {
        let named = push("name.into()");
        for body in [
            push("String::from(\"Orange\")"),
            format!("let name = \"Orange\";\n{named}"),
            format!("const name: &str = \"Orange\";\n{named}"),
            format!("for name in [\"Brand\", \"Orange\"] {{ {named} }}"),
            format!("for (name, spot) in [(\"Brand\", true), (\"Orange\", false)] {{ {named} }}"),
            format!("let names = [\"Brand\", \"Orange\"];\nfor (i, name) in names.iter().enumerate() {{ {named} }}"),
            "let ink = Swatch { name: \"Orange\".into(), paint, global: true, spot: true };\nd.swatches.push(ink);".to_owned(),
            "d.swatches.extend([\"Brand\", \"Orange\"].map(|name| Swatch { name: name.into(), paint: p(), global: true, spot: true }));".to_owned(),
        ] {
            assert_eq!(in_test(&format!("{DOCUMENT}{body}")), 1, "{body}");
            assert_eq!(in_test(&format!("{DOCUMENT}{}", body.replace("Orange", "Rust Red"))), 0, "{body}");
        }
    }

    #[test]
    fn a_function_of_the_file_is_followed() {
        let helper = "fn spot(name: &str, color: Color) -> Swatch {\n    Swatch { name: name.into(), paint: Paint::solid(color), global: true, spot: true }\n}\n";
        let page = "fn page() -> Document {\n    let mut d = Document::new_with_mode(40.0, 20.0, ColorMode::Cmyk);\n    d.title = None;\n    d\n}\n";
        let test = "#[test]\nfn t() {\n    let mut d = page();\n    d.swatches.push(spot(\"Orange\", ink));\n}\n";
        assert_eq!(hits(&format!("{helper}{page}{test}")).iter().map(|(line, _)| *line).collect::<Vec<_>>(), [12]);
        let empty = page.replace("d.title = None;", "d.swatches.clear();");
        assert!(hits(&format!("{helper}{empty}{test}")).is_empty(), "a page without the default swatches");
    }

    #[test]
    fn a_palette_the_test_changed_before_passes() {
        let pushed = push("\"Orange\".into()");
        let removed = "d.remove_swatch(\"Orange\");";
        for change in ["d.swatches.clear();", "d.swatches.retain(|s| s.name != \"Orange\");", "d.swatches = vec![];", "d = opened();", removed] {
            assert_eq!(in_test(&format!("{DOCUMENT}{change}\n{pushed}")), 0, "{change}");
        }
        assert_eq!(in_test(&format!("{DOCUMENT}assert_eq!(d.swatches.len(), 40);\n{pushed}\nd.swatches.clear();")), 1, "read before, cleared after");
        let first = "d.swatches.insert(0, teal);";
        assert_eq!(in_test(&format!("{DOCUMENT}{first}\n{pushed}")), 1, "the default one is still there");
    }

    #[test]
    fn a_name_used_again_after_swatch_new_is_found() {
        let new = "run(&mut s, \"swatch.new\", json!({\"name\": \"Teal\", \"color\": \"#008080\"}));\n";
        let edit = "run(&mut s, \"swatch.edit\", json!({\"name\": \"Teal\", \"color\": \"#009090\"}));";
        assert_eq!(in_test(&format!("{new}{edit}")), 1);
        assert_eq!(in_test(&format!("{new}{edit}").replace("Teal", "Lagoon")), 0);
        assert_eq!(in_test(new), 0, "nothing reads the name");
        assert_eq!(in_test(&format!("{new}{edit}\nassert!(doc(&s).swatch(\"Teal 2\").is_some());")), 0, "the numbered name is under test");
        assert_eq!(in_test(&format!("run(&mut s, \"swatch.delete\", json!({{\"name\": \"Teal\"}}));\n{new}{edit}")), 0, "the name is free");
        let unnamed = new.replace("\"name\": \"Teal\", ", "\"group\": {\"name\": \"Teal\"}, ");
        assert_eq!(in_test(&format!("{unnamed}{edit}")), 0, "the name of something else");
        let layer = "assert_eq!(layer(&s).name, \"Teal\");";
        assert_eq!(in_test(&format!("{new}{layer}")), 0, "a layer of that name");
        assert_eq!(in_test(&format!("{new}// The layer has the name of a swatch.\n{layer}")), 0, "a comment is not a use");
        for other in [
            "run(&mut s, \"document.open\", json!({\"path\": path}));",
            "run(&mut s, \"file.new\", json!({\"profile\": \"Print\"}));",
            "crate::io::open::open_bytes(&mut s, \"a.svg\", bytes, None);",
            "delete(&mut s, vec![\"Teal\".into()], false);",
        ] {
            assert_eq!(in_test(&format!("{other}\n{new}{edit}")), 0, "another palette: {other}");
        }
        for refused in [
            "assert!(s.execute(\"swatch.new\", &json!({\"name\": \"Teal\", \"mode\": 5})).is_err());",
            "let error = s.execute(\"swatch.new\", &json!({\"name\": \"Teal\", \"mode\": 5})).unwrap_err();",
        ] {
            assert_eq!(in_test(&format!("{refused}\n{edit}")), 0, "no swatch was added: {refused}");
        }
        assert_eq!(in_test(&format!("{new}{edit}").replace("Teal", "Bright Red")), 1, "a name in a color group is taken too");
    }

    /// The object of the next command in a list is not the parameters of `swatch.new`.
    #[test]
    fn the_parameters_are_inside_the_brackets_of_the_command() {
        let steps = "for (id, p) in [(\"swatch.new\", params), (\"swatch.edit\", json!({\"name\": \"Red\"}))] { run(&mut s, id, p); }\n";
        assert_eq!(in_test(&format!("{steps}assert!(doc(&s).swatch(\"Red\").is_some());")), 0);
        let batch = "let name = \"Teal\";\nrun(&mut s, \"command.batch\", json!({\"commands\": [{\"command\": \"swatch.new\", \"params\": {\"name\": name}}]}));\n";
        assert_eq!(in_test(&format!("{batch}assert!(doc(&s).swatch(name).is_some());")), 1);
    }

    #[test]
    fn a_session_whose_maker_clears_the_palette_passes() {
        let test = "#[test]\nfn t() {\n    let mut s = page();\n    run(&mut s, \"swatch.new\", json!({\"name\": \"Teal\"}));\n    assert!(doc(&s).swatch(\"Teal\").is_some());\n}\n";
        let page = "fn page() -> Session {\n    let mut s = Session::new();\n    prepare(&mut s);\n    s\n}\n";
        let prepare = |body: &str| format!("fn prepare(s: &mut Session) {{ {body} }}\n");
        assert_eq!(hits(&format!("{test}{page}{}", prepare("s.execute(\"file.new\", &json!({})).unwrap();"))).len(), 1);
        assert!(hits(&format!("{test}{page}{}", prepare("s.doc_mut().unwrap().swatches.clear();"))).is_empty());
        let method = page.replace("prepare(&mut s);", "s.prepare();");
        assert!(hits(&format!("{test}{method}{}", prepare("s.doc_mut().unwrap().swatches.clear();"))).is_empty());
        // The function that makes the document runs the test's closure on it.
        let made =
            "fn page(edit: impl FnOnce(&mut Document)) -> Document {\n    let mut d = Document::new(100.0, 100.0);\n    edit(&mut d);\n    d\n}\n";
        let edited =
            |edit: &str| hits(&format!("{made}#[test]\nfn t() {{\n    let mut d = page(|d| {edit});\n    {}\n}}\n", push("\"Orange\".into()"))).len();
        assert_eq!((edited("d.title = None"), edited("d.swatches.clear()")), (1, 0));
    }

    #[test]
    fn a_local_that_names_the_new_swatch_is_followed() {
        let new = "run(&mut s, \"swatch.new\", json!({\"name\": name, \"color\": \"#008080\"}));\n";
        let read = "assert!(doc(&s).swatch(name).is_some());";
        assert_eq!(in_test(&format!("let name = \"Teal\";\n{new}{read}")), 1);
        assert_eq!(in_test(&format!("let name = \"Lagoon\";\n{new}{read}")), 0);
        assert_eq!(in_test(&format!("for name in [\"Lagoon\", \"Teal\"] {{\n{new}{read}\n}}")), 1);
        assert_eq!(in_test(&format!("let name = \"Teal\";\n{new}")), 0, "nothing reads the name");
        assert_eq!(in_test(&format!("for name in [\"Teal\"] {{\n{new}}}\nlet name = \"Other\";\n{read}")), 0, "another local of that name");
        for other in [
            "assert!(doc(&s).swatches.iter().any(|w| w.name.is_empty()));",
            "let other = Swatch { name: other, paint };",
            "let name = \"Lagoon\";\nassert!(doc(&s).swatch(name).is_none());",
            "assert!(swatches.iter().all(|name| doc(&s).swatch(name).is_some()));",
        ] {
            assert_eq!(in_test(&format!("let name = \"Teal\";\n{new}{other}")), 0, "{other}");
        }
    }

    /// A change of the line that makes the document, adds the swatch or reads it is enough.
    #[test]
    fn a_changed_line_that_leads_to_the_swatch_reports_it() {
        let src = "#[test]\nfn t() {\n    let name = \"Teal\";\n    let x = 1;\n    s.execute(\"swatch.new\", &json!({\"name\": name}));\n    let y = 2;\n    assert!(d.swatch(name).is_some());\n}\n";
        let hits = lint_file("crates/x/src/tests.rs", src, &Ctx::default());
        let hit = hits.iter().find(|h| h.rule.id() == "default-swatch").unwrap();
        let reported: Vec<usize> = (1..=8).filter(|&line| touches(hit, Some(&[line].into()))).collect();
        assert_eq!((hit.line, reported), (3, vec![3, 5, 7]));
    }

    #[test]
    fn a_reason_allows_the_swatch_and_a_bare_hit_fails_the_run() {
        let src = format!("#[test]\nfn t() {{\n{DOCUMENT}{}\n}}\n", push("\"Orange\".into()"));
        let found = lint_file("crates/x/src/tests.rs", &src, &Ctx::default());
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("[default-swatch] `t`") && failed.contains("crates/color/src/swatch.rs"), "{failed}");
        let allowed = src.replace("d.swatches.push", "// test-lint: allow default-swatch the later swatch is under test\nd.swatches.push");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
