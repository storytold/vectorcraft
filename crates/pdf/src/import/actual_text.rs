//! Bounded ownership of authored replacement text (ISO 32000-1, 14.9.4).

use super::builder::glyph_run;
use super::state::{Builder, HeldStroke};
use super::{Affine, Look, Paint, Placement, Shape, StrokeProps, TextLine, Upright};
use crate::import_text::TextContent;
use vectorcraft_text::FileGlyph;

/// Only one replacement is retained: the outermost owner, even after it is consumed.
/// Depth is counted separately so ignored deep tags still unwind to the right owner.
#[derive(Default)]
pub(super) struct ActualText {
    depth: usize,
    owner: Option<usize>,
    pending: Option<String>,
    /// The owner's replacement is empty: its content has no text, so its glyphs stay art
    /// ([`Self::textless`], #6971).
    empty: bool,
    /// The owner's replacement, kept after its glyph takes it, for [`Self::draws`].
    replacement: String,
    /// The byte offset just past the replacement's last non-whitespace character, or zero if it has
    /// none: characters before it are still to be drawn while [`Self::drawn`] is below it.
    non_whitespace_end: usize,
    /// How far into [`Self::replacement`] (in bytes) the span's glyphs have drawn.
    drawn: usize,
    /// How many characters the matching scan has consumed, including skipped whitespace.
    drawn_chars: usize,
    /// A painted glyph with ink in the owner's span did not match the replacement.
    mismatched: bool,
    /// The owner's span has a painted glyph in a font kept with the document.
    kept: bool,
}

impl ActualText {
    pub(super) fn begin(&mut self) {
        self.depth = self.depth.saturating_add(1);
    }

    /// `true`: the owner's span ended.
    pub(super) fn end(&mut self) -> bool {
        let ended = self.owner == Some(self.depth);
        if ended {
            self.owner = None;
            self.pending = None;
            self.empty = false;
            self.replacement.clear();
            self.non_whitespace_end = 0;
            self.drawn = 0;
            self.drawn_chars = 0;
            self.mismatched = false;
            self.kept = false;
        }
        self.depth = self.depth.saturating_sub(1);
        ended
    }

    pub(super) fn active(&self) -> bool {
        self.owner.is_some()
    }

    /// Inside a span whose replacement text is empty: the glyphs there are no text, but they
    /// still draw, so they come in as outlines rather than as type with no characters (#6971).
    pub(super) fn textless(&self) -> bool {
        self.owner.is_some() && self.empty
    }

    pub(super) fn set(&mut self, bytes: &[u8]) -> bool {
        if self.active() {
            return true;
        }
        // Bound before decoding: at most 64 KiB encoded / 192 KiB UTF-8, and no
        // allocation per nested tag. Oversized/deep replacements use ordinary mappings.
        if self.depth == 0 || self.depth > 128 || bytes.len() > 64 * 1024 {
            return false;
        }
        let text = crate::import_scan::text_string(bytes);
        self.owner = Some(self.depth);
        self.empty = text.is_empty();
        self.replacement.clone_from(&text);
        self.non_whitespace_end = text.trim_end().len();
        self.drawn = 0;
        self.drawn_chars = 0;
        self.mismatched = false;
        self.kept = false;
        self.pending = Some(text);
        true
    }

    /// Note a blank painted glyph in a kept font without advancing or mismatching the replacement.
    pub(super) fn note_blank(&mut self) {
        self.kept = true;
    }

    /// Match a painted glyph with ink in a font kept with the document. Its own characters are
    /// `own`, and the font draws the replacement's characters with the glyphs it holds.
    /// `true`: `own` are the replacement's next characters (after whitespace no glyph draws), so
    /// the kept font draws this glyph for them. A glyph mismatches if the replacement names other
    /// characters (#13142) or the glyph names none. It and all later glyphs of the span return `false`.
    pub(super) fn draws(&mut self, own: &str) -> bool {
        if self.mismatched {
            return false;
        }
        self.kept = true;
        if own.is_empty() {
            self.mismatched = true;
            return false;
        }
        let rest = self.replacement.get(self.drawn..).unwrap_or_default();
        // Try to match at the current position before skipping undrawn whitespace.
        let next = if rest.starts_with(own) { rest } else { rest.trim_start() };
        if !next.starts_with(own) {
            self.mismatched = true;
            return false;
        }
        let consumed = rest.len() - next.len() + own.len();
        self.drawn += consumed;
        self.drawn_chars += rest[..consumed].chars().count();
        true
    }

    /// The owner's span drew glyphs in a font kept with the document, and its replacement still
    /// names characters beyond those its glyphs drew ([`Self::draws`]): a line that ends now holds
    /// characters the kept font would draw though the file did not draw them there.
    /// Returns `false` after a mismatch, since the caller marks that glyph's line and later
    /// lines with painted glyphs with ink as conflicting through [`Self::draws`].
    pub(super) fn undrawn(&self) -> bool {
        self.active() && self.kept && !self.mismatched && self.drawn < self.non_whitespace_end
    }

