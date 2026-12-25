//! Bounded ownership of authored replacement text (ISO 32000-1, 14.9.4).

use super::builder::glyph_run;
use super::state::{Builder, HeldStroke};
use super::{Affine, Look, Paint, Placement, StrokeProps, TextLine, Upright};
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
    /// [`Self::drawn`] in characters, counted as glyphs match.
    drawn_chars: usize,
    /// A painted glyph with ink in the owner's span did not match the replacement.
    mismatched: bool,
    /// The owner's span has a painted glyph in a font kept with the document.
    kept: bool,
    /// A glyph of the owner's span started a line after the one its replacement went to, so the
    /// open line holds glyphs whose characters are on an earlier line ([`Self::continued`]).
    continued: bool,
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
            self.continued = false;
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
        self.continued = false;
        self.pending = Some(text);
        true
    }

    /// The open line holds glyphs of the owner's span whose replacement went to an earlier line:
    /// type on this line can't show them, since their characters are on that line.
    pub(super) fn continued(&self) -> bool {
        self.active() && self.continued
    }

    /// A glyph of the owner's span was placed: `replacement` when it took the replacement,
    /// `started` when it started a line. A glyph after the replacement that starts a line goes on
    /// past the line the replacement went to ([`Self::continued`]).
    pub(super) fn placed(&mut self, replacement: bool, started: bool) {
        if replacement {
            self.continued = false;
        } else if started {
            self.continued = true;
        }
    }

    /// Note a blank painted glyph in a kept font without advancing or mismatching the replacement.
    pub(super) fn note_blank(&mut self) {
        self.kept = true;
    }

    /// Match a painted glyph with ink in a font kept with the document. Its own characters are
    /// `own`, and the font draws the replacement's characters with the glyphs it holds.
    /// `Some`: `own` are the replacement's next characters (after whitespace no glyph draws), so
    /// the kept font draws this glyph for them; the value is the index (in characters) of the
    /// first of them in the replacement. A glyph mismatches if the replacement names other
    /// characters (#13142) or the glyph names none. It and all later glyphs of the span return `None`.
    pub(super) fn draws(&mut self, own: &str) -> Option<usize> {
        if self.mismatched {
            return None;
        }
        self.kept = true;
        if own.is_empty() {
            self.mismatched = true;
            return None;
        }
        let rest = self.replacement.get(self.drawn..).unwrap_or_default();
        // Try to match at the current position before skipping undrawn whitespace.
        let next = if rest.starts_with(own) { rest } else { rest.trim_start() };
        if !next.starts_with(own) {
            self.mismatched = true;
            return None;
        }
        let skipped = rest.len() - next.len();
        let start = self.drawn_chars + rest.get(..skipped).unwrap_or_default().chars().count();
        self.drawn += skipped + own.len();
        self.drawn_chars = start + own.chars().count();
        Some(start)
    }

    /// The owner's span drew glyphs in a font kept with the document, and its replacement still
    /// names characters beyond those its glyphs drew ([`Self::draws`]): a line that ends now holds
    /// characters the kept font would draw though the file did not draw them there.
    /// Returns `false` after a mismatch, since the caller marks that glyph's line and later
    /// lines with painted glyphs with ink as conflicting through [`Self::draws`], and on a line
    /// after the replacement's ([`Self::continued`]), which holds none of its characters.
    pub(super) fn undrawn(&self) -> bool {
        self.active() && self.kept && !self.mismatched && !self.continued && self.drawn < self.non_whitespace_end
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
    /// Whether the file places the glyph upright in a vertical column.
    pub(super) upright: bool,
}

