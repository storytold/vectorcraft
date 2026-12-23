//! Type in a script whose letters reorder and join as they are set (#5235). A PDF draws such text
//! as glyphs already shaped: a vowel sign before the consonant it follows in reading order, a
//! conjunct as one glyph that the file may not name, a mark placed over its base. Read glyph by
//! glyph, the characters don't always make the text that was set, and type made from them draws
//! other glyphs in other places. A line of such type is therefore set again and compared with what
//! the file drew. One that would look different is put in reading order
//! ([`crate::import_text::in_reading_order`]) and compared again, and keeps the file's glyphs as
//! outlines if that looks different too. A line containing Arabic or Hebrew bypasses this visual
//! fallback to keep its text editable.

use kurbo::{Rect, Shape};
use unicode_script::{Script, UnicodeScript};
use vectorcraft_doc::TextObject;

/// Compare lines in the existing Brahmic range and in Thai, Lao, Tibetan, Myanmar, Khmer and
/// Mongolian with the glyphs the PDF drew. The fallback acts on an entire line, so Arabic and
/// Hebrew also keep mixed lines editable. Other RTL scripts retain their existing policy.
pub(super) fn reshapes(text: &str) -> bool {
    let mut check = false;
    for c in text.chars() {
        match c.script() {
            Script::Arabic | Script::Hebrew => return false,
            Script::Thai | Script::Lao | Script::Tibetan | Script::Myanmar | Script::Khmer | Script::Mongolian => check = true,
            _ => check |= ('\u{0900}'..='\u{0DFF}').contains(&c),
        }
    }
    check
}

/// Would type `t` draw its glyphs where the file drew them (`ink`: each glyph's ink box in
/// document space)? As many glyphs with ink, each within 3 % of the type's size of one of the
/// file's.
pub(super) fn draws_as(t: &TextObject, ink: &[Rect]) -> bool {
    let laid = vectorcraft_text::layout(vectorcraft_text::FontDb::global(), t);
    let mut set: Vec<Rect> =
        laid.glyphs.iter().filter(|g| !g.outline.elements().is_empty()).map(|g| (t.xf * g.outline.clone()).bounding_box()).collect();
    if set.len() != ink.len() {
        return false;
    }
    let size = t.runs.iter().map(|r| r.style.size).fold(0.0, f64::max);
    let tol = size * 0.03;
    if !tol.is_finite() || set.iter().chain(ink).any(|r| !(r.x0.is_finite() && r.y0.is_finite() && r.x1.is_finite() && r.y1.is_finite())) {
        return false;
    }
    set.sort_by(|a, b| a.x0.total_cmp(&b.x0));
    in_same_places(&set, ink, tol)
}

/// The most boxes [`in_same_places`] looks at. A file can draw all the glyphs of a line in one place,
/// where each glyph looks at every box the ones before it took. A line that needs more keeps the
/// file's glyphs.
const MAX_LOOKS: usize = 1 << 22;

/// Whether each box of `ink` has a box of `set`, sorted by left edge, of its own within `tol`.
fn in_same_places(set: &[Rect], ink: &[Rect], tol: f64) -> bool {
    let mut used = vec![false; set.len()];
    let mut looks = 0;
    // Each of the file's glyphs takes one the type draws in its place: looked for among those
    // whose left edge is as near.
    ink.iter().all(|r| {
        let from = set.partition_point(|s| s.x0 < r.x0 - tol);
        for (s, used) in set.iter().skip(from).zip(used.iter_mut().skip(from)) {
            looks += 1;
            if s.x0 > r.x0 + tol || looks > MAX_LOOKS {
                return false;
            }
            if !*used && (s.y0 - r.y0).abs() <= tol && (s.x1 - r.x1).abs() <= tol && (s.y1 - r.y1).abs() <= tol {
                *used = true;
                return true;
            }
        }
        false
    })
}

#[cfg(test)]
mod tests {
    use kurbo::Rect;

    use super::{in_same_places, reshapes};

    /// Glyphs all drawn in one place are matched one to one, up to the number that takes more looks
    /// than one line gets.
    #[test]
    fn a_line_of_glyphs_in_one_place_is_compared_up_to_a_limit() {
        let glyphs = |n: usize| vec![Rect::new(0.0, 0.0, 10.0, 10.0); n];
        assert!(in_same_places(&glyphs(1_000), &glyphs(1_000), 0.3));
        assert!(!in_same_places(&glyphs(1_000), &glyphs(1_001), 0.3), "each takes a box of its own");
        // 3,000 glyphs take 3,000 * 3,001 / 2 looks.
        assert!(!in_same_places(&glyphs(3_000), &glyphs(3_000), 0.3));
    }

    #[test]
    fn only_the_supported_complex_scripts_get_the_visual_fallback() {
        for text in ["क", "ก", "ກ", "ཀ", "က", "ក", "ᠠ"] {
            assert!(reshapes(text), "check {text}");
        }
        for text in ["Latin", "ܐ", "ހ", "ߊ", "ب", "ש", "\u{FB1D}", "\u{FE91}", "क ب", "ג က"] {
            assert!(!reshapes(text), "keep {text} editable");
        }
    }
}
