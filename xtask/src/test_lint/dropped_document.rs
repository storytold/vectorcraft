//! The `dropped-document` rule: type that a test lays out after the document it comes from is gone.
//!
//! The fonts in a file stay in the font list only as long as a document has them. In
//! `let t = texts(&import(&bytes).unwrap());` the document ends with the statement, and `t` keeps the type
//! alone. `layout(db, &t[0])` then sets it in another font, with other advances, so the test checks glyphs
//! that the file does not give.
//!
//! The rule takes the arguments of each call in [`LAYS`] in test code, and the ones that a call gives to a
//! parameter which a function of the file lays out. It follows the local that an argument starts with
//! (`t` in `&t[0]`) to its `let`, and through [`STEPS`] locals. It reports the `let` when its value starts with a
//! call whose first argument with an `&` is a document that nothing keeps: `&import(…)`, `&open(…).unwrap()` or
//! `&read(…)?.document`. A call gives a document when it has one of the names in [`MAKERS`], when it is a function
//! of the file that returns a `Document`, or when the argument takes the `document` or the `doc` of what it gives.
//!
//! A document in an argument of the layout call itself lives until the call is over, so
//! `layout(db, only_text(&open(body)))` is right. The rule does not follow a local that a loop, a pattern or a
//! closure without a name binds, the value of a block, nor the type that a function returns from a document
//! which it opens itself.

use std::collections::{BTreeMap, BTreeSet};

use super::command_params::after;
use super::flow::{Callable, Source, Span, arguments, binding, callables, called, calls_of, is_declared, path_start, plain_let, unborrowed};
use super::reach::param_spans;
use super::thread_spawn::parameter_list;
use super::{File, Hit, Rule, calls_at, contains, in_regions, is_ident, skip_ws, statement_end, words};

/// The functions of the text crate that lay out a text object.
const LAYS: &[&str] = &["layout", "layout_with", "layout_for_proof", "layout_and_ink"];

/// The names of functions of other files that give a document, also with another word after a `_`. The path before the
/// name can show that a call gives something else ([`makes_document`]).
const MAKERS: &[&str] = &["import", "load", "open", "read_back", "reopen", "round_trip", "roundtrip"];

/// How many locals the type is followed through.
const STEPS: usize = 4;

/// Where the type that an argument holds comes from.
enum Origin {
    /// A document that ends with the `let` at this offset.
    Dropped(usize),
    /// The parameter of a function: the index of each.
    Param(usize, usize),
}

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"layout") {
        return vec![];
    }
    let all = callables(m);
    let lays = |(at, name, method): &(usize, String, bool)| {
        !method && LAYS.contains(&name.as_str()) && !is_declared(m, *at) && in_regions(&file.regions, *at)
    };
    // Each argument with the lines of the calls and the locals that lead it to a layout.
    let mut given: Vec<(Vec<usize>, Span)> = vec![];
    for (at, ..) in calls_at(m, 0, m.len()).into_iter().filter(lays) {
        given.extend(arguments(m, at).into_iter().map(|arg| (vec![file.lines.of(at)], arg)));
    }
    let mut dropped: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    // The lines that the calls of a function already have, each with the function and its parameter.
    let mut passed = BTreeSet::new();
    while !given.is_empty() {
        let mut params: BTreeMap<(usize, usize), BTreeSet<usize>> = BTreeMap::new();
        for (mut lines, arg) in std::mem::take(&mut given) {
            match origin(file, &all, arg, &mut lines) {
                Some(Origin::Dropped(start)) => dropped.entry(start).or_default().extend(lines),
                Some(Origin::Param(own, index)) => params.entry((own, index)).or_default().extend(lines),
                None => {}
            }
        }
        for ((own, index), mut lines) in params {
            lines.retain(|&line| passed.insert((own, index, line)));
            if lines.is_empty() {
                continue;
            }
            for (at, args) in calls_of(file, &all, own) {
                let lines: Vec<usize> = lines.iter().copied().chain([file.lines.of(at)]).collect();
                given.extend(args.get(index).map(|&arg| (lines, arg)));
            }
        }
    }
    dropped.into_iter().filter_map(|(start, lines)| hit(file, start, lines)).collect()
}

