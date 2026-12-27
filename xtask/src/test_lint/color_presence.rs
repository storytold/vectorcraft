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
//! - A closure that asks for any ink, such as `p[3] > 0`, `*p != WHITE` or an upper limit on each channel, or
//!   for one channel.
//! - A test that also asserts that no pixel of another picture has the color.
//! - A test that uses the picture for anything else, because that can check the place: it reads a pixel or
//!   the size, compares it with another picture, gives it to other code (also a `&mut` that draws into it),
//!   or goes on using the value whose method drew it (`s` in `s.render()`).
//! - Pixels that a range, a `filter`, a `skip` or a `take` selects.
//! - An `.any(…)` over the paints of a list of paths or swatches, where the color can be the whole claim.
//! - A closure passed by name, a picture that a loop, a pattern or a parameter gives, and an assertion in a
//!   function that the test calls.

use super::empty_maximum::call_end;
use super::fill_presence::{Asked, only_asked, repeats};
use super::flow::{Span, arguments, receiver, unborrowed};
use super::{File, Hit, Rule, calls_at, contains, is_ident, norm, words};

/// How a test reaches every pixel of a picture. Other lists of numbers have `chunks(4)` as well.
const PIXELS: &[&str] = &[
    ".pixels()",
    ".pixels.iter()",
    ".pixels.as_chunks::<4>().0.iter()",
    ".pixels.chunks_exact(4)",
    ".pixels.chunks(4)",
    ".rgba.as_chunks::<4>().0.iter()",
    ".rgba.chunks_exact(4)",
    ".rgba.chunks(4)",
];

pub(super) fn hits(file: &File) -> Vec<Hit> {
    let m = &file.m;
    if words(m, b"any", 0, m.len()).is_empty() || !contains(m, b"pixels") && !contains(m, b"rgba") {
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
    let end = receiver(m, any).1;
    let at = (whole.0..end).filter(|&at| m[at] == b'.').find(|&at| PIXELS.iter().any(|pixels| repeats(m, at, pixels) == Some(end)))?;
    let list = receiver(m, at + 1);
    (list.0 == whole.0 && list.1 > list.0).then_some(Asked { list, whole })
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
    let (mut limited, mut dark) = ([false; 3], true);
    for term in terms().filter(|term| !term.contains("abs_diff")) {
        // `p[0]`, `p.0[0]` and `p.r()` in the term.
        let reads = |channel: &str| {
            term.match_indices(name).any(|(at, _)| {
                let alone = !term[..at].bytes().last().is_some_and(is_ident);
                let rest = &term[at + name.len()..];
                alone && rest.strip_prefix(".0").unwrap_or(rest).starts_with(channel)
            })
        };
        let read = [["[0]", ".r()"], ["[1]", ".g()"], ["[2]", ".b()"]].map(|names| names.iter().any(|channel| reads(channel)));
        let several = read.iter().filter(|&&read| read).count() > 1;
        // `p[0] == p[1]` is a gray.
        let level = term.split_once("==").map(|(_, level)| level.starts_with(|c: char| c.is_ascii_digit()));
        if !level.unwrap_or(term.contains(['<', '>'])) || several && level.is_some() {
            continue;
        }
        // Dark ink has an upper limit on each channel.
        dark &= !several && level.is_none() && term.contains('<') || !read.contains(&true);
        limited = std::array::from_fn(|i| limited[i] || read[i]);
    }
    !dark && limited.iter().filter(|&&limited| limited).count() > 1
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
    // Not `v == 255`, which asks for a byte.
    let local = text.bytes().all(is_ident) && text.starts_with(|c: char| !c.is_ascii_digit());
    text.contains("Color32::") && !text.contains("TRANSPARENT") || local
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
            "let img = open(&png);\nassert!(img.pixels().any(|p| p[0] == 255 && p[1] == 0 && p[2] == 0));",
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
            "let img = draw(&d);\nassert!(img.pixels().any(|p| p[0] == p[1] && p[3] == 255));",
            "let img = draw(&d);\nassert!(img.pixels().any(|p| p[0].abs_diff(p[1]) > 8));",
            "let img = draw(&d);\nassert!(img.pixels().any(|p| p[0] < 128 && p[1] < 128 && p[2] < 128 && p[3] > 0));",
            // One byte of a picture that is a list of bytes.
            "let img = draw(&d);\nassert!(img.pixels.iter().any(|&v| v == 255));",
            "let img = draw(&d);\nassert!(img.pixels().any(|p| p.0 == [0, 0, 0, 0]));",
            "let img = draw(&d);\nassert!(img.pixels.iter().any(|p| *p == Color32::TRANSPARENT));",
            "let img = draw(&d);\nassert!(!img.pixels().any(|p| p.0 == [255, 0, 0, 255]));",
            // The paints of paths and swatches, and the bytes of a file.
            "assert!(paths.iter().any(|p| p.color == [255, 255, 255]));",
            "assert!(fills.iter().any(|c| *c == red));",
            "assert!(bytes.windows(4).any(|w| w == magic));",
            "assert!(bytes.chunks(4).any(|w| w == magic));",
            "assert!(coords.chunks_exact(4).any(|r| r[0] > 10.0 && r[1] < 5.0));",
            // The red goes away.
            "assert!(png(&mut s).pixels().any(|p| p.0 == red));\nhide(&mut s);\nassert!(!png(&mut s).pixels().any(|p| p.0 == red));",
            "let corner = crop_imm(&img, 10, 10, 5, 5).to_image();\nassert!(corner.pixels().any(|p| p.0 == [255, 0, 0, 255]));",
            "let (mut s, id) = fixture();\nassert!(s.picture().pixels().any(|p| p.0 == [255, 0, 0, 255]));",
        ] {
            assert_eq!(in_test(body), 0, "{body}");
        }
    }

    #[test]
    fn a_test_that_looks_at_the_picture_again_is_not_reported() {
        let asked = "let img = draw(&d);\nassert!(img.pixels.chunks(4).any(|p| p[0] > 200 && p[1] < 60), \"{:?}\", img);";
        assert_eq!(in_test(asked), 1, "the message is not a look");
        for look in ["assert_eq!(img.pixel(20, 30), [255, 0, 0, 255]);", "assert!(restored == img);", "check(&img);", "wide(img.width());"] {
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
