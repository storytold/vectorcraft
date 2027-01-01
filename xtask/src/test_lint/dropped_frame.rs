//! The `dropped-frame` rule: an egui frame whose output a test throws away.
//!
//! `Context::run_ui` gives a `FullOutput` with the textures that the frame changed. Its `TexturesDelta`
//! panics when it is dropped with a change in it, so `let _ = ctx.run_ui(…)` passes until the frame
//! draws a letter that is not in the font texture yet, or loads an image. The panic names no line of
//! the test.
//!
//! The rule reports `let _ = ctx.run_ui(input, …);` and `drop(ctx.run_ui(input, …))` in test code. A
//! statement without the `let` does not compile without a warning. It also reports a frame of which the
//! test reads something else and leaves the textures: `ctx.run_ui(input, …).shapes`, and
//! `let out = ctx.run_ui(input, …);` when the rest of the block reads only other fields of `out`, or drops
//! it. A look at the textures (`out.textures_delta.set.len()`) leaves them in the output. An `out` or a
//! `textures_delta` that is given, lent or returned whole counts as handled, and so does one whose `set` and
//! `free` are both cleared. An assignment to `out` drops the frame that it had. The output of a helper that
//! returns it is not followed.

use super::flow::{Span, arguments, plain_let, receiver};
use super::{
    File, Hit, Rule, calls_at, contains, enclosing_open, in_regions, is_assignment, is_ident, matching, name_scopes, shadow_binding, skip_ws,
    statement_end, words,
};

/// The field of a frame's output that must not be dropped with a change in it.
const TEXTURES: &str = "textures_delta";

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b".run_ui") {
        return vec![];
    }
    let mut hits = vec![];
    for (at, _, _) in calls_at(m, 0, m.len()).into_iter().filter(|(_, name, method)| *method && name == "run_ui") {
        let from = receiver(m, at).0;
        // egui's method gets the input and the closure that draws.
        if !in_regions(&file.regions, at) || arguments(m, at).len() != 2 {
            continue;
        }
        let Some(close) = matching(m, skip_ws(m, at + "run_ui".len())) else { continue };
        let whole = matches!(m.get(skip_ws(m, close + 1)), Some(b';' | b')'));
        if let Some(start) = thrown_away(&m[..from]).filter(|_| whole) {
            let mut hit = file.hit(at, Rule::DroppedFrame, file.test_at(at), "throws away the output of an egui frame".to_owned());
            (hit.first, hit.last) = (file.lines.of(start), hit.line);
            hits.push(hit);
        } else if let Some((field, end)) = other_field(m, from, close + 1) {
            let mut hit = file.hit(at, Rule::DroppedFrame, file.test_at(at), format!("takes `{field}` of an egui frame and drops its textures"));
            (hit.first, hit.last) = (file.lines.of(from), file.lines.of(end));
            hits.push(hit);
        } else if let Some((name, (start, end))) = unhandled(m, from, close) {
            let mut hit = file.hit(at, Rule::DroppedFrame, file.test_at(at), format!("keeps `{name}` of an egui frame and drops its textures"));
            (hit.first, hit.last) = (file.lines.of(start), file.lines.of(close));
            // The line that handled the textures can be what changed.
            hit.gates.extend(file.lines.of(close)..=file.lines.of(end));
            hits.push(hit);
        }
    }
    hits
}

/// The field that the code from `after` takes of the frame that starts at `from`, and where its name ends, when it
/// leaves the textures in the frame or drops them.
fn other_field(m: &[u8], from: usize, after: usize) -> Option<(String, usize)> {
    let (field, end, is_field) = member(m, after)?;
    (is_field && !(field == TEXTURES && takes_textures(m, from, end))).then_some((field, end))
}

/// Whether the textures whose name ends at `end`, of the frame that starts at `from`, are changed or given to other code.
fn takes_textures(m: &[u8], from: usize, end: usize) -> bool {
    if member(m, end).is_some() { !only_reads(m, end) } else { thrown_away(&m[..from]).is_none() }
}

/// Whether the code from `after` only looks at the textures in front of it: at a field of them, or with a method that changes nothing.
fn only_reads(m: &[u8], after: usize) -> bool {
    member(m, after).is_some_and(|(name, _, is_field)| is_field || matches!(name.as_str(), "is_empty" | "clone"))
}