    /// The owner's span is ending while [`Self::undrawn`].
    pub(super) fn ends_undrawn(&self) -> bool {
        self.owner == Some(self.depth) && self.undrawn()
    }
}

/// What [`Builder::actual_glyph`] needs of a glyph in a span beyond its placement and look.
pub(super) struct ActualGlyph<'a> {
    /// The characters the glyph itself stands for (its ToUnicode mapping or font program), which
    /// may be empty.
    pub(super) own: &'a str,
    /// Its paint and stroke when it is kept as an outline, as for [`Builder::keep_glyph`].
    /// `None` for an invisible glyph, which does not take part in replacement matching.
    pub(super) drawn: Option<(Paint, Option<StrokeProps>)>,
    /// The stroke scale, as for [`Builder::keep_glyph`].
    pub(super) scale: f64,
    /// Whether it overprints, as for [`Builder::keep_glyph`].
    pub(super) overprint: bool,
    /// Set vertically, as the caller decided: placed upright and not kept as an outline.
    pub(super) upright: bool,
}

impl Builder<'_> {
    /// The authored path never enters ordinary visual glyph reordering. The font was matched
    /// against the glyph's original Unicode (`own`), not against this replacement's characters.
    /// Like any other glyph, it is kept as the outline its line may come in as (`drawn`, `scale`
    /// and `overprint` as for [`Builder::keep_glyph`]). A painted glyph goes into a font kept with
    /// the document under `own` if it names one character, even when the replacement names another.
    /// Only painted glyphs with ink take part in matching the replacement. A mismatch makes the
    /// line come in as outlines (#13142).
    pub(super) fn actual_glyph(
        &mut self,
        o: &craft::pdf::interpret::font::OutlineGlyph,
        m: Affine,
        at: Placement,
        look: Look,
        opacity: f32,
        glyph: ActualGlyph<'_>,
    ) -> bool {
        let ActualGlyph { own, drawn, scale, overprint, upright } = glyph;
        let key = o.font_cache_key();
        let width = o.advance_width().filter(|w| w.is_finite());
        let vx = upright.then(|| self.fonts.get(&key).and_then(|f| f.vertical.as_ref()).map_or(500.0, |v| v.centre(o.glyph_id().to_u32())));
        // A fill and stroke callback for the same glyph consumes its text only once: the stroke
        // goes over the glyph of the span filled, matched as the stroke pass ends as any other
        // (`Builder::hold_stroke`), on a line the operator's kerning finished too.
        let stroking = look.fill.is_none() && look.stroke.is_some();
        if let Some(stroke) = &look.stroke
            && stroking
        {
            let h = HeldStroke {
                font: key,
                at,
                opacity,
                text: String::new(),
                stroke: stroke.clone(),
                overprint: look.overprint_stroke,
                glyph: if vx.is_none() { glyph_run(o, m, drawn.clone(), opacity, scale, overprint) } else { None },
                actual: true,
                first: (0, 0),
            };
            if self.hold_stroke(h) {
                return true;
            }
        }
        self.flush_glyphs();
        // Stroked type of its own ends the stroke pass of the glyphs filled before it.
        if stroking {
            self.end_fills();
        }
        let advance = width.map_or(at.size * 0.5, |w| w as f64 / 1000.0 * at.size * at.h_scale / 100.0);
        let top = vx.map(|vx| Upright { top: m * kurbo::Point::new(vx, 880.0) });
        // Keep pending until placement succeeds, including across a line flush.
        let pending = self.actual.pending.take();
        let content = match pending.as_deref() {
            Some(text) if !text.is_empty() => TextContent::Actual(text),
            _ => TextContent::Pen,
        };
        let place = |line: &mut TextLine| match top {
            Some(top) => line.push_upright_content(&look, at, opacity, top, content),
            None => line.push_content(&look, at, opacity, advance, content),
        };
        if !self.text.as_mut().is_some_and(place) {
            // The parked line still holds replacement characters its glyphs haven't drawn (#13142).
            if self.actual.undrawn()
                && let Some(line) = &mut self.text
                && line.file_font
            {
                line.file_conflict = true;
            }
            self.park_text(!stroking);
            let mut line = TextLine::new(at, opacity);
            if !place(&mut line) {
                self.actual.pending = pending;
                return false;
            }
            self.text = Some(line);
        }
        let outline = o.outline();
        // A font the file carries for a family that isn't available draws the replacement's
        // characters with the glyphs gathered for them: the line keeps this glyph only where the
        // replacement names its own characters and the font holds this glyph for them.
        if let Some(font) = self.file_font(key, o, &look) {
            if let Some(line) = &mut self.text {
                line.file_font = true;
            }
            if drawn.is_some() {
                let mut conflict = false;
                let mut chars = own.chars();
                match (chars.next(), chars.next()) {
                    (Some(ch), None) => {
                        let advance = match vx {
                            Some(vx) => 2.0 * vx,
                            None => width.map_or(500.0, f64::from),
                        };
                        if self.file_glyphs.wants(font, ch) {
                            self.file_glyphs.add(font, FileGlyph { ch, outline: outline.clone(), advance });
                        } else {
                            conflict = self.file_glyphs.conflicts(font, ch, &outline, advance);
                        }
                    }
                    (_, Some(_)) => conflict = !outline.elements().is_empty(),
                    (None, None) => {}
                }
                let matched = if outline.elements().is_empty() {
                    self.actual.note_blank();
                    false
                } else {
                    let matched = self.actual.draws(own);
                    conflict |= !matched;
                    matched
                };
                if let Some(line) = &mut self.text {
                    line.file_conflict |= conflict;
                    if vx.is_none() && matched && !conflict {
                        line.record_actual_slot(self.actual.drawn_chars - 1, advance);
                    }
                }
            }
        }
        if vx.is_none() {
            self.keep_glyph(o, m, drawn, opacity, scale, overprint);
        }
        let mut ink = outline;
        if let Some(line) = &mut self.text
            && !ink.elements().is_empty()
        {
            ink.apply_affine(m);
            line.ink.push(ink.bounding_box());
        }
        true
    }

    /// A Type 3 glyph under an active ActualText span.
    pub(super) fn actual_type3_glyph(&mut self, key: u128, at: Placement, look: Look, opacity: f32, advance: f64) -> bool {
        self.flush_glyphs();
        self.flush_type3();
        if let (Some(stroke), Some(line)) = (&look.stroke, &mut self.text)
            && look.fill.is_none()
            && line.stroke_actual(key, at, stroke.clone(), look.overprint_stroke)
        {
            return true;
        }
        let pending = self.actual.pending.take();
        let content = match pending.as_deref() {
            Some(text) if !text.is_empty() => TextContent::Actual(text),
            _ => TextContent::Pen,
        };
        let place = |line: &mut TextLine| line.push_content(&look, at, opacity, advance, content);
        if !self.text.as_mut().is_some_and(place) {
            self.flush_text();
            let mut line = TextLine::new(at, opacity);
            if !place(&mut line) {
                self.actual.pending = pending;
                return false;
            }
            self.text = Some(line);
        }
        if let Some(line) = &mut self.text {
            line.has_type3 = true;
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::ActualText;

    /// A span with `replacement` as its ActualText, open.
    fn span(replacement: &[u8]) -> ActualText {
        let mut a = ActualText::default();
        a.begin();
        assert!(a.set(replacement));
        a
    }

    /// Glyphs draw the replacement in order, past whitespace no glyph draws, a ligature's
    /// characters at once. A glyph for another character or for none makes the span mismatch.
    #[test]
    fn glyphs_draw_the_replacement_in_order() {
        let mut a = span(b"fi x");
        assert!(a.draws("fi"));
        assert!(a.draws("x"));
        assert!(!a.ends_undrawn());

        let mut a = span(b"a b");
        assert!(a.draws("a"));
        assert!(a.draws(" "), "a space glyph draws the space");
        assert!(a.draws("b"));
        assert!(!a.ends_undrawn());

        let mut a = span(b"abc");
        assert!(!a.draws("A"), "a capital for a lowercase letter");
        assert!(!a.draws("a"), "a later glyph of a mismatched span does not match");
        assert!(!a.undrawn());

        let mut a = span(b"abc");
        assert!(!a.draws(""), "a glyph naming no character");
        assert!(!a.draws("a"), "a later glyph of a mismatched span does not match");
        assert!(!a.undrawn());
    }

    /// The span ends with characters no glyph drew only when a glyph went into a kept font; spaces
    /// left over draw nothing.
    #[test]
    fn a_span_ends_undrawn_only_with_characters_left() {
        let mut a = span(b"ab");
        assert!(!a.ends_undrawn(), "no glyph in a kept font");
        assert!(a.draws("a"));
        assert!(a.undrawn(), "a line ending now shows the undrawn `b`");
        assert!(a.ends_undrawn());
        a.begin();
        assert!(a.undrawn() && !a.ends_undrawn(), "a tag nested in the span is not the span ending");
        assert!(!a.end());
        assert!(a.end());
        assert!(!a.ends_undrawn(), "the span is over");

        let mut a = span(b"a ");
        assert!(a.draws("a"));
        assert!(!a.ends_undrawn());
    }

    /// A blank glyph (a space) draws none of the replacement: a letter it stands under is still
    /// undrawn when the span ends, while a space is not.
    #[test]
    fn a_blank_kept_glyph_leaves_replacement_ink_undrawn() {
        let mut a = span(b"a");
        a.note_blank();
        assert!(a.undrawn());
        assert!(a.ends_undrawn());

        let mut a = span(b" ");
        a.note_blank();
        assert!(!a.undrawn());
        assert!(!a.ends_undrawn());
    }
}
