//! Dividing a replacement text over the lines and styles its glyphs cover. ISO 32000-1, 14.9.4 gives
//! one replacement for all of a span's content and no rule for dividing it: these rules are
//! VectorCraft's own.
//!
//! - Where the glyphs of the span draw the characters of the replacement in order (letter case,
//!   ligature characters, undrawn whitespace and soft hyphens, and a hyphen at the end of a line
//!   aside), each line and style takes the characters its glyphs draw. Characters after those go with
//!   the last.
//! - Else the lines share the replacement by how many characters they draw, cut between words, or
//!   between grapheme clusters when it has fewer words than lines. The styles and separate pieces of
//!   type on a line share its part between words the same way when it has a word for each of them.
//!   Whitespace counts as no word or cluster of its own.
//! - Every part is contiguous and they follow each other, so no character is lost or repeated, and
//!   none starts inside a grapheme cluster.
//! - The replacement stays whole with one glyph where neither applies, as with fewer clusters than
//!   lines: the first that shows something. A baseline whose glyphs go back along it, or that holds
//!   right-to-left text, takes its part whole.
//! - A part that an invisible glyph would take goes to the first visible one after it that no other part
//!   goes to, and an invisible glyph at the origin of a visible one has none. Where the visible glyphs are
//!   in a font kept with the document and don't draw the whole replacement, the invisible ones keep it.
//! - A stroke over filled glyphs is of their style: those under different strokes, or of which only
//!   some are stroked, are in different ones. A part that stays whole over several styles has the fill
//!   and the stroke of the glyph that takes it. The others' strokes that are unlike that one are over
//!   the type as outlines.
//! - Glyphs on the same baseline in different clips, transparency groups, blend modes or soft masks
//!   are on different lines.
//! - Whitespace the replacement starts with goes to the spaces drawn before the first glyph that shows
//!   something, if there are any ([`give_leading_spaces`]).
//! - A space its font draws with an outline takes the space it draws, in a style of its own too. It
//!   has no share of a replacement the glyphs don't draw.

use std::ops::Range;

/// Where a glyph of a span stands next to the glyph before it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Start {
    /// On the same line, in the same style.
    No,
    /// Along the same baseline, in another style or as type of its own.
    Along,
    /// Back along the same baseline, as type of its own.
    Back,
    /// On another baseline.
    Line,
}

/// What dividing the replacement needs of a glyph of the span.
#[derive(Clone, Copy, Debug)]
pub(super) struct Mark<'a> {
    /// The characters the glyph itself stands for, which may be none. Those of a `blank` glyph are
    /// whitespace or none.
    pub(super) own: &'a str,
    pub(super) start: Start,
    /// The glyph shows nothing (a space its font doesn't draw), or strokes a glyph filled before it.
    pub(super) blank: bool,
}

impl Mark<'_> {
    /// It stands for whitespace.
    fn space(&self) -> bool {
        !self.own.is_empty() && self.own.trim().is_empty()
    }
}

/// A place in the replacement between two grapheme clusters: its byte offset and how many
/// characters are before it.
type Boundary = (usize, usize);

