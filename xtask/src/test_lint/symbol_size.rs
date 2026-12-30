//! The `lost-symbol-size` rule: a copy of a document whose symbols get other art, where the type
//! does not keep the sizes of the symbols in its lines.
//!
//! The box of a symbol's art gives the inline graphics of that symbol their size, and that size places
//! the characters after them. When a copy of a document for output or for a measure gets art
//! with another box, its type is laid out again, unless `Document::keep_inline_sizes_of` gives the copy
//! the sizes that the document has.
//!
//! In code that ships, the rule reports an assignment to the `art` of a symbol of a local copy, unless the
//! function also calls `keep_inline_sizes_of` on that copy. The copy is a local whose `let` has a
//! `clone`, or a `Cow` of the document. The symbol is `copy.symbols[i]`, or a name that a `for` or a `let`
//! takes from `copy.symbols`. The rule does not follow a document that comes as a parameter, art that is
//! changed through a reference to it, or a new list of symbols.

use super::flow::{Span, callables, plain_let, receiver};
use super::loops::{loops, shipped};
use super::{
    File, Hit, Rule, contains, is_assignment, let_binding, let_body, let_pattern_end, name_byte, norm, pattern_names, skip_ws, statement_end, words,
};

pub(super) fn hits(file: &File, module_cfgs: &[String]) -> Vec<Hit> {
    if !file.path.starts_with("crates/") || !contains(&file.m, b"symbols") || words(&file.m, b"art", 0, file.m.len()).is_empty() {
        return vec![];
    }
    let Some(m) = shipped(file, module_cfgs) else { return vec![] };
    let m = m.as_slice();
    let mut functions = callables(m);
    // A named closure has a scope, and it belongs to the function around it.
    functions.retain(|c| c.scope.is_none());
    let mut hits = vec![];
    for at in words(m, b"art", 0, m.len()) {
        if !m[..at].trim_ascii_end().ends_with(b".") || !is_assignment(m, skip_ws(m, at + "art".len())) {
            continue;
        }
        let owner = |at: usize| functions.iter().filter(|c| c.body.0 < at && at < c.body.1).max_by_key(|c| c.body.0);
        let Some(own) = owner(at) else { continue };
        let symbol = receiver(m, at);
        // `copy.symbols[i]`, else the name of a symbol.
        let document = document_of(m, symbol).or_else(|| document_of(m, source_of(m, own.body, symbol, at)?));
        let Some(document) = document else { continue };
        let Some(binding) = copy_binding(m, own.body, &document, at) else { continue };
        // Not in a function inside this one, whose names are its own.
        let mut calls = words(m, b"keep_inline_sizes_of", own.body.0, own.body.1).into_iter();
        if calls.any(|call| {
            owner(call).is_some_and(|c| c.body == own.body)
                && receiver_name(m, call).is_some_and(|d| d == document && local_let(m, own.body, &d, call) == Some(binding))
        }) {
            continue;
        }
        let note = format!("a symbol of the copy `{document}` gets other art, and type that shows the symbol takes its size from it");
        hits.push(file.hit(at, Rule::LostSymbolSize, "", note));
    }
    hits
}

/// The local whose `symbols` the code of the span reads: `copy` in `copy.to_mut().symbols.iter_mut()`.
fn document_of(m: &[u8], (from, to): Span) -> Option<String> {
    words(m, b"symbols", from, to).into_iter().find_map(|at| receiver_name(m, at))
}

/// The local that the field or the method at `at` is read from, also through `to_mut()` of a `Cow`.
fn receiver_name(m: &[u8], at: usize) -> Option<String> {
    let (start, end) = receiver(m, at);
    let holder = norm(&m[start..end]);
    let name = holder.strip_suffix(".to_mut()").unwrap_or(&holder);
    (!name.is_empty() && name.bytes().all(name_byte)).then(|| name.to_owned())
}

