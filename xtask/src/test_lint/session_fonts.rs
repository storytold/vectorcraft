//! The `session-fonts` rule: a test about composite fonts that lays out type of two sessions in the
//! composite fonts of the process.
//!
//! `vectorcraft_text::layout(FontDb::global(), text)` draws type in the composite fonts that the font
//! database holds, which are those of the session that was in front last. In a test with two sessions
//! the type of one of them can take its glyphs from the fonts of the other, depending on the order.
//! Hold `FontDb::global().lend_document_composite_fonts(&doc.composite_fonts)` while the type of a
//! document is laid out.
//!
//! The rule reads a test that names composite fonts. It follows the arguments of each layout back to
//! a session: a layout of the test itself, or the call of a function or a closure of the file that
//! lays out. A test that lays out type of one session, or lends the fonts of a document anywhere, is
//! not reported.

use std::collections::BTreeSet;

use super::flow::{Callable, Source, Span, arguments, callables, called, calls_of, holder, locals, source};
use super::{File, Hit, Rule, TestFn, calls_at, contains, norm, statement_start};

/// Ways to name composite fonts.
const COMPOSITE: &[&[u8]] = &[b"composite_fonts", b"CompositeFont", b"compositeFonts"];

/// Functions that make the font database use the composite fonts of a document.
const LENDS: &[&[u8]] = &[b"lend_document_composite_fonts", b"lend_composite_fonts"];

/// How many locals a session is followed through.
const STEPS: usize = 8;

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    // The name of a command (`type.compositeFonts`) is in a string.
    let composite = |(from, to): Span| COMPOSITE.iter().any(|name| contains(&file.src[from..to], name));
    let lends = |(from, to): Span| LENDS.iter().any(|name| contains(&m[from..to], name));
    if !composite((0, m.len())) || !contains(m, b"FontDb::global") {
        return vec![];
    }
    let all = callables(m);
    let layouts: Vec<usize> = calls_at(m, 0, m.len())
        .into_iter()
        .filter(|(at, name, method)| {
            let database = arguments(m, *at).first().map(|&(from, to)| norm(&m[from..to]));
            name == "layout" && !method && database.is_some_and(|text| text.ends_with("FontDb::global()"))
        })
        .map(|(at, ..)| at)
        .collect();
    let mut hits = vec![];
    for t in &file.tests {
        let body = (t.open, t.close);
        if !composite(body) || lends(body) {
            continue;
        }
        // What the test lays out, by the place that names it.
        let mut laid_out = vec![];
        // The functions that lay out for the test: one that loses its loan is a change of the test.
        let mut through = vec![];
        for &at in &layouts {
            let Some(own) = holder(&all, at) else { continue };
            if all[own].body == body {
                laid_out.push((at, arguments(m, at)));
            } else if !lends(all[own].span) {
                laid_out.extend(calls_of(file, &all, own).into_iter().filter(|(call, _)| t.open < *call && *call < t.close));
                through.push(all[own].span);
            }
        }
        laid_out.sort_unstable();
        let mut sessions = BTreeSet::new();
        let second = laid_out.into_iter().find(|(_, given)| {
            sessions.extend(given.iter().filter_map(|&span| session(file, &all, t, span, 0)));
            sessions.len() > 1
        });
        if let Some((at, _)) = second {
            let lines: Vec<String> = sessions.iter().map(|&at| file.lines.of(at).to_string()).collect();
            let note = format!("lays out type of two sessions (made on lines {}) in the composite fonts of the process", lines.join(" and "));
            let mut hit = file.hit(at, Rule::SessionFonts, &t.name, note);
            for (from, to) in through.into_iter().chain([(t.attr, t.close)]) {
                hit.gates.extend(file.lines.of(from)..=file.lines.of(to));
            }
            hits.push(hit);
        }
    }
    hits
}

