//! The `art-walk` rule: a walk over all the art of a document starts from `Document::art_roots`.
//!
//! A document keeps art in its layers, symbols, graph designs and patterns, and, while a pattern is edited, in the
//! pattern as it was before, which Cancel puts back and a save writes. A chain of iterators that lists them by hand
//! easily leaves the last one out. `art_roots` and `art_roots_mut` give all of them.
//!
//! In code that ships, the rule reports a chain of methods that starts at the `layers` of a document and takes its
//! `symbols` and its `graph_designs` in `chain(…)`. An argument can be a local that a `let` gives the art.
//!
//! It does not see loops of their own over each list, a chain whose start is a local, or a list that a function gives.

use super::flow::{Callable, Source, Span, callables, holder, locals, source};
use super::loops::shipped;
use super::{File, Hit, Rule, angle_end, contains, is_ident, matching, name_at, skip_ws, split_args, statement_start, words};

/// The file and the functions that list the art for everyone.
const LISTS: (&str, [&str; 2]) = ("crates/doc/src/document_ext.rs", ["art_roots", "art_roots_mut"]);

const LAYERS: &str = "layers";

/// The other lists of a document that a hit takes.
const OTHERS: [&str; 2] = ["symbols", "graph_designs"];

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let has_all = OTHERS.iter().chain([&LAYERS]).all(|list| contains(&file.m, list.as_bytes()));
    if !file.path.starts_with("crates/") || !has_all {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let all = callables(&m);
    let lists_it = |at: usize| file.path == LISTS.0 && holder(&all, at).is_some_and(|own| LISTS.1.contains(&all[own].name.as_str()));
    let hit = |at: usize| {
        let layers = (at, at + LAYERS.len());
        if lists_it(at) || !holds(&m, &all, layers, LAYERS) {
            return None;
        }
        let chained = chained(&m, unwrapped(&m, layers));
        let takes = |list: &&str| chained.iter().find(|&&arg| holds(&m, &all, arg, list)).map(|arg| arg.0);
        let taken: Vec<usize> = OTHERS.iter().filter_map(takes).collect();
        if taken.len() < OTHERS.len() {
            return None;
        }
        let note = "the chain lists the art of the document by itself and can leave a part of it out".to_owned();
        let mut hit = file.hit(at, Rule::ArtWalk, "", note);
        // An allow comment goes above the statement.
        hit.first = file.lines.of(skip_ws(&m, statement_start(&m, 0, at)));
        hit.gates.extend(taken.into_iter().map(|at| file.lines.of(at)));
        Some(hit)
    };
    words(&m, LAYERS.as_bytes(), 0, m.len()).into_iter().filter_map(hit).collect()
}

/// Whether the expression takes the art of `list`: it names it, or a local that a `let` gives a value that names it.
/// A local called `list` counts by its value.
fn holds(m: &[u8], all: &[Callable], (from, to): Span, list: &str) -> bool {
    let named = |(from, to): Span| !words(m, list.as_bytes(), from, to).is_empty();
    let locals = locals(m, (from, to));
    let by_value = |&(at, ref name): &(usize, String)| match source(m, all, name, at) {
        Some(Source::Let(value)) => named(value),
        _ => name == list,
    };
    let field = |at: &usize| !locals.iter().any(|(local, _)| local == at);
    words(m, list.as_bytes(), from, to).iter().any(field) || locals.iter().any(by_value)
}

/// The end of the name in `name` with the field access before it, after the parentheses of `(&doc.layers)`.
fn unwrapped(m: &[u8], (from, to): Span) -> usize {
    let close = skip_ws(m, to);
    if m.get(close) != Some(&b')') {
        return to;
    }
    let path = m[..from].iter().rposition(|&c| !is_ident(c) && c != b'.').map_or(0, |at| at + 1);
    let head = m[..path].trim_ascii_end();
    let borrowed = head.strip_suffix(b"mut").unwrap_or(head).trim_ascii_end();
    let open = borrowed.strip_suffix(b"&").unwrap_or(borrowed).trim_ascii_end().strip_suffix(b"(");
    // `count(&doc.layers)` is the value of a function.
    if open.is_some_and(|before| !before.last().is_some_and(|&c| is_ident(c))) { close + 1 } else { to }
}

