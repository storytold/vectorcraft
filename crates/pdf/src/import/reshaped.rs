//! Type in a script whose letters reorder and join as they are set (#5235). A PDF draws such text
//! as glyphs already shaped: a vowel sign before the consonant it follows in reading order, a
//! conjunct as one glyph that the file may not name, a mark placed over its base. Read glyph by
//! glyph, the characters don't always make the text that was set, and type made from them draws
//! other glyphs in other places. A line of such type is therefore set again and compared with what
//! the file drew. One whose characters are not in reading order is put in it
//! ([`crate::import_text::in_reading_order`]) and compared, and keeps the file's glyphs as outlines
//! if that looks different or a sign has no letter it certainly belongs to. A line containing Arabic
//! or Hebrew bypasses this visual fallback to keep its text editable.
//!
//! A line in a font the file carries for a family that isn't available is compared in the font kept
//! for it, which is built from the glyphs of every page. When a line of the first reading would look
//! as the file drew it in the kept fonts, the pages are read again with them ([`CarriedType`]).

use std::collections::{HashMap, HashSet};
use std::sync::PoisonError;

use kurbo::{Rect, Shape};
use unicode_script::{Script, UnicodeScript};
use vectorcraft_doc::{ImageBlob, TextKind, TextObject, cancel};
use vectorcraft_text::FontDb;

use super::builder::paint_stops;
use super::state::Builder;
use crate::import_text::{LineFacts, Spacing, in_kept_fonts, in_reading_order};

/// The budget for lines held for comparison in the kept fonts. Text bytes, glyphs, and gradient
/// stops count one each, and each text run adds [`CARRIED_RUN`].
const MAX_CARRIED: usize = 1 << 18;
/// What a run of type held counts for besides its text.
const CARRIED_RUN: usize = 16;

/// The key of the font kept for each family and style.
type FontKeys = HashMap<(String, String), String>;

/// The fonts kept for families that aren't available, with their blobs.
pub(super) struct KeptFonts {
    keys: FontKeys,
    blobs: HashMap<String, ImageBlob>,
    /// The keys of those that type drawn as the file did is set in.
    used: HashSet<String>,
}

/// What a reading of the pages knows of the lines in such fonts.
#[derive(Default)]
pub(super) struct CarriedType {
    /// The kept fonts, while the pages are read with them.
    pub(super) fonts: Option<KeptFonts>,
    /// Without them: the lines that came in as outlines, to compare once the fonts are built.
    lines: Vec<CarriedLine>,
    /// How much of [`MAX_CARRIED`] those lines take.
    held: usize,
}

/// A line in a font the file carries, as [`TextLine::finish`](super::TextLine::finish) gives it.
struct CarriedLine {
    text: TextObject,
    spacing: Spacing,
    ink: Vec<Rect>,
}

/// What [`MAX_CARRIED`] counts of the line.
fn carried_size(text: &TextObject, spacing: &Spacing, ink: &[Rect]) -> usize {
    let size = text.runs.iter().fold(ink.len(), |size, run| size.saturating_add(CARRIED_RUN).saturating_add(run.text.len()));
    text.runs
        .iter()
        .chain(&spacing.runs)
        .fold(size, |size, run| size.saturating_add(paint_stops(&run.style.fill)).saturating_add(paint_stops(&run.style.stroke)))
}

impl KeptFonts {
    /// Type `text` in these fonts, in reading order, when it draws the glyphs `ink` where the file does.
    /// Records the fonts such lines use.
    fn set(&mut self, text: &TextObject, spacing: &Spacing, ink: &[Rect]) -> Option<TextObject> {
        let text = in_kept_fonts(text, spacing, &self.keys, &self.blobs).filter(|set| draws_as(set, ink))?;
        for font in text.file_fonts_in_use() {
            if !self.used.contains(&font.key) {
                self.used.insert(font.key.clone());
            }
        }
        Some(text)
    }

    /// Release faces that no matching line uses.
    fn release_unused(&mut self) {
        for (key, blob) in &mut self.blobs {
            if !self.used.contains(key) {
                *blob.file_font.get_mut().unwrap_or_else(PoisonError::into_inner) = None;
            }
        }
    }
}

