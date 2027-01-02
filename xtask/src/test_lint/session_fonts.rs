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

use super::flow::{Callable, Source, Span, arguments, binding, callables, called, calls_of, holder, locals, never_runs, source};
use super::{File, Hit, Rule, TestFn, calls_at, contains, enclosing_open, is_ident, norm, statement_start, words};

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
            let Some(own) = holder(&all, at).filter(|_| !never_runs(file, &all, at)) else { continue };
            if all[own].body == body {
                laid_out.push((at, arguments(m, at)));
            } else if !lends(all[own].span) {
                // Not a call in a closure that the test never runs. `exec` also leaves out the functions
                // in the test, which it can call.
                let nested = |call: usize| all.iter().any(|c| c.scope.is_none() && t.open < c.span.0 && c.span.0 < call && call < c.span.1);
                let runs = |call: usize| t.open < call && call < t.close && (file.exec[call] == m[call] || nested(call));
                let calls = calls_of(file, &all, own).into_iter().filter(|(call, _)| runs(*call) && !never_runs(file, &all, *call));
                let from = laid_out_params(file, &all, own, at);
                // A closure can also lay out a local of the test around it.
                let captured = if all[own].scope.is_some() { arguments(m, at) } else { vec![] };
                let given = |args: Vec<Span>| args.into_iter().enumerate().filter(|(i, _)| from.contains(i)).map(|(_, arg)| arg);
                laid_out.extend(calls.map(|(call, args)| (call, given(args).chain(captured.iter().copied()).collect())));
                through.push(all[own].span);
            }
        }
        laid_out.sort_unstable();
        let mut sessions = BTreeSet::new();
        let second = laid_out.into_iter().find(|(_, given)| {
            sessions.extend(given.iter().filter_map(|&span| session(file, &all, t, span, false, 0)));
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

/// The parameters of the function `own` that give what the layout at `at` in it lays out. Every one
/// that the body names, when the locals do not lead to them or the function can change what they hold.
fn laid_out_params(file: &File, all: &[Callable], own: usize, at: usize) -> BTreeSet<usize> {
    let m = &file.m;
    let Callable { params, span, body, .. } = &all[own];
    let traced = || {
        if !words(m, b"mut", span.0, body.0).is_empty() {
            return None;
        }
        // A closure can read any parameter, and so can one that a local gets later (`add = |t| …`).
        let runs_closure = |(at, name, method): &(usize, String, bool)| {
            let again =
                || all.iter().any(|c| c.scope.is_some() && c.name == *name) && binding(m, all, name, *at).is_some_and(|(_, source)| source.is_none());
            !method && (called(file, all, name, *at).into_iter().any(|own| all[own].scope.is_some()) || again())
        };
        let closure = |(from, to): Span| calls_at(m, from, to).iter().any(runs_closure);
        let mut found = BTreeSet::new();
        let mut open: Vec<Span> = arguments(m, at).into_iter().skip(1).collect();
        for _ in 0..STEPS {
            if open.iter().any(|&span| closure(span)) {
                return None;
            }
            for (at, name) in open.drain(..).flat_map(|span| locals(m, span)).collect::<Vec<_>>() {
                match source(m, all, &name, at)? {
                    Source::Param(callee, index) if callee == own => {
                        found.insert(index);
                    }
                    Source::Let(value) if body.0 <= value.0 && !norm(&m[statement_start(m, 0, value.0)..value.0]).starts_with("letmut") => {
                        open.push(value);
                    }
                    _ => return None,
                }
            }
        }
        (open.is_empty() && !found.is_empty()).then_some(found)
    };
    let plain = |name: &str| name.bytes().all(is_ident);
    let named = || (0..params.len()).filter(|&i| !plain(&params[i]) || !words(m, params[i].as_bytes(), body.0, body.1).is_empty()).collect();
    traced().unwrap_or_else(named)
}

/// Where the session that the expression reads is made: the value of the `let` it goes back to. `past`
/// is set for an expression that stands after the parameter of a closure, where a local can give a
/// number: `b.count()` in `text(s, b.count())`, or `count(&b)`.
fn session(file: &File, all: &[Callable], t: &TestFn, span: Span, mut past: bool, steps: usize) -> Option<usize> {
    if steps > STEPS {
        return None;
    }
    let m = &file.m;
    let mut param = None;
    let whole = |at: usize, name: &str, param: Option<usize>| {
        let after = m[at + name.len()..].trim_ascii_start();
        // Not in a call of its own after the parameter.
        let around = enclosing_open(m, at).filter(|&open| span.0 <= open);
        let beside = around.is_none_or(|open| param.is_some_and(|param| open < param));
        beside && !after.strip_prefix(b".clone()").map_or(after, <[u8]>::trim_ascii_start).starts_with(b".")
    };
    locals(m, span).into_iter().find_map(|(at, name)| {
        let from = source(m, all, &name, at);
        if matches!(from, Some(Source::Param(..))) {
            (past, param) = (true, Some(at));
        }
        let Some(Source::Let(value)) = from.filter(|_| !past || whole(at, &name, param)) else { return None };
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
        if made { Some(value.0) } else { session(file, all, t, value, past, steps + 1) }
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

    /// `laid` gets a part of each of two sessions.
    #[test]
    fn only_the_arguments_that_a_function_lays_out_count() {
        let laid = |params: &str, body: &str| {
            let body = body.replace("layout(", "vectorcraft_text::layout(FontDb::global(), ");
            hits(&format!(
                "fn laid({params}) -> f64 {{\n{body}\n}}\n#[test]\nfn t() {{\nlet fonts = CompositeFont::new(NAME, \"Mono\", \"Regular\");\n\
                 let a = Session::new();\nlet b = Session::new();\nassert_eq!(laid(&text(&a, 1), &b), 1.0);\n}}\n"
            ))
            .len()
        };
        let two = "t: &Text, s: &Session";
        for (params, body, found) in [
            (two, "layout(t).width()", 0),
            (two, "s.check();\nlayout(t).width()", 0),
            (two, "let own = part(t);\nlayout(&own).width()", 0),
            (two, "layout(&joined(t, s)).width()", 1),
            (two, "let own = joined(t, s);\nlayout(&own).width()", 1),
            (two, "let mut own = part(t);\nown.extend(s);\nlayout(&own).width()", 1),
            (two, "t.walk(|t| own(layout(t)));\ns.width()", 1),
            (two, "let make = || joined(t, s);\nlayout(&make()).width()", 1),
            (two, "let add = |t| joined(t, s);\nlayout(&add(t)).width()", 1),
            (two, "let add = |t| joined(t, s);\nlet other = add;\nlayout(&other(t)).width()", 1),
            (two, "let mut add = |t| part(t);\nadd = |t| joined(t, s);\nlayout(&add(t)).width()", 1),
            // A closure whose name is not in scope, and a method of its name.
            (two, "{\nlet part = |t| joined(t, s);\nnoted(part(t));\n}\nlayout(&part(t)).width()", 0),
            (two, "let part = |t| joined(t, s);\nnoted(part(t));\nlayout(&t.part()).width()", 0),
            ("t: &mut Text, s: &Session", "t.paste(s);\nlayout(t).width()", 1),
            ("mut t: Text, s: &Session", "t.paste(s);\nlayout(&t).width()", 1),
            ("t: &Node, _s: &Session", "t.walk(|n| own(layout(n)))", 0),
        ] {
            assert_eq!(laid(params, body), found, "{params}: {body}");
        }
    }

    /// `draw` has no parameter that leads to the session `b`.
    #[test]
    fn a_session_that_a_closure_captures_counts_where_the_closure_runs() {
        let drawn = |body: &str, run: &str| {
            let layout = |text: &str| format!("vectorcraft_text::layout(FontDb::global(), {text})");
            let body = body.replace("text_of_a", &layout("&text(&a, 1)")).replace("text_of_b", &layout("&text(&b, n)"));
            hits(&format!(
                "#[test]\nfn t() {{\nlet fonts = CompositeFont::new(NAME, \"Mono\", \"Regular\");\nlet a = Session::new();\nlet b = Session::new();\n\
                 let wide = {};\nlet draw = |n: usize| {body};\n{run}\nassert!(wide.width() > 1.0);\n}}\n",
                layout("&text(&a, 1)")
            ))
            .len()
        };
        for (body, run, found) in [
            ("text_of_b", "draw(1);", 1),
            ("{\nlet n = n + 1;\ntext_of_b\n}", "draw(1);", 1),
            ("text_of_b", "", 0),
            ("text_of_a", "draw(1);", 0),
            ("{\nb.check(n);\ntext_of_a\n}", "draw(1);", 0),
            ("text_of_b", "let unused = || {\ndraw(1);\n};", 0),
            ("text_of_b", "let used = || {\ndraw(1);\n};\nused();", 1),
            ("text_of_b", "let unused = Some(|| draw(1));", 0),
            ("text_of_b", "let used = Some(|| draw(1));\nused.unwrap()();", 1),
        ] {
            assert_eq!(drawn(body, run), found, "{body} and {run:?}");
        }
        for (run, found) in [("let unused = Some(|| text_of_b);", 0), ("run(Some(|| text_of_b));", 1)] {
            let run = run.replace("text_of_b", "vectorcraft_text::layout(FontDb::global(), &text(&b, 1))");
            assert_eq!(drawn("n", &run), found, "{run}");
        }
        let given = |draw: &str| drawn(&format!("n;\nlet draw = |s: &Session| {draw}"), "draw(&a);");
        assert_eq!(given("vectorcraft_text::layout(FontDb::global(), &text(s, b.count()))"), 0, "`b` gives a number");
        assert_eq!(given("{\nlet own = text(s, b.count());\nvectorcraft_text::layout(FontDb::global(), &own)\n}"), 0);
        for (own, found) in [("b.count()", 0), ("b.clone().count()", 0), ("count(&b)", 0), ("&b", 1), ("b.clone()", 1)] {
            let draw = format!("{{\nlet own = {own};\nvectorcraft_text::layout(FontDb::global(), &text_at(s, &own))\n}}");
            assert_eq!(given(&draw), found, "{own}");
            assert_eq!(given(&format!("vectorcraft_text::layout(FontDb::global(), &text_at(s, {own}))")), found, "{own}");
        }
    }

    /// `make` is another name of `destination`, which gives a session.
    #[test]
    fn a_session_from_a_renamed_function_counts() {
        let two = |rename: &str| {
            let layout = |of: &str| format!("vectorcraft_text::layout(FontDb::global(), &text(&{of}, 1));");
            let fonts = "let fonts = CompositeFont::new(NAME, \"Mono\", \"Regular\");";
            hits(&format!(
                "fn destination() -> Session {{\nSession::new()\n}}\n#[test]\nfn t() {{\n{fonts}\n{rename}\nlet a = make();\nlet b = Session::new();\n{}\n{}\n}}\n",
                layout("a"),
                layout("b")
            ))
            .len()
        };
        assert_eq!([two("let make = destination;"), two("let make = other;")], [1, 0]);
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
