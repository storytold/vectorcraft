//! The fonts that laid out type is drawn in, and how the files of an export hold that type.

use std::collections::{BTreeMap, BTreeSet, HashSet};

use unicode_segmentation::UnicodeSegmentation;
use vectorcraft_doc::{CharStyle, RubySpan, TextKind, TextObject, TextRun};

use crate::{FontDb, LentCompositeFonts, PositionedGlyph, TextLayout};

/// A font as type names it: a family and a style.
pub type FontName = (String, String);

impl FontDb {
    /// Lend the composite fonts of the placed file that `t` comes from, in which layout sets it.
    /// `None` for type of the document itself.
    pub fn lend_placed_fonts(&self, t: &TextObject) -> Option<LentCompositeFonts<'_>> {
        t.placed_composite_fonts.as_deref().map(|fonts| self.lend_document_composite_fonts(fonts))
    }

    /// Whether the run's style sets text in the parts of a composite font.
    fn sets_in_parts(&self, r: &TextRun) -> bool {
        r.style.file_font_id.is_none() && self.composite_font(&r.style.font_family).is_some()
    }

    /// Whether some of the Ruby readings of `t` can be set in parts of a composite font that their
    /// base text doesn't use.
    pub fn has_composite_ruby(&self, t: &TextObject) -> bool {
        let _fonts = self.lend_placed_fonts(t);
        !t.ruby.is_empty() && t.runs.iter().any(|r| self.sets_in_parts(r))
    }

    /// The fonts of the parts that the Ruby readings of `t` over type in a composite font fall in. The
    /// part of a reading on each line takes the font of its first base character there. A reading that
    /// isn't laid out, as when its base text doesn't fit, counts whole in the font of its first base
    /// character. Type on a path draws no readings.
    pub fn composite_ruby_fonts(&self, t: &TextObject) -> BTreeSet<FontName> {
        self.composite_ruby_fonts_where(t, |_, _| true)
    }

    /// Collect the composite part fonts for readings selected by their setting run and base byte.
    pub fn composite_ruby_fonts_where(&self, t: &TextObject, mut includes: impl FnMut(&TextRun, usize) -> bool) -> BTreeSet<FontName> {
        let mut fonts = BTreeSet::new();
        self.for_each_composite_ruby_setting(t, |run, byte, reading| {
            if includes(run, byte) {
                fonts.extend(self.composite_fonts_for(&run.style.font_family, reading).unwrap_or_default());
            }
        });
        fonts
    }

    /// Visit each composite Ruby reading with the run that sets it.
    pub fn for_each_composite_ruby(&self, t: &TextObject, mut visit: impl FnMut(&TextRun, &str)) {
        self.for_each_composite_ruby_setting(t, |run, _, reading| visit(run, reading));
    }

    fn for_each_composite_ruby_setting(&self, t: &TextObject, mut visit: impl FnMut(&TextRun, usize, &str)) {
        if matches!(t.kind, TextKind::OnPath { .. }) || !self.has_composite_ruby(t) {
            return;
        }
        let _fonts = self.lend_placed_fonts(t);
        let lay = crate::layout(self, t);
        for reading in &lay.ruby_readings {
            if let Some(r) = t.runs.get(reading.run).filter(|r| self.sets_in_parts(r)) {
                visit(r, reading.byte, &reading.text);
            }
        }
        if !lay.overflow && !lay.ruby_omitted {
            return;
        }
        // Where each run ends, so that long text with many readings does not walk its runs for each one.
        let mut end = 0;
        let mut ends = Vec::with_capacity(t.runs.len());
        for r in &t.runs {
            end += r.text.len();
            ends.push(end);
        }
        let placed: HashSet<(usize, usize)> = lay.ruby_readings.iter().map(|r| (r.base.start, r.base.end)).collect();
        let left = |s: &&RubySpan| s.start < s.end && !s.text.trim().is_empty() && !placed.contains(&(s.start, s.end));
        for span in t.ruby.iter().filter(left) {
            if let Some(r) = t.runs.get(ends.partition_point(|end| *end <= span.start)).filter(|r| self.sets_in_parts(r)) {
                visit(r, span.start, span.text.trim());
            }
        }
    }

    /// The fonts that the glyphs of each run of `t` are drawn in, for `t` laid out as `lay`: the
    /// run's own font, or in a composite font those of the parts that the characters with glyphs and the
    /// Ruby readings fall in. A list marker takes the part of its paragraph's first character, and a tab
    /// leader that of its tab. The other glyphs without a character of their own, such as the hyphen at
    /// the end of a broken line, count with the character that they follow.
    /// An inline graphic contributes only the fonts of its laid out readings.
    pub fn drawn_fonts(&self, t: &TextObject, lay: &TextLayout) -> Vec<BTreeSet<FontName>> {
        let _fonts = self.lend_placed_fonts(t);
        let controls = self.control_fonts(t, lay);
        let mut spans: Vec<Vec<(usize, usize)>> = vec![vec![]; t.runs.len()];
        let of_text = |i: usize, g: &PositionedGlyph| !g.off_path && (g.len > 0 || lay.marker_of(i).is_some());
        for (_, g) in lay.glyphs.iter().enumerate().filter(|(i, g)| of_text(*i, g)) {
            if let Some(run) = spans.get_mut(g.run) {
                run.push((g.byte, g.byte.saturating_add(g.len.max(1))));
            }
        }
        let mut readings: BTreeMap<usize, Vec<&str>> = BTreeMap::new();
        for reading in &lay.ruby_readings {
            readings.entry(reading.run).or_default().push(&reading.text);
        }
        let mut start = 0;
        let mut fonts = Vec::with_capacity(t.runs.len());
        for (((i, r), mut drawn), control) in t.runs.iter().enumerate().zip(spans).zip(controls) {
            let at = start;
            start += r.text.len();
            if r.inline.is_some() {
                drawn.clear();
            }
            if drawn.is_empty() && !readings.contains_key(&i) {
                fonts.push(BTreeSet::new());
                continue;
            }
            if !self.sets_in_parts(r) {
                fonts.push(BTreeSet::from([(r.style.font_family.clone(), r.style.font_style.clone())]));
                continue;
            }
            drawn.sort_unstable();
            let shown = characters_in(&r.text, at, &drawn);
            let texts = std::iter::once(shown.as_str()).chain(readings.get(&i).into_iter().flatten().copied());
            let parts = texts.filter(|text| !text.is_empty()).filter_map(|text| self.composite_fonts_for(&r.style.font_family, text));
            fonts.push(parts.flatten().chain(control).collect());
        }
        fonts
    }

    /// For each run of `t` in a composite font, the fonts of the list markers and tab leaders drawn at
    /// its control characters, which [`FontDb::composite_fonts_for`] leaves out. Only what the layout
    /// of `t` draws counts. Empty when `t` can have none.
    pub fn composite_control_fonts(&self, t: &TextObject) -> Vec<BTreeSet<FontName>> {
        let _fonts = self.lend_placed_fonts(t);
        let marks = t.para_styles().any(|p| p.list.is_some() || p.tabs.iter().any(|tab| !tab.leader.is_empty()));
        if !marks || !t.runs.iter().any(|r| r.inline.is_none() && r.text.contains(char::is_control) && self.sets_in_parts(r)) {
            return Vec::new();
        }
        self.control_fonts(t, &crate::layout(self, t))
    }

    /// [`Self::composite_control_fonts`] of `t` laid out as `lay`, one entry for each run.
    fn control_fonts(&self, t: &TextObject, lay: &TextLayout) -> Vec<BTreeSet<FontName>> {
        let mut end = 0;
        let mut starts = Vec::with_capacity(t.runs.len());
        for r in &t.runs {
            starts.push(end);
            end += r.text.len();
        }
        let mut fonts = vec![BTreeSet::new(); t.runs.len()];
        let mut seen = HashSet::new();
        // The outline of a tab is its leader.
        let inked = |i: usize, g: &PositionedGlyph| !g.off_path && (lay.marker_of(i).is_some() || g.len > 0 && !g.outline.elements().is_empty());
        for (_, g) in lay.glyphs.iter().enumerate().filter(|(i, g)| inked(*i, g)) {
            let (Some(r), Some(start), Some(found)) = (t.runs.get(g.run), starts.get(g.run), fonts.get_mut(g.run)) else { continue };
            let typed = g.byte.checked_sub(*start).and_then(|at| r.text.get(at..)).and_then(|text| text.chars().next());
            if let Some(c) = typed.filter(|c| c.is_control())
                && r.inline.is_none()
                && seen.insert((g.run, c))
                && self.sets_in_parts(r)
            {
                found.extend(self.composite_part_of(&r.style.font_family, c));
            }
        }
        fonts
    }
}

