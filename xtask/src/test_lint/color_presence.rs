//! The `color-presence` rule: an assertion that some pixel of a picture has a color, wherever it is.
//!
//! `assert!(img.pixels().any(|p| p.0 == [255, 0, 0, 255]))` passes when the code under test draws the red
//! in the wrong place, or draws another red. Look at the pixels the art covers: `img.get_pixel(20, 30)`.
//!
//! The rule reads the parts of an `assert!` in a test that `&&` joins. It reports an `.any(…)` over every
//! pixel of a picture when the closure asks for a color: it compares the whole pixel with one, or limits two
//! or more of red, green and blue.
//!
//! These are not reported:
//!
//! - A closure that asks for any ink, such as `p[3] > 0` or `*p != WHITE`, or for one channel.
//! - A test that uses the picture again: it reads a pixel of it, or compares it with another picture.
//! - Pixels that a range, a `filter`, a `skip` or a `take` selects.
//! - An `.any(…)` over the paints of a list of paths or swatches, where the color can be the whole claim.
//! - A closure passed by name, a picture that a loop, a pattern or a parameter gives, and an assertion in a
//!   function that the test calls.

use super::empty_maximum::call_end;
use super::fill_presence::{Asked, only_asked, repeats};
use super::flow::{Span, arguments, receiver, unborrowed};
use super::{File, Hit, Rule, calls_at, contains, is_ident, norm};

/// How a test reaches every pixel of a picture.
const PIXELS: &[&str] = &[".pixels()", ".pixels.iter()", ".as_chunks::<4>().0.iter()", ".chunks_exact(4)", ".chunks(4)"];

/// The bytes of a picture, before `chunks(4)`.
const BYTES: &[&str] = &[".pixels", ".rgba"];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if !contains(m, b"any(") || !contains(m, b"pixels") && !contains(m, b"chunks") {
        return vec![];
    }
    only_asked(file, Rule::ColorPresence, "this color anywhere in the picture passes this check", asked)
}

/// The `.any(…)` that is the whole expression, when it asks for a color in all the pixels of a picture.
fn asked(m: &[u8], part: Span) -> Option<Asked> {
    let whole = unborrowed(m, part);
    let last = |(at, name, method): &(usize, String, bool)| *method && name == "any" && call_end(m, *at) == Some(whole.1);
    let (any, ..) = calls_at(m, whole.0, whole.1).into_iter().find(last)?;
    let [(pipe, close)] = arguments(m, any)[..] else { return None };
    if m.get(pipe) != Some(&b'|') {
        return None;
    }
    let params = pipe + 1 + m[pipe + 1..close].iter().position(|&c| c == b'|')?;
    if !asks_for_a_color(&norm(&m[pipe + 1..params]), &norm(&m[params + 1..close])) {
        return None;
    }
    // Not `img.pixels[..160].chunks(4)`.
    let picture = without(m, (whole.0, receiver(m, any).1), PIXELS).filter(|&(_, to)| m[to - 1] != b']')?;
    Some(Asked { list: without(m, picture, BYTES).unwrap_or(picture), whole })
}

/// The expression in front of the one of `ends` that `span` ends with.
fn without(m: &[u8], (from, to): Span, ends: &[&str]) -> Option<Span> {
    let at = (from..to).filter(|&at| m[at] == b'.').find(|&at| ends.iter().any(|end| repeats(m, at, end) == Some(to)))?;
    Some(receiver(m, at + 1)).filter(|front| front.0 == from && front.1 > from)
}

/// Whether a closure with the parameter `pattern` and the body `body` asks for a color of a pixel.
fn asks_for_a_color(pattern: &str, body: &str) -> bool {
    let name = pattern.trim_start_matches('&').split(':').next().unwrap_or_default();
    if name.is_empty() || !name.bytes().all(is_ident) || ["!", "||", "|", "{"].iter().any(|other| body.contains(other)) {
        return false;
    }
    let terms = || body.split("&&").map(|term| term.trim_start_matches(['*', '&', '(']));
    if terms().any(|term| term.split_once("==").is_some_and(|(pixel, color)| is_pixel(pixel, name) && is_color(color))) {
        return true;
    }
    // `p[0]`, `p.0[0]` and `p.r()`: the place in `at` is after the name.
    let reads = |channel: &str| {
        body.match_indices(name).any(|(at, _)| {
            let alone = !body[..at].bytes().last().is_some_and(is_ident);
            let rest = &body[at + name.len()..];
            alone && rest.strip_prefix(".0").unwrap_or(rest).starts_with(channel)
        })
    };
    let channels = [["[0]", ".r()"], ["[1]", ".g()"], ["[2]", ".b()"]].iter().filter(|names| names.iter().any(|channel| reads(channel))).count();
    channels > 1 && body.contains(['<', '>'])
}

/// Whether `text` is the pixel `name` as a whole, or its red, green and blue.
fn is_pixel(text: &str, name: &str) -> bool {
    text.strip_prefix(name).is_some_and(|rest| matches!(rest.strip_prefix(".0").unwrap_or(rest), "" | "[..3]"))
}

/// Whether `text` is a color to look for: a list of channels, a color by its name, or a local.
fn is_color(text: &str) -> bool {
    let text = text.trim_start_matches(['*', '&']);
    if text.starts_with('[') {
        return text != "[0,0,0,0]" && text != "[0;4]";
    }
    text.contains("Color32::") && !text.contains("TRANSPARENT") || !text.is_empty() && text.bytes().all(is_ident)
}

#[cfg(test)]
mod tests {
    use super::super::{Ctx, finish, lint_file, touches};