/// The hit at the `let` at `start`, whose type the calls on `lines` lay out.
fn hit(file: &File, start: usize, lines: Vec<usize>) -> Option<Hit> {
    let (name, _) = plain_let(&file.m, start)?;
    let note = format!("`{name}` comes from a document that this statement drops, and the test lays it out");
    let mut hit = file.hit(start, Rule::DroppedDocument, file.test_at(start), note);
    hit.last = file.lines.of(statement_end(&file.m, start));
    hit.gates = lines;
    Some(hit)
}

/// Where the type that the argument `arg` holds comes from. `None` when the code does not show it, or when the
/// document is still there. It adds the lines of the locals and of the parameter on the way to `lines`.
fn origin(file: &File, all: &[Callable], mut arg: Span, lines: &mut Vec<usize>) -> Option<Origin> {
    let m = &file.m;
    for _ in 0..STEPS {
        let (at, name) = root(m, arg)?;
        let (start, source) = binding(m, all, &name, at)?;
        let source = source?;
        if matches!(source, Source::Let(_)) {
            lines.extend(file.lines.of(start)..=file.lines.of(statement_end(m, start)));
        }
        arg = match source {
            Source::Param(own, index) => {
                let param = parameter_list(m, &all[own]).and_then(|list| param_spans(m, list).get(index).copied());
                if let Some((from, to)) = param {
                    lines.extend(file.lines.of(skip_ws(m, from))..=file.lines.of(from + m[from..to].trim_ascii_end().len()));
                }
                return Some(Origin::Param(own, index));
            }
            // The local is a document itself.
            Source::Let(value) if in_document(file, all, unborrowed(m, value)).is_some_and(<[u8]>::is_empty) => return None,
            Source::Let(value) if borrows_temporary(file, all, value) => return Some(Origin::Dropped(start)),
            Source::Let(value) => value,
        };
    }
    None
}

/// The local that the expression starts with, and where it is: `t` in `&t[0]`.
fn root(m: &[u8], (from, to): Span) -> Option<(usize, String)> {
    let at = from + m[from..to].iter().take_while(|&&c| matches!(c, b'&' | b'*' | b'(') || c.is_ascii_whitespace()).count();
    let at = if m[at..to].starts_with(b"mut ") { skip_ws(m, at + "mut ".len()) } else { at };
    let len = m.get(at..to)?.iter().take_while(|&&c| is_ident(c)).count();
    let next = skip_ws(m, at + len);
    let is_local = len > 0 && !matches!(m.get(next), Some(b'(' | b'!')) && !m[next..].starts_with(b"::");
    is_local.then(|| (at, String::from_utf8_lossy(&m[at..at + len]).into_owned()))
}

/// Whether the value of a `let` starts with a call, as `texts(…)` and `&texts(…)[0]` do, whose first argument with an
/// `&` is a document that nothing keeps. The type comes from that document.
fn borrows_temporary(file: &File, all: &[Callable], value: Span) -> bool {
    let m = &file.m;
    let Some((at, _)) = starting_call(m, unborrowed(m, value)) else { return false };
    let borrowed = arguments(m, at).into_iter().find(|&(from, _)| m.get(skip_ws(m, from)) == Some(&b'&'));
    borrowed.is_some_and(|arg| in_document(file, all, unborrowed(m, arg)).is_some())
}

/// The call that the expression starts with, as where its name is and the name. A method or a macro does not count.
fn starting_call(m: &[u8], (from, to): Span) -> Option<(usize, String)> {
    let (at, name, _) = calls_at(m, from, to).into_iter().find(|(at, name, method)| !method && !name.ends_with('!') && path_start(m, *at) == from)?;
    Some((at, name))
}

