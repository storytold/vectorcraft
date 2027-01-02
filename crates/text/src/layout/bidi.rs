use super::{BidiInfo, CharStyle, Level, ParaDirection, Range, SGlyph, TextKind, TextObject, char_directions};

/// How a paragraph's characters are ordered, and the side it is aligned to ([`super::Ctx::para_order`]).
pub(super) struct ParaOrder<'a> {
    /// The bidirectional resolution that orders each of its lines. `None` when its lines are in typed
    /// order from left to right.
    pub bidi: Option<BidiInfo<'a>>,
    /// Its lines run right to left.
    pub rtl: bool,
    /// Its direction is right to left ([`is_rtl`]), which aligns an Auto paragraph to the right. With a
    /// Standard composer its lines run left to right all the same.
    pub para_rtl: bool,
}

/// Whether the bidirectional algorithm sets any characters of `text` right to left with a
/// left-to-right base direction. An isolated Arabic-Indic number keeps its digit order, but
/// spaces and signs between two such numbers can be set right to left.
pub fn reader_sets_rtl(text: &str) -> bool {
    can_set_rtl(text) && BidiInfo::new(text, Some(Level::ltr())).has_rtl()
}

/// Whether `text` holds a character that the bidirectional algorithm can set right to left in
/// left-to-right text: a right-to-left letter, an Arabic number, or a right-to-left embedding, override
/// or isolate.
pub fn can_set_rtl(text: &str) -> bool {
    text.chars().any(starts_bidi)
}

/// Whether `text` holds a letter of a right-to-left script. A reader joins Arabic letters, and can take
/// the direction of a line from its first letter, also where a left-to-right override keeps the letters in
/// typed order.
pub fn has_rtl_letter(text: &str) -> bool {
    use unicode_bidi::BidiClass::{AL, R};
    text.chars().any(|c| matches!(unicode_bidi::bidi_class(c), R | AL))
}

/// Whether a reader can put a part of `t` in another order than a Standard composer does
/// ([`reader_sets_rtl`]): a paragraph has a Standard composer, and the text has a right-to-left letter,
/// an Arabic number, or a right-to-left embedding, override or isolate.
pub fn typed_order_can_change(t: &TextObject) -> bool {
    t.para_styles().any(|para| !para.composer.shapes_complex_scripts()) && t.runs.iter().any(|run| can_set_rtl(&run.text))
}

/// The bytes of a type object's text where a bracket is drawn as the one that mirrors it: those set right
/// to left. A Standard composer sets no character of its paragraphs right to left. A font needs a glyph for
/// either bracket of the pair there ([`crate::FontFace::draws_char`]).
#[derive(Clone, Debug, Default)]
pub struct MirroredBytes(Vec<Range<usize>>);

impl MirroredBytes {
    /// Those of `t`, with the directions the layout gives its paragraphs and characters.
    pub fn of(t: &TextObject) -> Self {
        let rtl = Some(ParaDirection::RightToLeft);
        let in_runs = t.runs.iter().any(|r| r.style.char_direction == rtl || r.text.chars().any(starts_bidi));
        if !in_runs && !std::iter::once(&t.para).chain(&t.paras).any(|p| p.direction == rtl) {
            return Self::default();
        }
        let text = t.plain_text();
        let mut end = 0;
        let runs: Vec<(Range<usize>, &CharStyle)> = t
            .runs
            .iter()
            .map(|r| {
                let start = end;
                end += r.text.len();
                (start..end, &r.style)
            })
            .collect();
        // Type on a path is one line, in the direction of its first paragraph.
        let on_path = matches!(t.kind, TextKind::OnPath { .. });
        let mut found = vec![];
        let mut start = 0;
        for (i, paragraph) in text.split('\n').enumerate() {
            let range = start..start + paragraph.len();
            start = range.end + 1;
            if !t.para_at(i).composer.shapes_complex_scripts() {
                continue;
            }
            let direction = t.para_at(if on_path { 0 } else { i }).direction;
            let Some(bidi) = para_bidi_with(paragraph, direction, &char_directions(&runs, &range)) else { continue };
            let mut at = range.start;
            for stretch in bidi.levels.chunk_by(|a, b| a.is_rtl() == b.is_rtl()) {
                let end = at + stretch.len();
                if stretch.first().is_some_and(Level::is_rtl) {
                    found.push(at..end);
                }
                at = end;
            }
        }
        Self(found)
    }

    /// Is byte `at` of the text one of them?
    pub fn holds(&self, at: usize) -> bool {
        self.0.get(self.0.partition_point(|r| r.end <= at)).is_some_and(|r| r.start <= at)
    }
}