impl Builder<'_> {
    /// The type that draws a line of type that reshapes as the file drew it: `t`, or `t` in reading
    /// order. `None`: the line keeps the file's glyphs as outlines. `stroked`: strokes over it come
    /// in as type of their own, with its characters as the file draws them.
    pub(super) fn reshaped_line(
        &mut self,
        t: &TextObject,
        as_drawn: Option<Box<Spacing>>,
        facts: &mut LineFacts,
        stroked: bool,
    ) -> Option<TextObject> {
        if let Some(spacing) = facts.respace.as_deref().filter(|_| !stroked)
            && let Some(fonts) = &mut self.carried.fonts
            && let Some(set) = fonts.set(t, spacing, &facts.ink)
        {
            // It is spaced in the font it keeps.
            facts.respace = None;
            return Some(set);
        }
        let spacing = as_drawn.as_deref().or(facts.respace.as_deref());
        let in_order = spacing.is_none_or(Spacing::in_reading_order);
        let after_letters = spacing.is_none_or(Spacing::signs_follow_letters);
        if in_order && draws_as(t, &facts.ink) {
            return Some(t.clone());
        }
        // The characters may be the text's in another order: the one the glyphs are read in.
        let point = !t.vertical && matches!(t.kind, TextKind::Point);
        if let Some(read) = as_drawn.filter(|_| point).and_then(|s| in_reading_order(t, *s))
            && draws_as(&read, &facts.ink)
        {
            return Some(read);
        }
        // Type leaves a sign after its letter in a font that does not reorder its script, and where
        // the two differ in look. A sign with no letter before it is not in reading order.
        if !in_order && after_letters && draws_as(t, &facts.ink) {
            return Some(t.clone());
        }
        if let Some(spacing) = facts.respace.as_deref().filter(|_| !stroked)
            && self.carried.fonts.is_none()
            && self.carried.held < MAX_CARRIED
        {
            let size = carried_size(t, spacing, &facts.ink);
            if size <= MAX_CARRIED - self.carried.held {
                self.carried.held += size;
                self.carried.lines.push(CarriedLine { text: t.clone(), spacing: spacing.clone(), ink: facts.ink.clone() });
            }
        }
        None
    }

    /// Keep the fonts the file carries among the images, once every page is read. `Err`: a line that
    /// came in as outlines draws as the file does in them and there is enough budget to read the
    /// pages again with these fonts.
    pub(super) fn keep_fonts(&mut self) -> Result<FontKeys, Box<KeptFonts>> {
        if let Some(mut fonts) = self.carried.fonts.take() {
            fonts.release_unused();
            self.images.extend(fonts.blobs);
            return Ok(fonts.keys);
        }
        let keys = std::mem::take(&mut self.file_glyphs).keep(&mut self.images);
        if !self.can_read_again() {
            return Ok(keys);
        }
        self.fonts_to_read_with(&keys).map_or(Ok(keys), |fonts| Err(Box::new(fonts)))
    }

    /// The fonts of `keys`, whose blobs are among the images, when a line held draws as the file does
    /// in them and all their faces fit at once.
    fn fonts_to_read_with(&mut self, keys: &FontKeys) -> Option<KeptFonts> {
        let lines = std::mem::take(&mut self.carried.lines);
        if lines.is_empty() || keys.is_empty() || !FontDb::global().has_room_for_file_fonts(keys.len()) {
            return None;
        }
        let blobs = keys.values().filter_map(|key| Some((key.clone(), self.images.get(key)?.clone()))).collect();
        let mut fonts = KeptFonts { keys: keys.clone(), blobs, used: HashSet::new() };
        // A canceled import stops at its next check.
        let drawn = |line: &CarriedLine| fonts.set(&line.text, &line.spacing, &line.ink).is_some();
        let matched = lines.iter().take_while(|_| !cancel::is_cancelled()).any(drawn);
        fonts.release_unused();
        matched.then_some(fonts)
    }
}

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
    let laid = vectorcraft_text::layout(FontDb::global(), t);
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
