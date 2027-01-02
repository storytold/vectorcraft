//! The `skipped-brush-art` rule: code that goes through the art of a document and leaves out the art of its brushes.
//!
//! The layers, symbols, patterns and graph designs of a document hold art, and so do its brushes. The brushes are
//! stored as JSON, so the lists of the document do not show their art. A command that changes a name in the four lists
//! alone keeps the old name in the brushes, and a check of the four lists misses what only a brush holds.
//! `StoredArt` of `vectorcraft_brush` reads and changes the art of the brushes.
//!
//! The rule reads the code that ships under `crates/`, except the document crate, which has no brushes, and the brush
//! crate. It reports a function that reads the fields `layers`, `symbols`, `patterns` and `graph_designs` of one value,
//! or takes them out of a document with `let Document { … } = …`. A function that names a brush, `StoredArt` or
//! `mounted_art` in its signature or its body is not reported.
//!
//! The rule does not follow a call, so it does not find a function that gets the lists from another one, as
//! `Document::art_roots` gives them. It also does not know which art the function looks for: brushes can hold all of it.

use std::collections::BTreeSet;

use super::flow::{Span, callables, path_start, receiver};
use super::loops::shipped;
use super::{File, Hit, Rule, contains, matching, name_at, skip_ws, split_args, words};

/// The fields of a document that hold art.
const LISTS: [&str; 4] = ["layers", "symbols", "patterns", "graph_designs"];

/// A hit for each function of `file` that goes through the art of a document and leaves out that of its brushes, on the
/// line of its `fn`. Files outside `crates/`, the document crate, the brush crate and tests have none.
pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    let own = ["crates/doc/", "crates/brush/"].iter().any(|dir| file.path.starts_with(dir));
    if own || !file.path.starts_with("crates/") || !LISTS.iter().all(|list| contains(&file.m, list.as_bytes())) {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let functions = callables(m).into_iter().filter(|c| c.scope.is_none());
    let skipping = functions.filter(|c| goes_through_art(m, c.body) && !names_brushes(&m[c.span.0..c.span.1]));
    let note = || "goes through the layers, symbols, patterns and graph designs and leaves out the art of the brushes".to_owned();
    skipping.map(|c| file.hit(c.span.0, Rule::SkippedBrushArt, "", note())).collect()
}

/// Whether the code in `span` reads each of [`LISTS`] of one value, or takes them all out of a document.
fn goes_through_art(m: &[u8], span: Span) -> bool {
    let [first, rest @ ..] = LISTS.map(|list| owners(m, list, span));
    first.iter().any(|owner| rest.iter().all(|others| others.contains(owner))) || takes_apart(m, span)
}

/// Collects the receivers of the field `list` in `span`, ignoring whitespace around their dots.
fn owners<'a>(m: &'a [u8], list: &str, (from, to): Span) -> BTreeSet<Vec<&'a [u8]>> {
    let fields = words(m, list.as_bytes(), from, to).into_iter().filter(|&at| m[..at].trim_ascii_end().ends_with(b"."));
    fields.map(|at| receiver(m, at)).map(|(from, to)| m[from..to].split(|&b| b == b'.').map(<[u8]>::trim_ascii).collect()).collect()
}

/// Whether the code in `span` has a `let Document { … }`, with or without a path before the name or a type after the
/// pattern, that binds all of [`LISTS`].
fn takes_apart(m: &[u8], (from, to): Span) -> bool {
    words(m, b"Document", from, to).into_iter().any(|at| {
        let open = skip_ws(m, at + b"Document".len());
        let Some(close) = matching(m, open).filter(|_| m[open] == b'{') else { return false };
        let binds = m[..path_start(m, at)].trim_ascii_end().ends_with(b"let");
        if !binds {
            return false;
        }
        let fields: BTreeSet<_> = split_args(m, open + 1, close)
            .into_iter()
            .map(|(from, _)| {
                let (mut start, mut end) = name_at(m, from);
                while matches!(&m[start..end], b"ref" | b"mut") {
                    (start, end) = name_at(m, end);
                }
                &m[start..end]
            })
            .collect();
        LISTS.iter().all(|list| fields.contains(list.as_bytes()))
    })
}