/// What the expression takes from the document of its own that it starts with: `.layers[0]` in
/// `import(…).unwrap().layers[0]` and in `read(…)?.document.layers[0]`. `None` for an expression that starts
/// with something else.
fn in_document<'a>(file: &'a File, all: &[Callable], (from, to): Span) -> Option<&'a [u8]> {
    let m = &file.m;
    let (at, name) = starting_call(m, (from, to))?;
    let rest = m.get(unwrapped(m, after(m, at)?)..to).unwrap_or_default().trim_ascii();
    let member = rest.strip_prefix(b".").unwrap_or_default().trim_ascii_start();
    let (field, next) = member.split_at(member.iter().take_while(|&&c| is_ident(c)).count());
    if matches!(field, b"document" | b"doc") {
        return gives(file, all, (at, name.as_str()), true).then_some(next.trim_ascii_start());
    }
    gives(file, all, (at, name.as_str()), false).then_some(rest)
}

/// Whether the call of `name` at `at` gives a document of its own, or with `part` something that has one.
fn gives(file: &File, all: &[Callable], (at, name): (usize, &str), part: bool) -> bool {
    let m = &file.m;
    let Some(own) = called(file, all, name, at).into_iter().map(|own| &all[own]).find(|own| own.scope.is_none()) else {
        return part || makes_document(m, at, name);
    };
    let head = &m[own.span.0..own.body.0];
    let given = head.windows(2).rposition(|pair| pair == b"->").map_or(&b""[..], |arrow| head[arrow + 2..].trim_ascii_start());
    if part {
        let mut given = given;
        while matches!(type_name(given), b"Option" | b"Result") {
            let open = given.iter().position(|&c| c == b'<').map_or(given.len(), |open| open + 1);
            given = given[open..].trim_ascii_start();
        }
        // Something else can keep the document in a `&State` or an `Arc<State>`.
        return !given.starts_with(b"&") && !matches!(type_name(given), b"Arc" | b"Rc" | b"Ref" | b"RefMut" | b"MutexGuard");
    }
    // Something else can keep the document of a `&Document` or an `Arc<Document>`.
    let before = words(given, b"Document", 0, given.len()).first().map(|&at| &given[..path_start(given, at)]);
    before.is_some_and(|before| !before.contains(&b'&') && !before.ends_with(b"Arc<") && !before.ends_with(b"Rc<"))
}

/// The name of a type without its path and its arguments: `Arc` for `std::sync::Arc<State>`.
fn type_name(given: &[u8]) -> &[u8] {
    let len = given.iter().take_while(|&&c| is_ident(c) || c == b':').count();
    given[..len].rsplit(|&c| c == b':').next().unwrap_or_default()
}

/// Whether the call of `name` at `at`, a function of another file, gives a document: it has a name of [`MAKERS`], and the
/// path before it ends with no type but `Document` or `Session` (`File::open` gives a file) and not with `image`
/// (`image::load_from_memory` gives a picture).
fn makes_document(m: &[u8], at: usize, name: &str) -> bool {
    let path = &m[path_start(m, at)..at];
    let parent = path.strip_suffix(b"::").and_then(|path| path.rsplit(|&c| c == b':').next()).unwrap_or_default();
    let is_type = std::str::from_utf8(parent).ok().and_then(|parent| parent.chars().next()).is_some_and(char::is_uppercase);
    parent != b"image"
        && (!is_type || matches!(parent, b"Document" | b"Session"))
        && MAKERS.iter().any(|maker| name.strip_prefix(maker).is_some_and(|rest| rest.is_empty() || rest.starts_with('_')))
}