/// The grapheme clusters of `text`, whose first byte is `at`, that one of `spans` covers a byte of.
/// `spans` are sorted. Each cluster ends with a line break, which keeps it apart from the next one.
fn characters_in(text: &str, at: usize, spans: &[(usize, usize)]) -> String {
    let mut next = 0;
    let mut reach = 0;
    let mut shown = String::new();
    for (i, cluster) in text.grapheme_indices(true) {
        let (start, end) = (at + i, at + i + cluster.len());
        while let Some(&(_, to)) = spans.get(next).filter(|(from, _)| *from < end) {
            reach = reach.max(to);
            next += 1;
        }
        if reach > start {
            shown.push_str(cluster);
            shown.push('\n');
        }
    }
    shown
}

/// Which type an export keeps as text and which it writes as outlines. A composite font counts as
/// those of its parts that the type uses, and a font that only the document carries doesn't count.
/// Type used as a clipping path is excluded from this report. Its outlines shape the clipping region.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WrittenType {
    /// The fonts of all runs of the type objects whose characters are live text, including runs that
    /// don't fit. Fills and strokes beside those characters can be outlines.
    pub live_fonts: BTreeSet<FontName>,
    /// The fonts of the glyphs written as outlines, those that fills and strokes beside live text
    /// paint included.
    pub outlined_fonts: BTreeSet<FontName>,
}