/// The part of `text` (a byte range) each line and style of the span whose glyphs are `marks`
/// takes, with the index of the glyph that takes it, in order. The parts make up `text`.
pub(super) fn divide(text: &str, marks: &[Mark<'_>]) -> Vec<(usize, Range<usize>)> {
    let clusters = clusters(text);
    // With no division, the first glyph that shows something, any space aside, takes all of it.
    let first = || marks.iter().position(|m| !m.blank && !m.space()).unwrap_or(0);
    let mut cuts = divided_cuts(text, marks, &clusters).unwrap_or_else(|| vec![(first(), 0)]);
    give_leading_spaces(text, marks, &mut cuts);
    // A cut inside a cluster goes after it.
    let after = |byte: usize| clusters.get(clusters.partition_point(|c| c.0 < byte)).map_or(text.len(), |c| c.0);
    let ends = cuts.iter().skip(1).map(|&(_, byte)| after(byte)).chain(std::iter::once(text.len()));
    let mut from = 0;
    let mut parts = Vec::with_capacity(cuts.len());
    for (&(glyph, _), end) in cuts.iter().zip(ends) {
        if from < end {
            parts.push((glyph, from..end));
            from = end;
        }
    }
    parts
}

/// Where each line and style starts in `text`, as [`drawn_cuts`] or else [`shared_cuts`] has it.
/// `None` where the glyphs make one line in one style or neither applies.
fn divided_cuts(text: &str, marks: &[Mark<'_>], clusters: &[Boundary]) -> Option<Vec<(usize, usize)>> {
    if marks.iter().skip(1).all(|m| m.start == Start::No) {
        return None;
    }
    let starts = readable_starts(marks, vectorcraft_text::logical_order(text).is_some());
    if starts.iter().skip(1).all(|s| *s == Start::No) {
        return None;
    }
    drawn_cuts(text, marks, &starts).or_else(|| shared_cuts(text, marks, &starts, clusters))
}

/// Move the first of `cuts`, which is at a glyph that shows something, back to the spaces drawn right
/// before that glyph that draw the whitespace `text` starts with, the last of them its last. Each
/// line and style of those spaces takes its own.
fn give_leading_spaces(text: &str, marks: &[Mark<'_>], cuts: &mut Vec<(usize, usize)>) {
    let Some(&(shown, cut)) = cuts.first().filter(|cut| cut.0 > 0) else { return };
    // Right-to-left text is drawn from its end: the spaces before it are its last ones, which stay
    // with the rest of it on their line and in their style.
    let rtl = vectorcraft_text::logical_order(text).is_some_and(|(_, rtl)| rtl);
    if rtl && cuts.len() > 1 {
        return;
    }
    let edge = if rtl { text.get(text.trim_end().len()..).unwrap_or_default() } else { text };
    let mut spaces: Vec<usize> = edge.char_indices().take_while(|(_, c)| c.is_whitespace()).map(|(i, _)| i).collect();
    let (mut first, mut at) = (shown, text.len() - text.trim_start().len());
    // A space its font draws takes the one it draws itself.
    if marks.get(shown).is_some_and(Mark::space) {
        at = cut;
        spaces.retain(|byte| *byte < cut);
    }
    let (mut lead, mut style) = (vec![], false);
    for (i, pair) in marks.windows(2).enumerate().take(shown).rev() {
        let [mark, next] = pair else { break };
        style |= next.start != Start::No;
        if !mark.blank || (rtl && style) {
            break;
        }
        if mark.own.is_empty() {
            continue;
        }
        let left = spaces.len().checked_sub(mark.own.chars().count());
        let Some((left, &from)) = left.and_then(|left| Some((left, spaces.get(left)?))) else { break };
        if std::mem::take(&mut style) {
            lead.push((first, at));
        }
        (first, at) = (i, from);
        spaces.truncate(left);
    }
    lead.push((first, 0));
    lead.reverse();
    cuts.splice(..1, lead);
}

/// The start of each of `marks`, without those on a baseline whose drawing order is not its reading
/// order: one with glyphs that go back along it, or any of `rtl` text.
fn readable_starts(marks: &[Mark<'_>], rtl: bool) -> Vec<Start> {
    let mut starts: Vec<Start> = marks.iter().map(|m| m.start).collect();
    let mut row = 0;
    for i in 1..=starts.len() {
        if starts.get(i).is_none_or(|s| *s == Start::Line) {
            if let Some(rest) = starts.get_mut(row + 1..i)
                && (rtl || rest.contains(&Start::Back))
            {
                rest.fill(Start::No);
            }
            row = i;
        }
    }
    starts
}

/// The boundaries between the grapheme clusters of `text`, its start and end included.
fn clusters(text: &str) -> Vec<Boundary> {
    let mut at = (0, 0);
    let mut out = vec![at];
    for next in vectorcraft_text::edit::cluster_starts(text).skip(1).chain(std::iter::once(text.len())) {
        at = (next, at.1 + text.get(at.0..next).unwrap_or_default().chars().count());
        out.push(at);
    }
    out
}

/// How long the start of `text` that `own` draws is (bytes): letter case aside, a ligature character
/// draws its letters too, and any hyphen a soft one.
fn drawn_by(text: &str, own: &str) -> Option<usize> {
    let mut rest = text;
    for c in own.chars() {
        rest = strip_alike(rest, c).or_else(|| ligature(c)?.chars().try_fold(rest, strip_alike))?;
    }
    Some(text.len() - rest.len()).filter(|len| *len > 0)
}

/// `text` without its first character, when `c` draws that one: the same character in either case,
/// or a hyphen for a hyphen.
fn strip_alike(text: &str, c: char) -> Option<&str> {
    let next = text.chars().next()?;
    let alike = next == c || next.to_lowercase().eq(c.to_lowercase()) || (is_hyphen(next) && is_hyphen(c));
    if alike { text.get(next.len_utf8()..) } else { None }
}

fn is_hyphen(c: char) -> bool {
    matches!(c, '-' | '\u{ad}' | '\u{2010}')
}

/// The letters of a Latin ligature character.
fn ligature(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{fb00}' => "ff",
        '\u{fb01}' => "fi",
        '\u{fb02}' => "fl",
        '\u{fb03}' => "ffi",
        '\u{fb04}' => "ffl",
        '\u{fb05}' | '\u{fb06}' => "st",
        _ => return None,
    })
}

#[cfg(test)]
thread_local! {
    /// The bytes of whitespace and soft hyphens no glyph draws that [`drawn_cuts`] has looked
    /// through on this thread.
    static SCANNED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Where the glyphs draw the replacement: the first glyph with a character on each line and style,
/// and the byte offset of that character. `None` when one of them draws something else than the next
/// characters of `text`.
fn drawn_cuts(text: &str, marks: &[Mark<'_>], starts: &[Start]) -> Option<Vec<(usize, usize)>> {
    let ink_end = text.trim_end().len();
    let mut cuts: Vec<(usize, usize)> = vec![];
    let mut at = 0;
    // The glyph starts a line or style; a hyphen the replacement doesn't have was drawn last on this
    // line.
    let (mut opens, mut hyphen) = (true, false);
    for (i, (mark, start)) in marks.iter().zip(starts).enumerate() {
        // Spaces may come after the last letter, also past the stroke over that letter, which is blank.
        if at >= ink_end && !mark.space() && !mark.blank {
            break;
        }
        if i > 0 && *start != Start::No {
            opens = true;
            hyphen &= *start != Start::Line;
        }
        let rest = text.get(at..)?;
        if mark.blank || mark.space() {
            // Any kind of space that shows draws any other, a character for each of its own, but no line
            // break.
            let line_break = |c: char| matches!(c, '\n'..='\r' | '\u{85}' | '\u{2028}' | '\u{2029}');
            let draws = |&(own, c): &(char, char)| own == c || (!mark.blank && c.is_whitespace() && !line_break(c));
            let drawn: usize = mark.own.chars().zip(rest.chars()).take_while(draws).map(|(_, c)| c.len_utf8()).sum();
            if drawn > 0 && !mark.blank && std::mem::take(&mut opens) {
                cuts.push((i, at));
            }
            at += drawn;
            continue;
        }
        if hyphen {
            return None;
        }
        let mut drawn = drawn_by(rest, mark.own);
        if drawn.is_none() {
            // Past whitespace and soft hyphens no glyph draws.
            let ink = rest.trim_start_matches(|c: char| c.is_whitespace() || c == '\u{ad}');
            at += rest.len() - ink.len();
            #[cfg(test)]
            SCANNED.set(SCANNED.get().saturating_add(rest.len() - ink.len()));
            drawn = drawn_by(ink, mark.own);
        }
        match drawn {
            Some(len) => {
                if std::mem::take(&mut opens) {
                    cuts.push((i, at));
                }
                at += len;
            }
            None if !mark.own.is_empty() && mark.own.chars().all(is_hyphen) => hyphen = true,
            None => return None,
        }
    }
    (!cuts.is_empty()).then_some(cuts)
}

/// The glyphs of a line in one style: the first of them that shows something, which takes their part
/// of the replacement, and how many characters they draw.
type Stretch = (usize, usize);

/// The stretches of each line that shows something.
fn stretches(marks: &[Mark<'_>], starts: &[Start]) -> Vec<Vec<Stretch>> {
    let mut lines: Vec<Vec<Stretch>> = vec![];
    let (mut line, mut style) = (true, true);
    for (i, (mark, start)) in marks.iter().zip(starts).enumerate() {
        if i > 0 && *start != Start::No {
            style = true;
            line |= *start == Start::Line;
        }
        if mark.blank || mark.space() {
            continue;
        }
        let characters = mark.own.chars().count().max(1);
        match lines.last_mut() {
            Some(styles) if !line => match styles.last_mut() {
                Some((_, n)) if !style => *n += characters,
                _ => styles.push((i, characters)),
            },
            _ => lines.push(vec![(i, characters)]),
        }
        (line, style) = (false, false);
    }
    lines
}

/// Where each line and style starts in `text` when they share it by how many characters they draw:
/// the glyph that takes the part and a byte offset. `None` when `text` has fewer clusters that
/// aren't whitespace than there are lines, or nothing shows.
fn shared_cuts(text: &str, marks: &[Mark<'_>], starts: &[Start], clusters: &[Boundary]) -> Option<Vec<(usize, usize)>> {
    let lines = stretches(marks, starts);
    let breaks: Vec<usize> = vectorcraft_text::line_breaks(text).collect();
    let words: Vec<Boundary> = clusters.iter().copied().filter(|c| c.0 == 0 || c.0 == text.len() || breaks.binary_search(&c.0).is_ok()).collect();
    let words = joined_to_ink(text, &words);
    let weights: Vec<usize> = lines.iter().map(|styles| styles.iter().map(|s| s.1).sum()).collect();
    let bounds = share(&words, &weights).or_else(|| share(&joined_to_ink(text, clusters), &weights))?;
    let mut cuts = vec![];
    for (styles, part) in lines.iter().zip(bounds.windows(2)) {
        let &[from, to] = part else { continue };
        let within = words.partition_point(|w| *w < from)..words.partition_point(|w| *w <= to);
        let weights: Vec<usize> = styles.iter().map(|s| s.1).collect();
        // A line cut inside a word has no word boundary at that end, so its first or last word
        // counts for none of its styles.
        match words.get(within).and_then(|words| share(words, &weights)) {
            Some(at) if at.first() == Some(&from) && at.last() == Some(&to) => {
                cuts.extend(styles.iter().zip(at).map(|(&(glyph, _), (byte, _))| (glyph, byte)));
            }
            _ => cuts.extend(styles.first().map(|&(glyph, _)| (glyph, from.0))),
        }
    }
    (!cuts.is_empty()).then_some(cuts)
}

/// `units`, the boundaries of the words or clusters of `text` from its start to its end, without
/// those of whitespace alone: it goes with the unit before it, or at the start with the first that
/// shows something.
fn joined_to_ink(text: &str, units: &[Boundary]) -> Vec<Boundary> {
    let lead = text.len() - text.trim_start().len();
    let shows = |from: usize, to: usize| text.get(from..to).is_some_and(|unit| !unit.trim_start().is_empty());
    let starts = units.windows(2).filter_map(|pair| {
        let &[from, to] = pair else { return None };
        (from.0 == 0 || (from.0 > lead && shows(from.0, to.0))).then_some(from)
    });
    starts.chain(units.last().copied()).collect()
}

/// Divide the text between the first and last of `units` in proportion to `weights`, each share
/// ending at the unit nearest to where it would and holding one at least: where each share starts,
/// then where the last ends. `None` with fewer stretches between units than weights, or no weights.
fn share(units: &[Boundary], weights: &[usize]) -> Option<Vec<Boundary>> {
    let (first, last) = (*units.first()?, *units.last()?);
    let count = weights.len();
    if count == 0 || units.len() <= count {
        return None;
    }
    let total = weights.iter().sum::<usize>().max(1) as f64;
    let characters = (last.1 - first.1) as f64;
    let mut out = Vec::with_capacity(count + 1);
    out.push(first);
    let (mut unit, mut before) = (0, 0usize);
    for (i, weight) in weights.iter().enumerate().take(count - 1) {
        before += weight;
        let target = first.1 as f64 + characters * before as f64 / total;
        let next = units.partition_point(|u| (u.1 as f64) < target);
        let off = |k: usize| units.get(k).map_or(f64::INFINITY, |u| (u.1 as f64 - target).abs());
        let nearest = if next > 0 && off(next - 1) <= off(next) { next - 1 } else { next };
        unit = nearest.clamp(unit + 1, units.len() - count + i);
        out.push(*units.get(unit)?);
    }
    out.push(last);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::Start::{self, Along, Back, Line, No};
    use super::{Mark, divide};

    /// The parts of `text` over glyphs given as what starts at each and its characters (whitespace
    /// shows nothing), checked to make up `text` in order.
    fn parts<'t>(text: &'t str, glyphs: &[(Start, &str)]) -> Vec<(usize, &'t str)> {
        let marks: Vec<Mark<'_>> = glyphs.iter().map(|&(start, own)| Mark { own, start, blank: !own.is_empty() && own.trim().is_empty() }).collect();
        let parts = divide(text, &marks);
        let (mut at, mut last) = (0, None);
        for (glyph, part) in &parts {
            assert_eq!(part.start, at, "{text:?}: each part starts where the one before it ends");
            assert!(part.end > part.start, "{text:?}: no part is empty");
            assert!(last < Some(*glyph), "{text:?}: the glyphs are in order");
            (at, last) = (part.end, Some(*glyph));
        }
        assert_eq!(at, text.len(), "{text:?}: the parts end with the text");
        parts.into_iter().map(|(glyph, part)| (glyph, &text[part])).collect()
    }

    /// Glyphs that draw the replacement's characters give each line and style those it draws, the
    /// whitespace between two of them going with the earlier one.
    #[test]
    fn glyphs_that_draw_the_replacement_divide_it_where_they_do() {
        assert_eq!(parts("ab cd", &[(Line, "a"), (No, "b"), (Line, "c"), (No, "d")]), [(0, "ab "), (2, "cd")]);
        assert_eq!(parts("abc", &[(Line, "a"), (Along, "b"), (Along, "c")]), [(0, "a"), (1, "b"), (2, "c")]);
        // The space a line starts with isn't drawn by the glyph that takes the line's part.
        assert_eq!(parts("a b", &[(Line, "a"), (Line, " "), (No, "b")]), [(0, "a "), (2, "b")]);
        assert_eq!(parts("ab c", &[(Line, " "), (Line, "a"), (No, "b"), (Line, "c")]), [(1, "ab "), (3, "c")]);
        // The space the replacement starts with is.
        assert_eq!(parts(" ab", &[(Line, "\u{a0}"), (Along, " "), (No, "a"), (Line, "b")]), [(1, " a"), (3, "b")]);
        // Small capitals, and a ligature drawn by one glyph.
        assert_eq!(parts("office", &[(Line, "O"), (Along, "FFI"), (Line, "C"), (No, "E")]), [(0, "o"), (1, "ffi"), (2, "ce")]);
        assert_eq!(
            parts("fi fi fi ab", &[(Line, "\u{fb01}"), (No, "\u{fb01}"), (No, "\u{fb01}"), (Line, "a"), (No, "b")]),
            [(0, "fi fi fi "), (3, "ab")]
        );
        // The letters a ligature draws may be in another case.
        for text in ["FIx", "Fix", "fIx"] {
            assert_eq!(parts(text, &[(Line, "\u{fb01}"), (Along, "x")]), [(0, &text[..2]), (1, "x")]);
        }
        assert_eq!(parts("OFFICE", &[(Line, "o"), (Along, "\u{fb03}"), (Line, "c"), (No, "e")]), [(0, "O"), (1, "FFI"), (2, "CE")]);
        // Characters no glyph draws go with the last line.
        assert_eq!(parts("ab cd ef", &[(Line, "a"), (No, "b"), (Line, "c"), (No, "d")]), [(0, "ab "), (2, "cd ef")]);
    }

    /// A hyphen that only breaks a word at the end of a line is none of the replacement's
    /// characters; one inside a line is a glyph that draws something else.
    #[test]
    fn a_hyphen_at_a_line_end_is_not_part_of_the_replacement() {
        for hyphen in ["-", "\u{ad}", "\u{2010}"] {
            let glyphs = [(Line, "l"), (No, "o"), (No, "n"), (No, hyphen), (Line, "g")];
            assert_eq!(parts("long", &glyphs), [(0, "lon"), (4, "g")], "{hyphen:?}");
            // The replacement's own soft hyphen there is the one drawn.
            assert_eq!(parts("lon\u{ad}g", &glyphs), [(0, "lon\u{ad}"), (4, "g")], "{hyphen:?}");
        }
        // A soft hyphen where no line ends isn't drawn.
        assert_eq!(parts("a\u{ad}bc", &[(Line, "a"), (No, "b"), (Line, "c")]), [(0, "a\u{ad}b"), (2, "c")]);
        // The glyphs draw `l-on` and `g`, which share the text by their number.
        assert_eq!(parts("long", &[(Line, "l"), (No, "-"), (No, "o"), (No, "n"), (Line, "g"), (No, "g")]), [(0, "lon"), (4, "g")]);
    }

    /// Glyphs that draw something else share the replacement by how much each line draws, in whole
    /// words, or in clusters when there are fewer words than lines.
    #[test]
    fn other_glyphs_share_the_replacement_in_whole_words() {
        let line = [(Line, "x"), (No, "x"), (No, "x"), (No, "x")];
        let two: Vec<_> = line.iter().chain(&line).copied().collect();
        assert_eq!(parts("one three four", &two), [(0, "one "), (4, "three four")]);
        assert_eq!(parts("abcd", &two), [(0, "ab"), (4, "cd")]);
        let uneven: Vec<_> = line.iter().copied().chain([(Line, "x")]).collect();
        assert_eq!(parts("aa bb cc dd ee", &uneven), [(0, "aa bb cc dd "), (4, "ee")]);
        // Glyphs that name no character count as one each.
        assert_eq!(parts("abc", &[(Line, ""), (No, ""), (Line, "")]), [(0, "ab"), (2, "c")]);
    }

    /// The styles of a line share its part only between words, and only with a word for each.
    #[test]
    fn other_glyphs_in_several_styles_share_whole_words_only() {
        assert_eq!(parts("one two", &[(Line, "x"), (Along, "x")]), [(0, "one "), (1, "two")]);
        assert_eq!(parts("word", &[(Line, "x"), (Along, "x")]), [(0, "word")]);
        let glyphs = [(Line, "x"), (Along, "x"), (Line, "x"), (Along, "x")];
        assert_eq!(parts("aa bb cc dd", &glyphs), [(0, "aa "), (1, "bb "), (2, "cc "), (3, "dd")]);
        assert_eq!(parts("abcd", &glyphs), [(0, "ab"), (2, "cd")]);
    }

    /// Glyphs that draw something else share no whitespace alone: that at the start goes with the
    /// first word or character, and other whitespace with the one before it.
    #[test]
    fn whitespace_is_no_share_of_its_own() {
        let styles = [(Line, "x"), (Along, "x")];
        assert_eq!(parts(" one", &styles), [(0, " one")]);
        assert_eq!(parts("   a b", &styles), [(0, "   a "), (1, "b")]);
        // Over lines, in whole words and in characters.
        let lines = [(Line, "x"), (Line, "x"), (Line, "x")];
        assert_eq!(parts("   a b", &lines[..2]), [(0, "   a "), (1, "b")]);
        assert_eq!(parts(" ab", &lines[..2]), [(0, " a"), (1, "b")]);
        assert_eq!(parts(" a", &lines[..2]), [(0, " a")]);
        assert_eq!(parts("a b", &lines), [(0, "a b")]);
        assert_eq!(parts("a\n\nb", &lines), [(0, "a\n\nb")]);
        assert_eq!(parts("  ", &lines[..2]), [(0, "  ")]);
        // A no-break space is part of the word after it, and an accent on a space shows.
        assert_eq!(parts("one \u{a0}two", &styles), [(0, "one "), (1, "\u{a0}two")]);
        assert_eq!(parts("x\u{a0}\u{301}", &lines[..2]), [(0, "x"), (1, "\u{a0}\u{301}")]);
        // A space drawn first still takes the one the text starts with.
        assert_eq!(parts(" one two", &[(Line, " "), (Along, "x"), (Along, "x")]), [(0, " "), (1, "one "), (2, "two")]);
    }

    /// Combining marks, joined emoji and characters outside the basic plane are never cut in two.
    #[test]
    fn clusters_are_never_divided() {
        assert_eq!(parts("e\u{301}x", &[(Line, "x"), (Line, "x")]), [(0, "e\u{301}"), (1, "x")]);
        // The accent drawn as a glyph in a style of its own stays with its letter.
        assert_eq!(parts("e\u{301}x", &[(Line, "e"), (Along, "\u{301}"), (Along, "x")]), [(0, "e\u{301}"), (2, "x")]);
        assert_eq!(parts("\u{1d400}\u{1d401}", &[(Line, ""), (Line, "")]), [(0, "\u{1d400}"), (1, "\u{1d401}")]);
        let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}";
        assert_eq!(parts(family, &[(Line, ""), (Line, "")]), [(0, family)]);
    }

    /// The replacement stays whole where no division is sensible.
    #[test]
    fn a_replacement_with_no_sensible_division_stays_whole() {
        // Fewer characters than lines.
        assert_eq!(parts("ab", &[(Line, "x"), (Line, "x"), (Line, "x")]), [(0, "ab")]);
        assert_eq!(parts("a", &[(Line, " "), (Line, "x"), (Line, "x")]), [(1, "a")]);
        // Drawn back along the baseline.
        assert_eq!(parts("aba", &[(Line, "a"), (Along, "b"), (Back, "a")]), [(0, "aba")]);
        // One line and style, or lines that show nothing.
        assert_eq!(parts("ab", &[(Line, "x"), (No, "x")]), [(0, "ab")]);
        assert_eq!(parts("ab", &[(Line, "a"), (Line, " ")]), [(0, "ab")]);
        assert_eq!(parts("ab", &[(Line, " "), (Line, " ")]), [(0, "ab")]);
    }

    /// The first glyph that shows something takes the replacement, or its first part, but for the
    /// whitespace it starts with, which the spaces drawn before that glyph take, each style its own.
    #[test]
    fn only_leading_whitespace_goes_to_the_spaces_drawn_first() {
        let glyphs = [(Line, " "), (No, "a"), (No, "b")];
        assert_eq!(parts("ab", &glyphs), [(1, "ab")]);
        assert_eq!(parts(" ab", &glyphs), [(0, " ab")]);
        // Any space draws any whitespace.
        assert_eq!(parts(" ab", &[(Line, "\u{a0}"), (No, "a"), (No, "b")]), [(0, " ab")]);
        // Spaces in styles of their own, before glyphs that draw the text or others.
        let glyphs = [(Line, " "), (Along, " "), (No, "a"), (No, "b")];
        assert_eq!(parts("  ab", &glyphs), [(0, " "), (1, " ab")]);
        assert_eq!(parts(" ab", &glyphs), [(1, " ab")]);
        assert_eq!(parts(" one", &[(Line, " "), (Along, "x"), (No, "y")]), [(0, " "), (1, "one")]);
        assert_eq!(parts(" ab", &[(Line, " "), (Line, "a"), (No, "b")]), [(0, " "), (1, "ab")]);
        assert_eq!(parts(" ab", &[(Line, " "), (No, " "), (No, "a"), (No, "b")]), [(1, " ab")]);
        // A glyph that stands for nothing between them, as a stroke over the space is.
        let marks = [(" ", true), ("", true), ("a", false)].map(|(own, blank)| Mark { own, start: No, blank });
        assert_eq!(divide(" a", &marks), [(0, 0..2)]);
        assert_eq!(divide("a", &marks), [(2, 0..1)]);
        // Where the rest goes back over itself too.
        assert_eq!(parts(" ab", &[(Line, " "), (Along, "a"), (Back, "b")]), [(0, " "), (1, "ab")]);
        // Right-to-left text is drawn from its end, and its spaces there stay with it.
        assert_eq!(parts("\u{5d0} ", &[(Line, " "), (Along, "\u{5d0}")]), [(1, "\u{5d0} ")]);
        let glyphs = [(Line, " "), (No, "\u{5d1}"), (No, "\u{5d0}")];
        assert_eq!(parts("\u{5d0}\u{5d1} ", &glyphs), [(0, "\u{5d0}\u{5d1} ")]);
        assert_eq!(parts(" \u{5d0}\u{5d1}", &glyphs), [(1, " \u{5d0}\u{5d1}")]);
    }

    /// A space its font draws takes the space it draws in a style of its own, also at the start and the
    /// end of the text. Where the glyphs draw something else, or the text has no space there, it takes
    /// none.
    #[test]
    fn a_space_with_an_outline_takes_its_own_space() {
        let parts = |text: &str, glyphs: &[(Start, &str)], blank: &[usize]| -> Vec<(usize, String)> {
            let marks = glyphs.iter().enumerate().map(|(i, &(start, own))| Mark { own, start, blank: blank.contains(&i) });
            let parts = divide(text, &marks.collect::<Vec<_>>());
            parts.into_iter().map(|(glyph, part)| (glyph, text[part].to_string())).collect()
        };
        let want = |parts: &[(usize, &str)]| parts.iter().map(|(glyph, part)| (*glyph, part.to_string())).collect::<Vec<_>>();
        let styles = [(Line, "a"), (Along, " "), (Along, "b")];
        assert_eq!(parts("a b", &styles, &[]), want(&[(0, "a"), (1, " "), (2, "b")]));
        assert_eq!(parts("a b", &styles, &[1]), want(&[(0, "a "), (2, "b")]));
        assert_eq!(parts("ab", &styles, &[]), want(&[(0, "a"), (2, "b")]));
        // At the end of the text, and at its start after a space that shows nothing.
        assert_eq!(parts("a ", &styles[..2], &[]), want(&[(0, "a"), (1, " ")]));
        // Also where the letter's own stroke, which is blank, is drawn before it.
        assert_eq!(parts("a ", &[(Line, "a"), (No, ""), (Along, " ")], &[1]), want(&[(0, "a"), (2, " ")]));
        assert_eq!(parts("  b", &[(Line, " "), (Along, " "), (Along, "b")], &[0]), want(&[(0, " "), (1, " "), (2, "b")]));
        // Not a line break, which stays with the line before it.
        assert_eq!(parts("a\nb", &[(Line, "a"), (Line, " "), (No, "b")], &[]), want(&[(0, "a\n"), (2, "b")]));
        // Any kind of space draws any other, and one of two characters draws two if the text has them.
        for (text, own, space) in [("a\u{a0}b", " ", "\u{a0}"), ("a b", "\u{a0}", " "), ("a\u{2003} b", "  ", "\u{2003} "), ("a b", "  ", " ")] {
            let glyphs = [(Line, "a"), (Along, own), (Along, "b")];
            assert_eq!(parts(text, &glyphs, &[]), want(&[(0, "a"), (1, space), (2, "b")]), "{text:?} drawn with {own:?}");
        }
        // One that shows nothing leaves another kind to the space that shows.
        let glyphs = [(Line, "a"), (Along, " "), (Along, "\u{a0}"), (Along, "b")];
        assert_eq!(parts("a\u{a0}b", &glyphs, &[1]), want(&[(0, "a"), (2, "\u{a0}"), (3, "b")]));
        // Glyphs that draw something else share the words without it.
        assert_eq!(parts("one two", &[(Line, "x"), (Along, " "), (Along, "x")], &[]), want(&[(0, "one "), (2, "two")]));
        assert_eq!(parts("one", &[(Line, " "), (Along, "x")], &[]), want(&[(1, "one")]));
    }

    /// Right-to-left text is divided over lines, not over the styles of a line, whose drawing order
    /// is not its reading order.
    #[test]
    fn right_to_left_text_is_divided_over_lines_only() {
        let text = "\u{5d0}\u{5d1} \u{5d2}\u{5d3}";
        assert_eq!(parts(text, &[(Line, ""), (Along, "")]), [(0, text)]);
        assert_eq!(parts(text, &[(Line, ""), (Along, ""), (Line, ""), (Back, "")]), [(0, "\u{5d0}\u{5d1} "), (2, "\u{5d2}\u{5d3}")]);
    }

    /// Whitespace and soft hyphens in the replacement are looked through once at most, and not at all
    /// where glyphs draw them. A long run of flags is cut between two of them.
    #[test]
    fn long_runs_are_looked_through_once() {
        let half = [(Line, "\u{ad}")].into_iter().chain(vec![(No, "\u{ad}"); 7_999]);
        let glyphs: Vec<_> = half.clone().chain(half).collect();
        let text = "\u{ad}".repeat(glyphs.len());
        super::SCANNED.set(0);
        let parts_of = parts(&text, &glyphs);
        assert_eq!(parts_of.iter().map(|(glyph, part)| (*glyph, part.chars().count())).collect::<Vec<_>>(), [(0, 8_000), (8_000, 8_000)]);
        assert_eq!(super::SCANNED.get(), 0);
        let text = format!("a{}b", "\u{ad}".repeat(16_000));
        let glyphs: Vec<_> = [(Line, "a"), (Line, "b")].into_iter().chain(vec![(No, "c"); 8_000]).collect();
        assert_eq!(parts(&text, &glyphs).len(), 2);
        assert_eq!(super::SCANNED.get(), text.len() - 2);
        let flags = "\u{1f1e6}\u{1f1e8}".repeat(8_000);
        assert_eq!(parts(&flags, &[(Line, ""), (Line, "")]), [(0, &flags[..flags.len() / 2]), (1, &flags[flags.len() / 2..])]);
    }

    /// The longest replacement over as many lines as a span is divided over keeps every character.
    #[test]
    fn a_long_replacement_over_many_lines_keeps_every_character() {
        let text = "ab cd ".repeat(5_000);
        let glyphs = vec![(Line, "x"); 8_000];
        assert_eq!(parts(&text, &glyphs).len(), 8_000);
        let glyphs = vec![(Line, "-"); 8_000];
        assert_eq!(parts(&text, &glyphs).len(), 8_000);
    }
}