/// Where the code after each `?`, `.unwrap()` and `.expect(…)` at `at` starts.
fn unwrapped(m: &[u8], mut at: usize) -> usize {
    loop {
        let name = skip_ws(m, at + 1);
        let word = m.get(name..).unwrap_or_default().split(|&c| !is_ident(c)).next();
        at = match m.get(at) {
            Some(b'?') => name,
            Some(b'.') if matches!(word, Some(b"unwrap" | b"expect")) => match after(m, name) {
                Some(next) => next,
                None => return at,
            },
            _ => return at,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};
    use super::STEPS;

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-document").collect()
    }

    /// The locals that a test with the body `body` lays out after their document is gone.
    fn dropped(body: &str) -> Vec<String> {
        let name = |note: &str| note.split('`').nth(1).unwrap().to_owned();
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n{HELPERS}")).iter().map(|hit| name(&hit.note)).collect()
    }

    /// Functions of the file that the tests call.
    const HELPERS: &str = "fn page(text: &str) -> Result<vectorcraft_doc::Document, String> {\n    parse(text)\n}\n\
        fn found(all: &[Document]) -> Option<&Document> {\n    all.first()\n}\n\
        fn shared(text: &str) -> Arc<Document> {\n    cached(text)\n}\n\
        fn state(app: &App) -> &State {\n    &app.state\n}\n\
        fn active(app: &App) -> Option<&State> {\n    app.states.last()\n}\n\
        fn held(app: &App) -> std::io::Result<Option<std::sync::Arc<State>>> {\n    app.held()\n}\n\
        fn read(bytes: &[u8]) -> Result<Imported, Error> {\n    parse(bytes)\n}\n\
        fn shown(what: &str, t: &TextObject) -> Vec<Glyph> {\n    check(what);\n    layout(db(), t).glyphs\n}\n\
        fn all_shown(all: &[TextObject]) -> usize {\n    shown(\"all\", &all[0]).len()\n}\n";

    #[test]
    fn type_that_outlives_its_document_is_reported() {
        for body in [
            "let t = first_text(&import(&bytes).unwrap().document);\nassert_eq!(layout(db, &t).glyphs.len(), 3);",
            "let t = texts(&open(&bytes));\nlet lines = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), &t[0]).lines;",
            "let t = the_text(&vectorcraft_svg::import(&svg).unwrap());\nlet laid = vectorcraft_text::layout_with(db, &t, &options);",
            "let t = texts(&Document::open(&bytes));\nlayout(db, &t);",
            "let t = texts(&vectorcraft_doc::Session::load(&bytes));\nlayout(db, &t);",
            "let t: Vec<TextObject> = texts(&round_trip(&d));\nlet (laid, ink) = layout_and_ink(db, (&t[0]));",
            "let mut t = only_text(\n    &crate::read_back(&doc)\n        .expect(\"a document (written)\"),\n);\nt.size = 2.0;\n\
                layout_for_proof(db, &mut t);",
            "let t = text(0, & open_native(&bytes)?)?.clone();\nlayout(db, &*t);",
            "let t = text(&read(&bytes)?.document, 0);\nlayout(db, &t);",
            "let t = text(&session(&bytes).doc);\nlayout(db, &t);",
            "let t = text_of(&import(&bytes).unwrap().layers[0]);\nlayout(db, &t);",
            "let t = &texts(&open(&bytes))[0];\nlayout(db, t);",
            // A function of the file that gives a document.
            "let t = texts(&page(\"a\").unwrap());\nlayout(db, &t[0]);",
            // The local is made and laid out in a closure.
            "let count = || {\n    let t = texts(&open(&bytes));\n    layout(db, &t[0]).glyphs.len()\n};\nassert_eq!(count(), 3);",
            // One document for two layouts.
            "let t = texts(&open(&bytes));\nassert_eq!(layout(db, &t[0]).lines.len(), layout(db, &t[1]).lines.len());",
        ] {
            assert_eq!(dropped(body), ["t"], "{body}");
        }
    }

    #[test]
    fn type_that_a_function_of_the_file_lays_out_is_reported() {
        for body in [
            "let t = the_text(&open(&bytes));\nassert_eq!(shown(\"opened\", &t), []);",
            "let t = texts(&open(&bytes));\nassert_eq!(all_shown(&t), 3);",
            "let pens = |t: &TextObject| layout(db, t).glyphs.len();\nlet t = the_text(&open(&bytes));\nassert_eq!(pens(&t), pens(&own));",
        ] {
            assert_eq!(dropped(body), ["t"], "{body}");
        }
        let first = "let t = the_text(&open(&bytes));\nassert_eq!(shown(&t.name, &own), []);";
        assert_eq!(dropped(first), [""; 0], "the function does not lay out its first parameter");
        let two = "let a = the_text(&open(&bytes));\nlet b = the_text(&import(&bytes).unwrap());\nassert_eq!(shown(\"a\", &a), shown(\"b\", &b));";
        assert_eq!(dropped(two), ["a", "b"]);
    }

    #[test]
    fn type_is_followed_through_a_few_locals() {
        let through = |locals: usize| {
            let lets: String = (1..locals).map(|i| format!("let t{i} = &t{}[..];\n", i - 1)).collect();
            dropped(&format!("let t0 = texts(&open(&bytes));\n{lets}layout(db, &t{}[0]);", locals - 1))
        };
        assert_eq!(through(1), ["t0"]);
        assert_eq!(through(STEPS), ["t0"]);
        assert_eq!(through(STEPS + 1), [""; 0]);
        // The local that leads the layout to the type can be all that a change edits.
        let alias = "#[test]\nfn t() {\n    let own = text(\"a\");\n    let t = the_text(&open(&bytes));\n    let shown =\n        &t;\n    \
            layout(db, shown);\n    assert_eq!(own.name, t.name);\n}\n";
        let found = hits(alias);
        let touched: Vec<usize> = (1..=9).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [4, 5, 6, 7]);
    }

    #[test]
    fn type_of_a_document_that_is_still_there_is_not_reported() {
        for body in [
            "let opened = import(&bytes).unwrap();\nlet t = texts(&opened);\nlayout(db, &t[0]);",
            "let opened = &import(&bytes).unwrap();\nlet t = texts(opened);\nlayout(db, &t[0]);",
            // The document lives until the layout is made.
            "assert_eq!(layout(db, &only_text(&open(&bytes))).lines.len(), 2);",
            "let laid = layout(db, &only_text(&open(&bytes)));\nassert_eq!(laid.lines.len(), 2);",
            // The copy is a document with fonts of its own.
            "let copy = round_trip(&open(&bytes));\nlayout(db, &copy.texts[0]);",
            "let copy = &round_trip(&open(&bytes));\nlayout(db, &copy.texts[0]);",
            "let copy = import(&export(&open(&bytes))).unwrap().document;\nlet t = &copy.texts[0];\nlayout(db, t);",
            // Something else keeps the document.
            "let t = texts(&found(&all).unwrap());\nlayout(db, &t[0]);",
            "let t = texts(&shared(\"a\"));\nlayout(db, &t[0]);",
            "let t = texts(&state(&app).doc);\nlayout(db, &t[0]);",
            "let t = texts(&active(&app).unwrap().doc);\nlayout(db, &t[0]);",
            "let t = texts(&held(&app)?.unwrap().document);\nlayout(db, &t[0]);",
            "let t = texts(&app.document());\nlayout(db, &t[0]);",
            "let t = pick_text(&kept, count_texts(&open(&bytes)));\nlayout(db, &t);",
            "let t = kept.texts[count_texts(&open(&bytes))].clone();\nlayout(db, &t);",
            "let t = pick_text(&kept, &open(&bytes));\nlayout(db, &t);",
            // Nothing lays out the type.
            "let t = texts(&open(&bytes));\nassert_eq!(t.len(), 1);",
            "let t = texts(&open(&bytes));\nassert_eq!(panel.layout(db, &t[0]), 1);",
            // Another `t`.
            "let t = texts(&open(&bytes));\nlet t = texts(&d);\nlayout(db, &t[0]);",
            "let t = texts(&open(&bytes));\n{\n    let t = texts(&d);\n    layout(db, &t[0]);\n}\nassert_eq!(t.len(), 1);",
            "let t = texts(&open(&bytes));\nfor t in &own {\n    layout(db, t);\n}\nassert_eq!(t.len(), 1);",
            // Calls that give no document.
            "let t = read_text(&std::fs::File::open(path).unwrap());\nlayout(db, &t);",
            "let t = read_text(&File::open(path).unwrap());\nlayout(db, &t);",
            "let t = texts(&Plugin::load(&bytes));\nlayout(db, &t);",
            "let t = texts(&image::load_from_memory(&bytes).unwrap());\nlayout(db, &t);",
            "let t = texts(&bytes_of(\"a\"));\nlayout(db, &t[0]);",
            "let t = texts(&reopened(\"a\"));\nlayout(db, &t[0]);",
            "let t = texts(&read(&bytes)?.pages);\nlayout(db, &t[0]);",
            "let t = texts(&vec![page]);\nlayout(db, &t[0]);",
            "layout();",
        ] {
            assert_eq!(dropped(body), [""; 0], "{body}");
        }
    }

    #[test]
    fn a_function_of_the_file_hides_another_one_of_its_name() {
        let test = "#[test]\nfn t() {\n    let t = texts(&open(\"a\"));\n    layout(db, &t[0]);\n}\n";
        assert_eq!(hits(test).len(), 1, "a function of another file");
        let of = |returned: &str| hits(&format!("{test}fn open(name: &str) -> {returned} {{\n    parse(name)\n}}\n")).len();
        assert_eq!(of("Document"), 1);
        assert_eq!(of("Result<(Document, Vec<String>), &'static str>"), 1);
        assert_eq!(of("Vec<u8>"), 0);
        assert_eq!(of("&'static Document"), 0);
        assert_eq!(of("std::sync::Arc<vectorcraft_doc::Document>"), 0);
        let inner = test.replace("    let t =", "    fn open(name: &str) -> String {\n        name.to_owned()\n    }\n    let t =");
        assert_ne!(inner, test);
        assert_eq!(hits(&inner).len(), 0, "a function in the test");
    }

    #[test]
    fn only_test_code_is_read() {
        let src = "fn t() {\n    let t = texts(&open(&bytes));\n    layout(db, &t[0]);\n}\n";
        let of = |path: &str, src: &str| lint_file(path, src, &Ctx::default()).iter().filter(|h| h.rule.id() == "dropped-document").count();
        assert_eq!(of("crates/x/tests/it.rs", src), 1);
        assert_eq!(of("crates/x/src/lib.rs", src), 0);
        assert_eq!(of("crates/x/src/lib.rs", &format!("#[cfg(test)]\nmod tests {{\n{src}}}\n")), 1);
    }

    #[test]
    fn the_hit_is_the_statement_and_a_layout_that_a_change_adds_leads_to_it() {
        let src = "#[test]\nfn t() {\n    let t = the_text(\n        &open(&bytes),\n    );\n    assert_eq!(t.name, \"a\");\n    \
            assert_eq!(pens(&t), 3);\n}\nfn pens(t: &TextObject) -> usize {\n    layout(db(), t).glyphs.len()\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(3, "t", "`t` comes from a document that this statement drops, and the test lays it out")]);
        for (line, what) in
            [(3, "the local"), (5, "the end of its statement"), (7, "the call of the function"), (9, "its parameter"), (10, "the layout")]
        {
            assert!(touches(&found[0], Some(&[line].into())), "{what}");
        }
        for line in [2, 6, 8] {
            assert!(!touches(&found[0], Some(&[line].into())), "line {line}");
        }
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-document: keep the document in a local"), "{failed}");
        let allowed = src.replace("    let t =", "    // test-lint: allow dropped-document the file has no font\n    let t =");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
        let bare = allowed.replace(" the file has no font", "");
        assert_eq!(hits(&bare).len(), 1, "an allow comment without a reason");
    }

    #[test]
    fn every_layout_of_a_parameter_leads_to_the_hit() {
        let src = "#[test]\nfn t() {\n    let t = the_text(&open(&bytes));\n    assert_eq!(pens(&t), 3);\n}\n\
            fn pens(t: &TextObject) -> usize {\n    let laid = layout(db(), t);\n    let again = layout(db(), t);\n    check(&laid, &again);\n    \
            let first = rows(t);\n    first + rows(t)\n}\n\
            fn rows(t: &TextObject) -> usize {\n    layout(db(), t).lines.len()\n}\n";
        let found = hits(src);
        assert_eq!(found.len(), 1);
        let touched: Vec<usize> = (1..=15).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [3, 4, 6, 7, 8, 10, 11, 13, 14], "the local, the layouts, and the parameters and calls that lead to them");
        // Only the line of the parameter counts, not the ones of the others.
        let long = src.replace("fn rows(t: &TextObject) -> usize {", "fn rows(\n    t: &TextObject,\n    (_, _): (usize, usize),\n) -> usize {");
        assert_ne!(long, src);
        let found = hits(&long);
        let touched: Vec<usize> = (12..=18).filter(|&line| touches(&found[0], Some(&[line].into()))).collect();
        assert_eq!(touched, [14, 17]);
    }
}
