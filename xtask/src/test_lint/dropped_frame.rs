//! The `dropped-frame` rule: an egui frame whose output a test throws away.
//!
//! `Context::run_ui` gives a `FullOutput` with the textures that the frame changed. Its `TexturesDelta`
//! panics when it is dropped with a change in it, so `let _ = ctx.run_ui(…)` passes until the frame
//! draws a letter that is not in the font texture yet, or loads an image. The panic names no line of
//! the test.
//!
//! The rule reports `let _ = ctx.run_ui(input, …);` and `drop(ctx.run_ui(input, …))` in test code. A
//! statement without the `let` does not compile without a warning. The output of a helper that returns
//! it is not followed.

use super::flow::{arguments, receiver};
use super::{File, Hit, Rule, calls_at, contains, in_regions, is_ident, matching, skip_ws};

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
        let Some(start) = thrown_away(&m[..from]) else { continue };
        let Some(close) = matching(m, skip_ws(m, at + "run_ui".len())) else { continue };
        if matches!(m.get(skip_ws(m, close + 1)), Some(b';' | b')')) {
            let mut hit = file.hit(at, Rule::DroppedFrame, file.test_at(at), "throws away the output of an egui frame".to_owned());
            (hit.first, hit.last) = (file.lines.of(start), hit.line);
            hits.push(hit);
        }
    }
    hits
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
    fn a_frame_whose_textures_are_handled_is_not_reported() {
        for body in [
            "ctx.run_ui(raw, |_| {}).textures_delta.clear();",
            "ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();",
            "let out = ctx.run_ui(raw, |_| {});\nassert!(out.shapes.is_empty());\nout.drop_without_applying_deltas();",
            "let _ = ctx.run_ui(raw, |_| {}).drop_without_applying_deltas();",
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