/// Whether a name in `code` says that it is about brushes, or about the art of them that is mounted on a document.
fn names_brushes(code: &[u8]) -> bool {
    let brush = code.windows(b"brush".len()).any(|part| part.eq_ignore_ascii_case(b"brush"));
    brush || contains(code, b"StoredArt") || contains(code, b"mounted_art")
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/engine/src/cmd/paint.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "skipped-brush-art").collect()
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

    const WALK: &str = "/// Every root.\nfn roots(d: &Document) -> Vec<&Arc<Node>> {\n    let trees = d.layers.iter().chain(d.symbols.iter().map(|s| &s.art));\n    let trees = trees.chain(d.graph_designs.iter().map(|g| &g.art));\n    trees.chain(d.patterns.iter().flat_map(|p| &p.art)).collect()\n}\n";

    #[test]
    fn a_walk_over_the_four_lists_of_a_document_is_reported() {
        assert_eq!(lines_in(FILE, WALK), [2]);
        // A document that is a field, and a chain over several lines.
        let field = with(WALK, "d.", "self.doc.");
        assert_eq!(lines_in(FILE, &field), [2]);
        let wrapped_field = with(&field, "self.doc.layers", "self\n        .doc.layers");
        assert_eq!(lines_in(FILE, &wrapped_field), [2]);
        let lines = with(WALK, "d.layers.iter()", "d\n        .layers\n        .iter()");
        assert_eq!(lines_in(FILE, &lines), [2]);
        let bound = "fn keep(d: &mut Document) {\n    let Document { layers, symbols, graph_designs, patterns, .. } = d;\n    visit(layers, symbols, graph_designs, patterns);\n}\n";
        assert_eq!(lines_in(FILE, bound), [1]);
        assert_eq!(lines_in(FILE, &with(bound, "let Document", "let vectorcraft_doc::Document")), [1]);
        assert_eq!(lines_in(FILE, &with(bound, "} = d;", "}: &mut Document = d;")), [1]);
    }

    #[test]
    fn a_document_pattern_counts_field_keys() {
        let binds = |fields| format!("fn keep(d: &Document) {{ let Document {{ {fields}, .. }} = d; }}");
        assert_eq!(hits_in(FILE, &binds("layers: symbols, patterns: graph_designs")), []);
        assert_eq!(hits_in(FILE, &binds("layers: (symbols, patterns), graph_designs")), []);
        assert_eq!(lines_in(FILE, &binds("layers: a, symbols: b, graph_designs: c, patterns: e")), [1]);
        assert_eq!(lines_in(FILE, &binds("ref mut layers, symbols: b, graph_designs: c, patterns: e")), [1]);
    }

    #[test]
    fn a_function_that_names_the_brushes_is_not_reported() {
        for reads in [
            "    StoredArt::read_all(d).edit(d, visit);\n",
            "    let more = vectorcraft_brush::library(d);\n",
            "    let more = BrushLookup::default();\n",
            "    let more = d.mounted_art.iter();\n",
        ] {
            let src = with(WALK, "    let trees = d.layers", &format!("{reads}    let trees = d.layers"));
            assert_eq!(hits_in(FILE, &src), [], "{reads}");
        }
        assert_eq!(hits_in(FILE, &with(WALK, "(d: &Document)", "(d: &Document, brushes: &[Brush])")), []);
        // A comment and a string say nothing about the code.
        let comment = with(WALK, "    let trees = d.layers", "    // No brush art.\n    log(\"brush\");\n    let trees = d.layers");
        assert_eq!(lines_in(FILE, &comment), [2]);
    }

    #[test]
    fn other_lists_are_not_the_art_of_a_document() {
        // Three of the lists, and lists of two documents.
        assert_eq!(hits_in(FILE, &with(WALK, "d.graph_designs", "d.swatches")), []);
        assert_eq!(hits_in(FILE, &with(WALK, "d.layers", "written.layers")), []);
        // Names that are no fields, and a document that is made.
        assert_eq!(hits_in(FILE, &with(WALK, "d.", "")), []);
        let made = "fn empty() -> Document {\n    Document { layers, symbols, graph_designs, patterns, ..base() }\n}\n";
        assert_eq!(hits_in(FILE, made), []);
    }

    #[test]
    fn other_code_is_not_read() {
        for path in ["crates/doc/src/document_ext.rs", "crates/brush/src/stored_art.rs", "crates/engine/src/tests.rs", "xtask/src/main.rs"] {
            assert_eq!(hits_in(path, WALK), [], "{path}");
        }
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{WALK}}}\n")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, WALK);
        assert!(touches(&found[0], Some(&[2].into())) && !touches(&found[0], Some(&[3].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("skipped-brush-art") && failed.contains("StoredArt::edit"), "{failed}");
        let allowed = with(WALK, "fn roots", "// test-lint: allow skipped-brush-art the type in brushes has no bounds\nfn roots");
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