impl WrittenType {
    /// Add the type of `other`, another file of the same document.
    pub fn add(&mut self, other: Self) {
        self.live_fonts.extend(other.live_fonts);
        self.outlined_fonts.extend(other.outlined_fonts);
    }

    /// Note that the characters of `t` are live text. `carried`: whether only the document carries the
    /// font of a style.
    pub fn note_live(&mut self, db: &FontDb, t: &TextObject, carried: &dyn Fn(&CharStyle) -> bool) {
        for r in t.runs.iter().filter(|r| r.inline.is_none() && !carried(&r.style)) {
            let own = || vec![(r.style.font_family.clone(), r.style.font_style.clone())];
            self.live_fonts.extend(db.composite_fonts_for(&r.style.font_family, &r.text).unwrap_or_else(own));
        }
        for (r, fonts) in t.runs.iter().zip(db.composite_control_fonts(t)) {
            if !carried(&r.style) {
                self.live_fonts.extend(fonts);
            }
        }
    }

    /// Note that the glyphs of `t`, laid out as `lay`, are outlines in the runs whose style `outlined`
    /// holds for. `carried` is as in [`Self::note_live`].
    pub fn note_outlined(
        &mut self,
        db: &FontDb,
        t: &TextObject,
        lay: &TextLayout,
        outlined: &dyn Fn(&CharStyle) -> bool,
        carried: &dyn Fn(&CharStyle) -> bool,
    ) {
        for (r, fonts) in t.runs.iter().zip(db.drawn_fonts(t, lay)) {
            if outlined(&r.style) && !carried(&r.style) {
                self.outlined_fonts.extend(fonts);
            }
        }
    }
}