    fn hits(src: &str) -> Vec<super::Hit> {
        lint_file("crates/x/src/tests.rs", src, &Ctx::default()).into_iter().filter(|h| h.rule.id() == "color-presence").collect()
    }

    fn in_test(body: &str) -> usize {
        hits(&format!("#[test]\nfn t() {{\n{body}\n}}\n")).len()
    }

    #[test]
    fn a_check_that_a_picture_has_a_color_is_reported() {
        for body in [
            "let img = open(&png).to_rgba8();\nassert!(img.pixels().any(|p| p.0 == [255, 0, 0, 255]));",
            "assert!(open(&png).to_rgb8().pixels().any(|p| p.0 == [255, 0, 0]), \"red\");",
            "let img = open(&png);\nassert!(img.pixels().any(|pixel| pixel[0] > 200 && pixel[2] < 50));",
            "let img = draw(&d);\nassert!(\n    img.pixels\n        .as_chunks::<4>()\n        .0\n        .iter()\n        .any(|p| p[0] > 200 && p[1] < 60)\n);",
            "let img = draw(&d);\nassert!(img.pixels.chunks(4).any(|p| p[..3] == [255, 0, 0]));",
            "let canvas = draw(&d);\nassert!(ready() && canvas.rgba.chunks_exact(4).any(|p| p[1] > 200 && p[0] < 60));",
            "assert!(image(&stroke).pixels.iter().any(|c| c.g() > 100 && c.r() < 60 && c.b() < 60), \"the stroke shows\");",
            "let img = image(&g);\nassert!(img.pixels.iter().any(|p| *p == Color32::RED));",
            "let img = image(&g);\nassert!(img.pixels.iter().any(|&p| p == red));",
            "let plain = render(r);\nassert!(plain.pixels.iter().any(|p| i32::from(p.b()) > i32::from(p.r()) + 40));",
            // Two colors, each anywhere.
            "let img = open(&png);\nassert!(img.pixels().any(|p| p.0 == red));\nassert!(img.pixels().any(|p| p.0 == teal));",
        ] {
            assert_eq!(in_test(body), body.matches(".any(").count(), "{body}");
        }
    }

    #[test]
    fn a_check_for_any_ink_is_not_reported() {
        for body in [
            "let img = draw(&d);\nassert!(img.pixels.chunks(4).any(|p| p[3] > 0));",
            "let img = draw(&d);\nassert!(img.pixels.chunks(4).any(|p| p[3] > 0 && p[0] < 128));",
            "let img = draw(&d);\nassert!(img.pixels.iter().any(|p| *p != Color32::WHITE));",
            "let img = draw(&d);\nassert!(img.pixels().any(|p| p[0] != p[1]));",
            "let img = draw(&d);\nassert!(img.pixels().any(|p| p.0 == [0, 0, 0, 0]));",
            "let img = draw(&d);\nassert!(img.pixels.iter().any(|p| *p == Color32::TRANSPARENT));",
            "let img = draw(&d);\nassert!(!img.pixels().any(|p| p.0 == [255, 0, 0, 255]));",
            // The paints of paths and swatches, and the bytes of a file.
            "assert!(paths.iter().any(|p| p.color == [255, 255, 255]));",
            "assert!(fills.iter().any(|c| *c == red));",
            "assert!(bytes.windows(4).any(|w| w == magic));",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_test_that_looks_at_the_picture_again_is_not_reported() {
        let asked = "let img = draw(&d);\nassert!(img.pixels.chunks(4).any(|p| p[0] > 200 && p[1] < 60), \"{:?}\", img);";
        assert_eq!(in_test(asked), 1, "the message is not a look");
        for look in ["assert_eq!(img.pixel(20, 30), [255, 0, 0, 255]);", "assert!(restored == img);", "check(&img);"] {
            assert_eq!(in_test(&format!("{asked}\n{look}")), 0, "{look}");
        }
        assert_eq!(in_test(&format!("{asked}\nassert_eq!(other.pixel(20, 30), [255, 0, 0, 255]);")), 1, "another picture");
        assert_eq!(in_test(&format!("for img in all {{\n{}\n}}", asked.split_once('\n').unwrap().1)), 0, "a picture that a loop gives");
        // Some of the pixels.
        let some = "let img = draw(&d);\nassert!(img.pixels.chunks(4).skip(40).take(9).any(|p| p[0] > 200 && p[1] < 60));";
        assert_eq!(in_test(some), 0);
        assert_eq!(in_test("let img = draw(&d);\nassert!(img.pixels[..160].chunks(4).any(|p| p[0] > 200 && p[1] < 60));"), 0);
    }

    #[test]
    fn the_hit_is_the_assertion_and_takes_a_reason() {
        let src = "#[test]\nfn t() {\nlet img = draw();\nassert!(img.pixels().any(|p| p.0 == [255, 0, 0, 255]));\n}\n#[test]\nfn u() {}\n";
        let found = hits(src);
        let shown: Vec<_> = found.iter().map(|h| (h.line, h.test.as_str(), h.note.as_str())).collect();
        assert_eq!(shown, [(4, "t", "this color anywhere in the picture passes this check")]);
        assert!(touches(&found[0], Some(&[3].into())), "a look at a pixel went from the test");
        assert!(!touches(&found[0], Some(&[7].into())), "another test");
        let failed = finish(&found, 0, 1, "main").unwrap_err();
        assert!(failed.contains("color-presence") && failed.contains("get_pixel"), "{failed}");
        let allowed = src.replace("assert!", "// test-lint: allow color-presence the sprinkles are at random places\nassert!");
        assert_ne!(src, allowed);
        assert!(hits(&allowed).is_empty());
    }
}