/// The arguments of each `chain(…)` in the calls of methods from `at` on.
fn chained(m: &[u8], mut at: usize) -> Vec<Span> {
    let mut found = vec![];
    loop {
        at = skip_ws(m, at);
        if m.get(at) != Some(&b'.') {
            return found;
        }
        let (from, to) = name_at(m, at + 1);
        let mut open = skip_ws(m, to);
        if m[open..].starts_with(b"::<") {
            open = skip_ws(m, angle_end(m, open + 2));
        }
        let Some(close) = matching(m, open).filter(|_| m[open] == b'(') else { return found };
        if &m[from..to] == b"chain" {
            found.extend(split_args(m, open + 1, close));
        }
        at = close + 1;
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/engine/src/cmd/walk.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "art-walk").collect()
    }

    /// The number of hits in a function with `body`.
    fn in_function(body: &str) -> usize {
        hits_in(FILE, &format!("fn walk(d: &mut Document, see: &mut dyn FnMut(&Node)) {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_chain_over_the_lists_of_a_document_is_reported() {
        let symbols = "d.symbols.iter().map(|s| &s.art)";
        let designs = "d.graph_designs.iter().map(|g| &g.art)";
        for body in [
            format!("    d.layers.iter().chain({symbols}).chain({designs}).for_each(|n| see(n));"),
            format!("    d.layers.iter().map(|l| &**l).chain({designs}).chain({symbols}).for_each(see);"),
            format!("    (&d.layers).into_iter().chain({symbols}.chain({designs})).for_each(|n| see(n));"),
            "    for n in d.layers.iter_mut().chain(d.symbols.iter_mut().map(|s| &mut s.art)).chain(d.graph_designs.iter_mut().map(|g| &mut g.art)) {\n        fix(n);\n    }".to_owned(),
            // Through locals, and with the lists taken out of the document first.
            format!("    let marks = {symbols};\n    let bars = {designs};\n    d.layers.iter().chain(marks).chain(bars.rev()).for_each(|n| see(n));"),
            format!("    let symbols = {symbols};\n    d.layers.iter().chain(symbols).chain({designs}).for_each(|n| see(n));"),
            "    let Document { layers, symbols, graph_designs, .. } = d;\n    layers.iter().chain(symbols.iter().map(|s| &s.art)).chain(graph_designs.iter().map(|g| &g.art)).for_each(|n| see(n));".to_owned(),
            format!("    let layers = &d.layers;\n    layers.iter().chain::<Arts<'_>>({symbols}).chain({designs}).for_each(|n| see(n));"),
        ] {
            assert_eq!(in_function(&body), 1, "{body}");
        }
    }

    #[test]
    fn a_walk_over_a_part_of_the_art_is_not_reported() {
        let symbols = "d.symbols.iter().map(|s| &s.art)";
        let designs = "d.graph_designs.iter().map(|g| &g.art)";
        for body in [
            "    d.art_roots().for_each(|n| see(n));".to_owned(),
            format!("    d.layers.iter().chain({symbols}).for_each(|n| see(n));"),
            format!("    {symbols}.chain({designs}).for_each(|n| see(n));"),
            // The arguments of another method, and another chain.
            format!("    d.layers.iter().zip({symbols}).chain({designs}).for_each(see);"),
            format!("    d.layers.iter().for_each(|n| see(n));\n    {symbols}.chain({designs}).for_each(|n| see(n));"),
            format!("    count(&d.layers).chain({symbols}).chain({designs}).sum()"),
            // Locals with the names of the lists that hold something else.
            format!("    let symbols = names();\n    d.layers.iter().chain(symbols).chain({designs}).for_each(|n| see(n));"),
            format!("    let layers = shown();\n    layers.iter().chain({symbols}).chain({designs}).for_each(|n| see(n));"),
            // Text and comments.
            "    log(\"d.layers.iter().chain(d.symbols).chain(d.graph_designs)\", r#\"d.layers.iter().chain(d.symbols).chain(d.graph_designs)\"#);"
                .to_owned(),
            "    // d.layers.iter().chain(d.symbols).chain(d.graph_designs)".to_owned(),
        ] {
            assert_eq!(in_function(&body), 0, "{body}");
        }
    }

    #[test]
    fn a_local_of_another_function_hides_no_list() {
        let src = "fn names(d: &Document) {\n    let symbols = list();\n    show(symbols);\n}\n\
                   impl Page {\n    fn walk(&self) {\n        self.layers.iter().chain(self.symbols.iter().map(|s| &s.art)).chain(Self::graph_designs(self)).for_each(see);\n    }\n}\n";
        assert_eq!(hits_in(FILE, src).iter().map(|hit| hit.line).collect::<Vec<_>>(), [7]);
    }

    #[test]
    fn the_functions_that_list_the_art_and_tests_are_left_out() {
        let chain = "self.layers\n            .iter()\n            .chain(self.symbols.iter().map(|s| &s.art))\n            .chain(self.graph_designs.iter().map(|g| &g.art))";
        let src = format!(
            "impl Document {{\n    pub fn art_roots(&self) -> Arts<'_> {{\n        {chain}\n    }}\n    fn others(&self) -> Arts<'_> {{\n        {chain}\n    }}\n}}\n"
        );
        assert_eq!(hits_in("crates/doc/src/document_ext.rs", &src).iter().map(|hit| hit.line).collect::<Vec<_>>(), [9]);
        assert_eq!(hits_in(FILE, &src).len(), 2);
        assert_eq!(hits_in("crates/engine/src/cmd/tests.rs", &src).len(), 0);
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")).len(), 0);
    }

    #[test]
    fn a_comment_above_the_statement_allows_the_chain() {
        let src = |comment: &str| {
            format!(
                "fn walk(d: &Document) {{\n{comment}    let roots = d\n        .layers\n        .iter()\n        .chain(d.symbols.iter().map(|s| &s.art))\n        .chain(d.graph_designs.iter().map(|g| &g.art));\n    roots.for_each(see);\n}}\n"
            )
        };
        let found = hits_in(FILE, &src(""));
        assert_eq!(found.iter().map(|hit| (hit.first, hit.line)).collect::<Vec<_>>(), [(2, 3)]);
        // A change of a line of the chain is a change of the hit.
        for line in [2, 3, 5, 6] {
            assert!(touches(&found[0], Some(&[line].into())), "line {line}");
        }
        assert!(!touches(&found[0], Some(&[7].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("art-walk") && failed.contains("art_roots_mut"), "{failed}");
        assert_eq!(hits_in(FILE, &src("    // test-lint: allow art-walk The tile has a place of its own.\n")).len(), 0);
    }
}