/// What the last in-scope `for` or `let` takes the name of the span from.
fn source_of(m: &[u8], body: Span, (from, to): Span, at: usize) -> Option<Span> {
    let name = norm(&m[from..to]);
    if name.is_empty() || !name.bytes().all(name_byte) {
        return None;
    }
    let binds = |from: usize, to: usize| pattern_names(&String::from_utf8_lossy(&m[from..to])).any(|n| n == name);
    let list = loops(&m[..body.1])
        .into_iter()
        .filter(|l| body.0 < l.start && l.open < at && at < l.close)
        .filter_map(|l| {
            let over = l.over(m)?;
            binds(l.start + "for".len(), over - "in".len()).then_some((over, l.open))
        })
        .max_by_key(|s| s.0);
    if let Some(start) = local_let(m, body, &name, at).filter(|&start| list.is_none_or(|(over, _)| over < start)) {
        let equals = let_pattern_end(m, start + "let".len());
        return (m.get(equals) == Some(&b'=')).then(|| (equals + 1, let_value_end(m, start, equals, at)));
    }
    list
}

/// Where the last `let` in the function that binds `name` at `at` starts.
fn local_let(m: &[u8], (open, close): Span, name: &str, at: usize) -> Option<usize> {
    let_binding(&m[open + 1..close], name.as_bytes(), at - open - 1).map(|start| open + 1 + start)
}

/// Where the initializer ends, at the body of a conditional binding or at the end of the statement.
fn let_value_end(m: &[u8], start: usize, equals: usize, at: usize) -> usize {
    let_body(m, start + "let".len()).filter(|&(_, open, close)| open < at && at < close).map_or_else(|| statement_end(m, equals), |(_, open, _)| open)
}