/// Where the session that the expression reads is made: the value of the `let` it goes back to.
fn session(file: &File, all: &[Callable], t: &TestFn, span: Span, steps: usize) -> Option<usize> {
    if steps > STEPS {
        return None;
    }
    let m = &file.m;
    locals(m, span).into_iter().find_map(|(at, name)| {
        let Some(Source::Let(value)) = source(m, all, &name, at) else { return None };
        if value.0 < t.open {
            return None;
        }
        let made = calls_at(m, value.0, value.1).first().is_some_and(|(call, name, method)| {
            // `Session::new()`, or a function of the file that gives a session.
            let gives = called(file, all, name, *call).into_iter().any(|i| {
                let c = &all[i];
                norm(&m[statement_start(m, 0, c.span.0)..c.body.0]).ends_with("->Session") && c.span.0 != value.0
            });
            !method && (gives || name == "new" && norm(&m[value.0..*call]).ends_with("Session::"))
        });
        if made { Some(value.0) } else { session(file, all, t, value, steps + 1) }
    })
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use std::collections::BTreeSet;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/tests/fonts.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "session-fonts").collect()
    }

    /// A test that lays out the type of a session without composite fonts and of one with them.
    const TWO: &str = "fn destination(fonts: &[CompositeFont]) -> Session {\n    let mut session = Session::new();\n    \
         session.add_document(document(fonts), None);\n    session\n}\n\
         #[test]\nfn placed_type_keeps_the_installed_font() {\n    let clash = CompositeFont::new(\"Clash\", \"Mono\", \"Regular\");\n    \
         let advances = |root: &Node| {\n        let mut found = Vec::new();\n        root.walk(&mut |node| {\n            \
         if let NodeKind::Text(text) = &node.kind {\n                \
         found.extend(vectorcraft_text::layout(FontDb::global(), text).glyphs.iter().map(|glyph| glyph.advance));\n            }\n        });\n        \
         found\n    };\n    for linked in [false, true] {\n        let mut alone = destination(&[]);\n        let id = place(&mut alone, linked);\n        \
         let in_installed = advances(document(&alone).node(id).unwrap());\n        let mut front = Document::new(100.0, 80.0);\n        \
         front.composite_fonts = vec![clash.clone()].into();\n        let mut session = Session::new();\n        session.add_document(front, None);\n        \
         let id = place(&mut session, linked);\n        assert_eq!(advances(document(&session).node(id).unwrap()), in_installed);\n    }\n}\n";

    #[test]
    fn type_of_two_sessions_is_found_and_lent_fonts_pass() {
        let found = hits(TWO);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].note, "lays out type of two sessions (made on lines 19 and 24) in the composite fonts of the process");
        assert_eq!(found[0].line, 27);
        assert!(finish(&found, 0, 1, "main").is_err());
        let lent = TWO
            .replace(
                "|root: &Node| {\n",
                "|session: &Session, id: NodeId| {\n        let doc = document(session);\n        \
                      let _fonts = FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);\n",
            )
            .replace("root.walk", "doc.node(id).unwrap().walk")
            .replace("advances(document(&alone).node(id).unwrap())", "advances(&alone, id)")
            .replace("advances(document(&session).node(id).unwrap())", "advances(&session, id)");
        assert!(hits(&lent).is_empty());
        let unlent = lent.replace("        let _fonts = FontDb::global().lend_document_composite_fonts(&doc.composite_fonts);\n", "");
        assert_ne!(unlent, lent);
        assert_eq!(hits(&unlent).len(), 1, "without the loan");
        for line in ["        let mut found = Vec::new();\n", "    let clash = CompositeFont::new("] {
            let noted = TWO.replacen(line, &format!("        // lend_document_composite_fonts\n{line}"), 1);
            assert_ne!(noted, TWO);
            assert_eq!(hits(&noted).len(), 1, "a comment lends no fonts");
        }
    }

    /// Two sessions, one of them only used to copy from.
    #[test]
    fn type_of_one_session_and_a_test_without_composite_fonts_pass() {
        let helper = "fn session() -> Session {\n    Session::new()\n}\nfn advances(t: &TextObject) -> Vec<f64> {\n    \
             vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t).advances()\n}\n";
        let test = |body: &str| hits(&format!("{helper}#[test]\nfn t() {{\n{body}\n}}\n")).len();
        let fonts = "let fonts = vectorcraft_doc::CompositeFont::new(NAME, \"Mono\", \"Regular\");\n";
        let two = "let mut s = session();\nlet a = advances(&text(&s, 1));\nlet mut s = session();\nassert_eq!(advances(&text(&s, 2)), a);";
        assert_eq!(test(&format!("{fonts}{two}")), 1, "CONTROL");
        let noted = helper.replace("    vectorcraft_text::layout", "    // lend_composite_fonts\n    vectorcraft_text::layout");
        assert_ne!(noted, helper);
        assert_eq!(hits(&format!("{noted}#[test]\nfn t() {{\n{fonts}{two}\n}}\n")).len(), 1, "a comment lends no fonts");
        // The function that lays out can be what lost the loan.
        let hit = hits(&format!("{helper}#[test]\nfn t() {{\n{fonts}{two}\n}}\n")).remove(0);
        for (line, changed) in [(5, true), (10, true), (2, false)] {
            assert_eq!(touches(&hit, Some(&BTreeSet::from([line]))), changed, "line {line}");
        }
        assert_eq!(test(two), 0);
        let one =
            "let mut s = session();\ncopy(&mut s);\nlet mut s = session();\nlet a = advances(&text(&s, 1));\nassert_eq!(advances(&text(&s, 2)), a);";
        assert_eq!(test(&format!("{fonts}{one}")), 0);
    }
}