/// The bidirectional resolution (UAX #9) of paragraph `text`, its base direction `direction` or,
/// without one, from its first strong character. `None` for the usual paragraph with nothing right
/// to left in it (no right-to-left character or direction), which skips the algorithm.
pub(crate) fn para_bidi(text: &str, direction: Option<ParaDirection>) -> Option<BidiInfo<'_>> {
    let rtl_set = direction == Some(ParaDirection::RightToLeft);
    if !rtl_set && !text.chars().any(starts_bidi) {
        return None;
    }
    let level = direction.map(|d| if d == ParaDirection::RightToLeft { Level::rtl() } else { Level::ltr() });
    Some(BidiInfo::new(text, level))
}

/// Whether character `c` makes [`para_bidi`] resolve a paragraph that holds it: a right-to-left
/// letter, an Arabic number, or a right-to-left embedding, override or isolate.
pub(crate) fn starts_bidi(c: char) -> bool {
    use unicode_bidi::BidiClass::{AL, AN, FSI, R, RLE, RLI, RLO};
    matches!(unicode_bidi::bidi_class(c), R | AL | AN | RLE | RLO | RLI | FSI)
}

/// [`para_bidi`] for a paragraph whose characters in `set` (byte ranges of `text`, in order and not
/// overlapping, from [`char_directions`]) have a Character Direction: each range is resolved
/// as a Unicode bidi embedding, as if an LRE or RLE stood before it and a PDF after it (UAX #9 X2,
/// X3, X7). The levels, classes and paragraphs come back for the bytes of `text`. The paragraph's own
/// direction is unchanged: the first strong character is found inside embeddings too (P2).
pub(crate) fn para_bidi_with<'a>(text: &'a str, direction: Option<ParaDirection>, set: &[(Range<usize>, ParaDirection)]) -> Option<BidiInfo<'a>> {
    let plain = para_bidi(text, direction);
    if set.is_empty() || (plain.is_none() && set.iter().all(|(_, d)| *d == ParaDirection::LeftToRight)) {
        // A left-to-right embedding in left-to-right text takes an even level: its order is the same.
        return plain;
    }
    // The text with the embedding controls, and where each byte of `text` is in it.
    let mut marked = String::with_capacity(text.len() + set.len() * 6);
    let mut at_byte: Vec<usize> = Vec::with_capacity(text.len());
    let mut copy = |marked: &mut String, from: usize, to: usize| {
        if let Some(s) = text.get(from..to) {
            at_byte.extend(marked.len()..marked.len() + s.len());
            marked.push_str(s);
        }
    };
    let mut done = 0;
    for (r, d) in set {
        let (a, b) = (r.start.max(done).min(text.len()), r.end.min(text.len()));
        if a >= b {
            continue;
        }
        copy(&mut marked, done, a);
        marked.push(if *d == ParaDirection::RightToLeft { '\u{202B}' } else { '\u{202A}' });
        copy(&mut marked, a, b);
        marked.push('\u{202C}');
        done = b;
    }
    copy(&mut marked, done, text.len());
    let level = direction.map(|d| if d == ParaDirection::RightToLeft { Level::rtl() } else { Level::ltr() });
    let info = BidiInfo::new(&marked, level);
    let back = |i: usize| at_byte.partition_point(|&m| m < i);
    let paragraphs =
        info.paragraphs.iter().map(|p| unicode_bidi::ParagraphInfo { range: back(p.range.start)..back(p.range.end), level: p.level }).collect();
    Some(BidiInfo {
        text,
        original_classes: at_byte.iter().filter_map(|&i| info.original_classes.get(i).copied()).collect(),
        levels: at_byte.iter().filter_map(|&i| info.levels.get(i).copied()).collect(),
        paragraphs,
    })
}

/// Does the paragraph run right to left ([`para_bidi`])? An empty one, which has no resolution, runs
/// in its set `direction`.
pub(crate) fn is_rtl(bidi: Option<&BidiInfo<'_>>, direction: Option<ParaDirection>) -> bool {
    bidi.and_then(|b| b.paragraphs.first()).map_or(direction == Some(ParaDirection::RightToLeft), |p| p.level.is_rtl())
}

/// The visual order of a line's `glyphs` (indices into them), whole shaping clusters reordered
/// (UAX #9 L1–L2) for the line `line` (bytes of the text) of the paragraph starting at byte
/// `paragraph_start`; their own order when nothing is right to left (`bidi` None).
pub(super) fn visual_order(bidi: Option<&BidiInfo<'_>>, paragraph_start: usize, line: Range<usize>, glyphs: &[SGlyph]) -> Vec<usize> {
    let Some((bidi, para)) = bidi.filter(|b| b.has_rtl()).and_then(|b| Some((b, b.paragraphs.first()?))) else {
        return (0..glyphs.len()).collect();
    };
    if glyphs.is_empty() {
        return vec![];
    }
    let levels = bidi.reordered_levels(para, line.start.saturating_sub(paragraph_start)..line.end.saturating_sub(paragraph_start));
    craft::font_catalog::visual_order(
        glyphs.iter().map(|g| craft::font_catalog::VisualGlyph { byte: g.byte, len: g.len, level: g.level }),
        paragraph_start,
        &levels,
    )
}