impl Builder<'_> {
    /// The authored path never enters ordinary visual glyph reordering. The font was matched
    /// against the glyph's original Unicode (`own`), not against this replacement's characters.
    /// Like any other glyph, it is kept as the outline its line may come in as (`drawn`, `scale`
    /// and `overprint` as for [`Builder::keep_glyph`]). A painted glyph goes into a font kept with
    /// the document under `own` if it names one character, even when the replacement names another.
    /// Only painted glyphs with ink take part in matching the replacement. A mismatch makes the
    /// line come in as outlines (#13142), and so does a painted glyph with ink on a line after the
    /// one the replacement went to. A matched glyph on the replacement's line marks where the file
    /// put the replacement's characters it draws.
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
                glyph: glyph_run(o, m, drawn.clone(), opacity, scale, overprint, self.glyph_text(opacity)),
                actual: true,
                first: (0, 0),
            };
            if self.hold_stroke(h) {
                return true;
            }
        }
        self.settle_strokes();
        self.glyphs.close();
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
        let pen = matches!(content, TextContent::Pen);
        let place = |line: &mut TextLine| match top {
            Some(top) => line.push_upright_content(&look, at, opacity, top, content),
            None => line.push_content(&look, at, opacity, advance, content),
        };
        let mut started = false;
        if !self.text.as_mut().is_some_and(|line| !line.over_fill && place(line)) {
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
            started = true;
        }
        self.actual.placed(!pen, started);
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
                let first = chars.next();
                let multi_char = chars.next().is_some();
                if let (Some(ch), false) = (first, multi_char) {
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
                if outline.elements().is_empty() {
                    self.actual.note_blank();
                } else {
                    let matched = self.actual.draws(own);
                    // On a later line the glyph's characters are on the line the replacement went
                    // to, so type here can't draw it: its line comes in as outlines.
                    let continued = self.actual.continued();
                    // The kept font stores only standalone glyphs.
                    conflict |= matched.is_none() || continued || multi_char;
                    // Where the file put the replacement's characters this glyph draws, so its
                    // spacing (a `TJ` adjustment within the span) is kept.
                    if let (Some(index), false, Some(line)) = (matched, continued, &mut self.text) {
                        line.place_actual(index);
                    }
                }
                if let Some(line) = &mut self.text {
                    line.file_conflict |= conflict;
                }
            }
        }
        let painted = drawn.is_some();
        self.keep_glyph(o, m, drawn, opacity, scale, overprint);
        let mut ink = outline;
        if let Some(line) = &mut self.text
            && !ink.elements().is_empty()
        {
            ink.apply_affine(m);
            line.add_ink(&ink);
            line.has_painted_ink |= painted;
        }
        true
    }

    /// A Type 3 glyph under an active ActualText span.
    pub(super) fn actual_type3_glyph(&mut self, key: u128, at: Placement, look: Look, opacity: f32, advance: f64) -> bool {
        self.settle_strokes();
        self.glyphs.close();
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
        let place = |line: &mut TextLine| !line.over_fill && line.push_content(&look, at, opacity, advance, content);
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
    /// characters at once, each at the index (in characters) of its first character. A glyph for
    /// another character or for none makes the span mismatch.
    #[test]
    fn glyphs_draw_the_replacement_in_order() {
        let mut a = span(b"fi x");
        assert_eq!(a.draws("fi"), Some(0));
        assert_eq!(a.draws("x"), Some(3), "past the space no glyph draws");
        assert!(!a.ends_undrawn());

        let mut a = span(b"a b");
        assert_eq!(a.draws("a"), Some(0));
        assert_eq!(a.draws(" "), Some(1), "a space glyph draws the space");
        assert_eq!(a.draws("b"), Some(2));
        assert!(!a.ends_undrawn());

        // Indexes count characters, not bytes: "é" takes two bytes in UTF-8.
        let mut a = span(b"\xFE\xFF\x00\xE9\x00\x20\x00\x7A");
        assert_eq!(a.draws("é"), Some(0));
        assert_eq!(a.draws("z"), Some(2));

        let mut a = span(b"abc");
        assert_eq!(a.draws("A"), None, "a capital for a lowercase letter");
        assert_eq!(a.draws("a"), None, "a later glyph of a mismatched span does not match");
        assert!(!a.undrawn());

        let mut a = span(b"abc");
        assert_eq!(a.draws(""), None, "a glyph naming no character");
        assert_eq!(a.draws("a"), None, "a later glyph of a mismatched span does not match");
        assert!(!a.undrawn());
    }

    /// The span ends with characters no glyph drew only when a glyph went into a kept font; spaces
    /// left over draw nothing.
    #[test]
    fn a_span_ends_undrawn_only_with_characters_left() {
        let mut a = span(b"ab");
        assert!(!a.ends_undrawn(), "no glyph in a kept font");
        assert_eq!(a.draws("a"), Some(0));
        assert!(a.undrawn(), "a line ending now shows the undrawn `b`");
        assert!(a.ends_undrawn());
        a.begin();
        assert!(a.undrawn() && !a.ends_undrawn(), "a tag nested in the span is not the span ending");
        assert!(!a.end());
        assert!(a.end());
        assert!(!a.ends_undrawn(), "the span is over");

        let mut a = span(b"a ");
        assert_eq!(a.draws("a"), Some(0));
        assert!(!a.ends_undrawn());

        let mut a = span(b"ab");
        a.placed(true, true);
        assert_eq!(a.draws("a"), Some(0));
        a.placed(false, true);
        assert!(!a.undrawn() && !a.ends_undrawn(), "a line after the replacement's holds none of its characters");
    }

    /// The open line goes on with the replacement's characters until a glyph after the replacement
    /// starts another line; the next span starts on its replacement's line again.
    #[test]
    fn a_span_is_continued_only_past_its_replacements_line() {
        let mut a = span(b"ab");
        a.placed(true, true);
        assert!(!a.continued(), "the replacement starts a line");
        a.placed(false, false);
        assert!(!a.continued(), "a glyph after it on the same line");
        a.placed(false, true);
        assert!(a.continued(), "a glyph after it starts a line");
        a.placed(false, false);
        assert!(a.continued(), "and the glyphs after that one on its line");
        assert!(a.end());
        assert!(!a.continued(), "no span is open");

        let mut a = span(b"ab");
        a.placed(false, true);
        assert!(a.continued());
        a.placed(true, true);
        assert!(!a.continued(), "the replacement placed after a line flush starts the span's line");
        a.placed(false, true);
        a.begin();
        assert!(a.set(b"c"), "a nested tag keeps the outer owner");
        assert!(a.continued(), "the outer span goes on");
        assert!(!a.end());
        assert!(a.end());
        a.begin();
        assert!(a.set(b"c"));
        assert!(!a.continued(), "a new span starts on its replacement's line");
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