/// Where the last in-scope `let` of `name` starts if it makes a copy of a document.
fn copy_binding(m: &[u8], body: Span, name: &str, at: usize) -> Option<usize> {
    let start = local_let(m, body, name, at)?;
    let (local, (from, _)) = plain_let(m, start)?;
    let value = &m[from..let_value_end(m, start, from, at)];
    (local == name && [&b".clone()"[..], b"::clone(", b"Cow::Borrowed("].iter().any(|copy| contains(value, copy))).then_some(start)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::Hit;

    const FILE: &str = "crates/engine/src/cmd/fileio/copy.rs";

    fn hits_in(path: &str, src: &str) -> Vec<Hit> {
        lint_file(path, src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "lost-symbol-size").collect()
    }

    fn lines(src: &str) -> Vec<usize> {
        hits_in(FILE, src).iter().map(|h| h.line).collect()
    }

    const COPY: &str = "fn copy(doc: &Document, arts: Vec<Arc<Node>>) -> Document {\n    let mut d = doc.clone();\n    for (s, art) in d.symbols.iter_mut().zip(arts) {\n        s.art = art;\n    }\n    d\n}\n";

    #[test]
    fn a_copy_with_other_symbol_art_is_reported() {
        assert_eq!(lines(COPY), [4]);
        for value in ["Document::clone(&doc)", "Box::new(doc.clone())", "copy.get_or_insert_with(|| doc.clone())"] {
            assert_eq!(lines(&COPY.replace("doc.clone()", value)), [4], "{value}");
        }
        for list in ["&mut d.symbols", "d.symbols.iter_mut().filter(|s| s.dynamic)"] {
            let src = COPY.replace("(s, art) in d.symbols.iter_mut().zip(arts)", &format!("s in {list}"));
            assert_ne!(src, COPY);
            assert_eq!(lines(&src), [4], "{list}");
        }
        let borrowed = "fn copy(doc: &Document) -> Cow<'_, Document> {\n    let mut d = Cow::Borrowed(doc);\n    for s in &mut d.to_mut().symbols {\n        s.art = shown(&s.art);\n    }\n    d\n}\n";
        assert_eq!(lines(borrowed), [4]);
    }

    #[test]
    fn a_symbol_taken_by_its_place_is_reported() {
        let indexed = "fn copy(doc: &Document, i: usize) -> Document {\n    let mut d = doc.clone();\n    d.symbols[i].art = other();\n    d\n}\n";
        assert_eq!(lines(indexed), [3]);
        let taken = "fn copy(doc: &Document, i: usize) -> Document {\n    let mut d = doc.clone();\n    if let Some(s) = d.symbols.get_mut(i) {\n        s.art = other();\n    }\n    d\n}\n";
        assert_eq!(lines(taken), [4]);
    }

    #[test]
    fn a_shadow_in_a_nested_block_leaves_the_loop_binding_in_scope_afterward() {
        for block in [
            "{ let mut s = other_symbol(); s.art = other(); }",
            "if let Some(mut s) = other_symbol() { s.art = other(); }",
            "while let Some(mut s) = other_symbol() { s.art = other(); }",
        ] {
            let src = COPY.replace("        s.art", &format!("        {block}\n        s.art"));
            assert_eq!(lines(&src), [5], "{block}");
        }
        let src = COPY.replace("    for", "    { let d = other_document(); use_document(d); }\n    for");
        assert_eq!(lines(&src), [5]);
    }

    #[test]
    fn a_copy_that_keeps_the_sizes_passes() {
        let kept = COPY.replace("doc.clone();\n", "doc.clone();\n    d.keep_inline_sizes_of(doc);\n");
        assert_ne!(kept, COPY);
        assert_eq!(hits_in(FILE, &kept), []);
        let kept_after_write = COPY.replace("    d\n", "    d.keep_inline_sizes_of(doc);\n    d\n");
        assert_eq!(hits_in(FILE, &kept_after_write), []);
        // Another copy in the function keeps the sizes.
        let other = COPY.replace("doc.clone();\n", "doc.clone();\n    let mut e = doc.clone();\n    e.keep_inline_sizes_of(doc);\n");
        assert_ne!(other, COPY);
        assert_eq!(lines(&other), [6]);
        let inner = "doc.clone();\n    fn kept(d: &mut Document, s: &Document) { d.keep_inline_sizes_of(s); }\n";
        assert_eq!(lines(&COPY.replace("doc.clone();\n", inner)), [5]);
        // Another function keeps the sizes of its own copy.
        assert_eq!(lines(&format!("fn kept(d: &mut Document, doc: &Document) {{\n    d.keep_inline_sizes_of(doc);\n}}\n{COPY}")), [7]);
    }

    #[test]
    fn a_call_on_a_shadowed_copy_does_not_exempt_another_copy() {
        let kept_first = COPY.replace("    for", "    d.keep_inline_sizes_of(doc);\n    let mut d = doc.clone();\n    for");
        assert_eq!(lines(&kept_first), [6]);
        let kept_second = COPY.replace("    d\n", "    let mut d = doc.clone();\n    d.keep_inline_sizes_of(doc);\n    d\n");
        assert_eq!(lines(&kept_second), [4]);
    }

    #[test]
    fn other_art_is_not_reported() {
        for (from, to) in [("d.symbols", "d.patterns"), ("doc.clone()", "Document::new(1.0, 1.0)"), ("s.art = art", "drop(s.art == art)")] {
            let src = COPY.replace(from, to);
            assert_ne!(src, COPY);
            assert_eq!(hits_in(FILE, &src), [], "{to}");
        }
        // The document of the caller, which an edit changes.
        let edit = "fn edit(d: &mut Document) {\n    let was = d.clone();\n    for s in &mut d.symbols {\n        s.art = other(&was);\n    }\n}\n";
        assert_eq!(hits_in(FILE, edit), []);
        assert_eq!(hits_in("crates/engine/src/tests.rs", COPY), []);
        assert_eq!(hits_in(FILE, &format!("#[cfg(test)]\nmod tests {{\n{COPY}}}\n")), []);
    }

    #[test]
    fn the_hit_takes_a_reason() {
        let found = hits_in(FILE, COPY);
        assert!(touches(&found[0], Some(&[4].into())) && !touches(&found[0], Some(&[5].into())));
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("lost-symbol-size") && failed.contains("keep_inline_sizes_of"), "{failed}");
        let allowed = COPY.replace("        s.art", "        // test-lint: allow lost-symbol-size the marks leave the box as it is\n        s.art");
        assert_ne!(allowed, COPY);
        assert_eq!(hits_in(FILE, &allowed), []);
    }
}