/// The name of the frame `m[from..=close]`, and from where to where it has that name, when nothing there handles its textures.
fn unhandled(m: &[u8], from: usize, close: usize) -> Option<(String, Span)> {
    let statement = m[..from].iter().rposition(|c| matches!(c, b';' | b'{' | b'}')).map_or(0, |end| end + 1);
    let start = words(m, b"let", statement, from).pop()?;
    let (name, value) = plain_let(m, start)?;
    if value.0 != from || skip_ws(m, close + 1) != value.1 || m.get(value.1) != Some(&b';') {
        return None;
    }
    let block = enclosing_open(m, start)?;
    let end = matching(m, block)?;
    let uses = words(m, name.as_bytes(), value.1, end);
    let scopes = name_scopes::binders(m);
    // A loop, a pattern or a closure can bind the name to another value.
    let own = |at: usize| !is_member(m, at) && shadow_binding(m, &name, at) == Some(start) && !scopes.let_declares(name.as_bytes(), at);
    // The next `let` of the block that takes the name ends what this one binds. So does an assignment, also in an inner
    // block: the frame is dropped there when nothing before it took the textures.
    let taken = |at: usize| is_bound(m, at) && enclosing_open(m, at) == Some(block);
    let again = uses.iter().find(|&&at| taken(at) || is_replaced(m, (at, at + name.len())) && own(at));
    let end = again.map_or(end, |&at| statement_end(m, at));
    let ends: Vec<Span> = uses.iter().copied().filter(|&at| at < end && own(at)).map(|at| (at, at + name.len())).collect();
    // Two branches that clear one part each leave the other one.
    let blocks = |part: &str| ends.iter().filter(|span| empties(m, span.1, part)).map(|span| enclosing_open(m, span.0)).collect::<Vec<_>>();
    let emptied = || {
        let freed = blocks("free");
        blocks("set").iter().any(|block| freed.contains(block))
    };
    let handled = ends.iter().any(|&span| handles(m, span)) || emptied();
    (!handled).then_some((name, (start, end)))
}

/// Whether the name at `at` is a field or a method of another value.
pub(super) fn is_member(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    before.ends_with(b".") && !before.ends_with(b"..")
}

/// Whether the name at `span` is a statement's assignment target, which drops the value that it had.
fn is_replaced(m: &[u8], (from, to): Span) -> bool {
    matches!(m[..from].trim_ascii_end().last(), Some(b';' | b'{' | b'}')) && is_assignment(m, skip_ws(m, to))
}

/// Whether the use of a frame that ends at `to` clears the field `part` of its textures: `out.textures_delta.set.clear()`.
fn empties(m: &[u8], to: usize, part: &str) -> bool {
    let field = |after: usize, name: &str| member(m, after).filter(|(found, _, is_field)| *is_field && found == name).map(|(_, end, _)| end);
    let method = field(to, TEXTURES).and_then(|end| field(end, part)).and_then(|end| member(m, end));
    method.is_some_and(|(name, _, is_field)| !is_field && name == "clear")
}

/// Whether the name at `at` is the one that a `let` binds.
fn is_bound(m: &[u8], at: usize) -> bool {
    let before = m[..at].trim_ascii_end();
    let before = before.strip_suffix(b"mut").map_or(before, <[u8]>::trim_ascii_end);
    before.ends_with(b"let") && !before[..before.len() - "let".len()].last().is_some_and(|&c| is_ident(c))
}

/// Whether the use of a frame at `span` can take care of its textures: it changes or takes them, calls a method, or passes the frame on.
fn handles(m: &[u8], (from, to): Span) -> bool {
    // `drop(out)`, `drop(out.textures_delta)` and `out = other` drop the changes themselves.
    match member(m, to) {
        None => thrown_away(&m[..from]).is_none() && !is_assignment(m, skip_ws(m, to)),
        Some((name, end, true)) => name == TEXTURES && takes_textures(m, from, end),
        Some((.., false)) => true,
    }
}

/// The field or the method that the code from `after` takes, where its name ends, and whether it is a field.
fn member(m: &[u8], after: usize) -> Option<(String, usize, bool)> {
    let dot = skip_ws(m, after);
    let from = skip_ws(m, dot + 1);
    let name: Vec<u8> = m.get(from..)?.iter().copied().take_while(|&c| is_ident(c)).collect();
    let end = from + name.len();
    let called = m.get(skip_ws(m, end)) == Some(&b'(');
    (m.get(dot) == Some(&b'.') && !name.is_empty()).then(|| (String::from_utf8_lossy(&name).into_owned(), end, !called))
}

/// Where the `let _ =` or the `drop(` that the code ends with starts.
pub(super) fn thrown_away(before: &[u8]) -> Option<usize> {
    let word = |text: &[u8], word: &[u8]| text.strip_suffix(word).filter(|head| !head.last().is_some_and(|&c| is_ident(c))).map(<[u8]>::len);
    let before = before.trim_ascii_end();
    if let Some(head) = before.strip_suffix(b"(") {
        return word(head.trim_ascii_end(), b"drop");
    }
    let head = before.strip_suffix(b"=")?.trim_ascii_end().strip_suffix(b"_")?;
    word(head.trim_ascii_end(), b"let").filter(|_| head.last().is_some_and(u8::is_ascii_whitespace))
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "dropped-frame").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_frame_whose_output_is_thrown_away_is_reported() {
        for body in [
            "let _ = ctx.run_ui(Default::default(), |_| {});",
            "let _ = panel.ctx().run_ui(raw, |ui| {\n    show(&mut app, ui);\n});",
            "let _ =\n    ctx\n        .run_ui(raw, |ui| show(&mut app, ui));",
            "drop(ctx.run_ui(raw, |_| {}));",
            "std::mem::drop(ctx.run_ui(raw, |_| {}));",
            "let frame = || {\n    let _ = ctx.run_ui(raw(), |_| {});\n    count()\n};",
        ] {
            assert_eq!(in_test(body), 1, "{body}");
        }
    }

    #[test]
    fn a_frame_of_which_the_test_takes_something_else_is_reported() {
        let notes = |body: &str| hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).into_iter().map(|h| h.note).collect::<Vec<_>>();
        for body in [
            "let out = ctx.run_ui(raw, |_| {});\nassert!(out.shapes.is_empty());",
            "let mut out = ctx.run_ui(raw, |ui| {\n    show(ui);\n});\nlet commands = &mut out.viewport_output;\nassert_eq!(commands.len(), 1);",
            "let out: egui::FullOutput = ctx.run_ui(raw, |_| {});\ncheck();",
            "let out = ctx.run_ui(raw, |_| {});\ncheck(out.shapes.len());\ndrop(out);",
            // The clear is of the next frame.
            "let out = ctx.run_ui(raw, |_| {});\ncheck(&out.shapes);\nlet mut out = ctx.run_ui(raw, |_| {});\nout.textures_delta.clear();",
            // Another value has a field of the name.
            "let out = ctx.run_ui(raw, |_| {});\ncheck(frame.out);",
            "let out = ctx.run_ui(raw, |_| {});\ncheck(out.shapes.len());\ndrop(out.textures_delta);",
            // The clear is of a frame of the inner block.
            "let out = ctx.run_ui(raw, |_| {});\n{\n    let mut out = frame();\n    out.textures_delta.clear();\n}\ncheck(&out.shapes);",
            // A look at the textures leaves them there.
            "let out = ctx.run_ui(raw, |_| {});\nassert_eq!(out.textures_delta.set.len(), 1);\nassert!(!out.textures_delta.is_empty());",
            // One of the two parts is still there.
            "let mut out = ctx.run_ui(raw, |_| {});\nout.textures_delta.set.clear();\nother.out.textures_delta.free.clear();",
            "let mut out = ctx.run_ui(raw, |_| {});\nif first {\n    out.textures_delta.set.clear();\n} else {\n    out.textures_delta.free.clear();\n}",
            // Other values with the name.
            "let out = ctx.run_ui(raw, |_| {});\nfor out in 0..1 {\n    assert_eq!(out, 0);\n}\ncheck(out.shapes.len());",
            "let out = ctx.run_ui(raw, |_| {});\n{\n    let (out, n) = pair();\n    check(out, n);\n}\ncheck(out.shapes.len());",
            "let out = ctx.run_ui(raw, |_| {});\nlet (n, out) = pair();\ncheck(out, n);",
            "let out = ctx.run_ui(raw, |_| {});\ncheck(all.iter().map(|out| size(out)));\ncheck(out.shapes.len());",
            "let out = ctx.run_ui(raw, |_| {});\nif let Some(out) = next() {\n    check(out);\n}\ncheck(out.shapes.len());",
            "let out = ctx.run_ui(raw, |_| {});\nmatch next() {\n    Some(out) => check(out),\n    None => {}\n}\ncheck(out.shapes.len());",
            // The assignment drops the first frame, and the clear is of the next one.
            "let mut out = ctx.run_ui(raw, |_| {});\nout = frame();\nout.textures_delta.clear();",
            "let mut out = ctx.run_ui(raw, |_| {});\nif again {\n    out = frame();\n}\nout.textures_delta.clear();",
        ] {
            assert_eq!(notes(body), ["keeps `out` of an egui frame and drops its textures"], "{body}");
        }
        for body in ["let shapes = ctx.run_ui(raw, |_| {}).shapes;", "check(ctx.run_ui(raw, |_| {})\n    .shapes.len());"] {
            assert_eq!(notes(body), ["takes `shapes` of an egui frame and drops its textures"], "{body}");
        }
        for body in ["let changed = ctx.run_ui(raw, |_| {}).textures_delta.set.len();", "drop(ctx.run_ui(raw, |_| {}).textures_delta);"] {
            assert_eq!(notes(body), ["takes `textures_delta` of an egui frame and drops its textures"], "{body}");
        }
    }

    #[test]
    fn a_removed_clear_counts_as_a_change_of_the_frame() {
        let src = "#[test]\nfn t() {\n    let out = ctx.run_ui(raw, |_| {});\n    let shapes = &out.shapes;\n    assert_eq!(shapes.len(), 1);\n}\nfn other() {}\n";
        let found = hits(src);
        assert_eq!(found.iter().map(|h| h.line).collect::<Vec<_>>(), [3]);
        assert!(touches(&found[0], Some(&[5].into())), "a line where the frame has its name");
        assert!(!touches(&found[0], Some(&[7].into())), "another function");
        let field = hits("#[test]\nfn t() {\n    let shapes = ctx\n        .run_ui(raw, |_| {})\n        .shapes;\n    check(shapes);\n}\n");
        assert_eq!(field.iter().map(|h| (h.first, h.last)).collect::<Vec<_>>(), [(3, 5)], "to the field on a line of its own");
    }

    #[test]
    fn a_frame_whose_textures_are_handled_is_not_reported() {
        for body in [
            "let mut out = ctx.run_ui(raw, |_| {});\ncheck(&out.shapes);\nout.textures_delta.clear();",
            "let out = ctx.run_ui(raw, |_| {});\npainter.add(out.textures_delta);\npaint(out.shapes);",
            "let out = ctx.run_ui(raw, |_| {});\nfinish(app);\nout",
            "let out = ctx.run_ui(raw, |_| {});\nif painted(&out) {\n    check();\n}",
            "let out = ctx.run_ui(raw, |_| {});\nall.append(out);",
            "let out = ctx.run_ui(raw, |_| {});\nlet _ = out.drop_without_applying_deltas();",
            "let out = ctx.run_ui(raw, |_| {});\nif last {\n    let mut out = out;\n    out.textures_delta.clear();\n}",
            "let delta = ctx.run_ui(raw, |_| {}).textures_delta;",
            "let mut out = ctx.run_ui(raw, |_| {});\nassert_eq!(out.textures_delta.set.len(), 1);\nlet delta = std::mem::take(&mut out.textures_delta);",
            "let out = draw(ctx.run_ui(raw, |_| {}));\ncheck(out.shapes);",
            "ctx.run_ui(raw, |_| {}).textures_delta.clear();",
            "ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();",
            "let out = ctx.run_ui(raw, |_| {});\nassert!(out.shapes.is_empty());\nout.drop_without_applying_deltas();",
            "let _ = ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();",
            "let mut out = ctx.run_ui(raw, |_| {});\nout.textures_delta.set.clear();\nout.textures_delta.free.clear();",
            "let mut out = ctx.run_ui(raw, |_| {});\nfor out in 0..1 {\n    check(out);\n}\nout.textures_delta.clear();",
            "let out = ctx.run_ui(raw, |_| {});\nif let Some(out) = painted(out) {\n    check(out);\n}",
            "let mut out = ctx.run_ui(raw, |_| {});\nout = painted(out);\ncheck(&out.shapes);",
            "let mut out = ctx.run_ui(raw, |_| {});\nfor _ in 0..2 {\n    out.textures_delta.clear();\n    out = frame();\n}",
            "let mut out = ctx.run_ui(raw, |_| {});\n{\n    let mut out = 1;\n    out = 2;\n}\nout.textures_delta.clear();",
            // Another method of the name.
            "let _ = app.run_ui(\"file.save\");",
            "let _ = run_ui(&mut app, raw);",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn the_hit_is_the_call_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet ctx = context();\nlet _ = ctx.run_ui(raw, |_| {});\n}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "throws away the output of an egui frame")]);
        assert!(touches(&found[0], Some(&[4].into())));
        assert!(!touches(&found[0], Some(&[3].into())), "the line above");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("dropped-frame") && failed.contains("textures_delta.clear()"), "{failed}");
        let allowed = src.replace("let _ = ctx", "// test-lint: allow dropped-frame the panic is under test\nlet _ = ctx");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
        let split = allowed.replace("let _ = ctx", "let _ =\n    ctx\n        ");
        assert_ne!(allowed, split);
        assert!(hits(&split).is_empty(), "a call on the lines below the `let`");
    }
}
