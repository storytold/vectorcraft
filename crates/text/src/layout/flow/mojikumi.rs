use std::collections::BTreeMap;

use vectorcraft_doc::{Mojikumi, MojikumiClass, MojikumiSet, MojikumiSpacing, ParaStyle};

use crate::justify::{Flex, is_format_control};
use crate::shape::{Punct, SGlyph, is_cjk, punct};

use super::super::vertical::is_japanese_letter;
use super::{dot_quarter, em_along, punct_half};

fn class(glyph: &SGlyph) -> Option<MojikumiClass> {
    use MojikumiClass::*;
    let ch = glyph.ch;
    if glyph.len == 0 || glyph.inline.is_some() || glyph.tcy.is_some() || glyph.wari.is_some() || is_format_control(ch) {
        return None;
    }
    match ch {
        '。' | '．' | '｡' => Some(FullStop),
        '、' | '，' | '､' => Some(Comma),
        '・' | '･' => Some(MiddleDot),
        'ぁ'..='ゖ' | 'ゝ' | 'ゞ' => Some(Hiragana),
        'ァ'..='ヺ' | 'ヽ' | 'ヾ' | 'ｦ'..='ﾝ' => Some(Katakana),
        ' ' | '\u{00A0}' | '\u{3000}' => Some(WordSpace),
        '0'..='9' => Some(WesternDigit),
        _ => match punct(ch) {
            Some(Punct::Opening) => Some(OpeningBracket),
            Some(Punct::Closing) => Some(ClosingBracket),
            None if is_cjk(ch) && ch.is_alphabetic() => Some(Ideographic),
            None if !is_cjk(ch) && ch.is_alphabetic() => Some(WesternLetter),
            None => None,
        },
    }
}

/// The class a preset spaces `glyph` by: its [`class`], or, for a character without one, Japanese
/// text for a full-width digit or a character that [`is_japanese_letter`] takes (㎡, ㈱), and a Latin
/// digit for another digit (①, ½, or another script's).
fn preset_class(glyph: &SGlyph) -> Option<MojikumiClass> {
    let own = class(glyph);
    if own.is_some() || glyph.len == 0 || glyph.inline.is_some() || glyph.tcy.is_some() || glyph.wari.is_some() {
        return own;
    }
    let digit = glyph.ch.is_numeric();
    if is_japanese_letter(glyph.ch) || (digit && is_cjk(glyph.ch)) {
        Some(MojikumiClass::Ideographic)
    } else {
        digit.then_some(MojikumiClass::WesternDigit)
    }
}

fn trailing_space(glyph: &SGlyph, lost: bool, vertical: bool) -> f64 {
    if lost { 0.0 } else { punct_half(glyph, Punct::Closing, vertical).or_else(|| dot_quarter(glyph, vertical)).unwrap_or(0.0) }
}

/// The empty space that an opening bracket or a middle dot still has before its ink, in its own
/// advance.
pub(super) fn leading_space(glyph: &SGlyph, vertical: bool) -> f64 {
    let space = punct_half(glyph, Punct::Opening, vertical).or_else(|| dot_quarter(glyph, vertical)).unwrap_or(0.0);
    (space - glyph.lead).max(0.0)
}

/// The spacing between the characters of a paragraph's lines: the rules of its custom set, then the
/// ones of its preset ([`Mojikumi::pair_spacing`]).
#[derive(Clone, Copy, Debug)]
pub(super) struct PairRules<'a> {
    custom: Option<&'a MojikumiSet>,
    preset: Mojikumi,
    /// Whether the preset spaces Latin text after and before Japanese text: not on a side where the
    /// paragraph has its own Before or After Latin Text spacing.
    latin: (bool, bool),
    /// Whether the type is vertical ([`punct_half`]).
    vertical: bool,
}

impl<'a> PairRules<'a> {
    /// The rules of paragraph `para`; `None` without a custom set and with a preset that has none.
    pub(super) fn of(para: &'a ParaStyle, vertical: bool) -> Option<Self> {
        // A preset with rules has one for the text after a comma.
        let preset_spaces = para.mojikumi.pair_spacing(MojikumiClass::Comma, MojikumiClass::Ideographic).is_some();
        (para.mojikumi_set.is_some() || preset_spaces).then(|| Self {
            custom: para.mojikumi_set.as_deref(),
            preset: para.mojikumi,
            latin: (para.mojikumi_before_roman.is_none(), para.mojikumi_after_roman.is_none()),
            vertical,
        })
    }

    /// The rule for two neighboring characters, and whether the preset gives it.
    fn spacing(self, left: &SGlyph, right: &SGlyph) -> Option<(MojikumiSpacing, bool)> {
        let custom = self.custom.and_then(|set| set.spacing(class(left)?, class(right)?));
        if let Some(spacing) = custom {
            return Some((spacing, false));
        }
        // A symbol without a class (…, ？, a quotation mark) is text next to a mark.
        let text = |glyph| is_symbol(glyph).then_some(MojikumiClass::Ideographic);
        let (before, after) = match (preset_class(left), preset_class(right)) {
            (Some(before), Some(after)) => (before, after),
            (Some(before), None) if mark(before) => (before, text(right)?),
            (None, Some(after)) if mark(after) => (text(left)?, after),
            _ => return None,
        };
        let spacing = self.preset.pair_spacing(before, after)?;
        let western = |class| matches!(class, MojikumiClass::WesternLetter | MojikumiClass::WesternDigit);
        let applies = if (western(after) && japanese(before)) || (western(before) && japanese(after)) {
            // Korean takes no space next to Latin text.
            if western(after) { self.latin.0 && is_japanese_letter(left.ch) } else { self.latin.1 && is_japanese_letter(right.ch) }
        } else {
            self.spaces_mark(left, before) && self.spaces_mark(right, after)
        };
        applies.then_some((spacing, true))
    }

    /// Whether the preset spaces `glyph` of class `class`: any text, a full-width mark that has its
    /// own space, and with TsumeGumi one without it too. The other presets leave a mark that
    /// Proportional Metrics set narrower at its width.
    fn spaces_mark(self, glyph: &SGlyph, class: MojikumiClass) -> bool {
        let own_space = match class {
            MojikumiClass::OpeningBracket => punct_half(glyph, Punct::Opening, self.vertical),
            MojikumiClass::ClosingBracket | MojikumiClass::Comma | MojikumiClass::FullStop => punct_half(glyph, Punct::Closing, self.vertical),
            MojikumiClass::MiddleDot => dot_quarter(glyph, self.vertical),
            _ => return true,
        };
        own_space.is_some() || (self.preset == Mojikumi::TsumeGumi && (punct(glyph.ch).is_some() || glyph.ch == '・'))
    }
}

fn mark(class: MojikumiClass) -> bool {
    use MojikumiClass::*;
    matches!(class, OpeningBracket | ClosingBracket | Comma | FullStop | MiddleDot)
}

/// Whether `glyph` is a visible character set on its own in the line: not a space, a tab, a format
/// control, an inline graphic, or part of a tate-chu-yoko or warichu block.
fn is_symbol(glyph: &SGlyph) -> bool {
    let alone = glyph.len > 0 && glyph.inline.is_none() && glyph.tcy.is_none() && glyph.wari.is_none();
    alone && !glyph.ch.is_whitespace() && !glyph.ch.is_control() && !is_format_control(glyph.ch)
}

fn japanese(class: MojikumiClass) -> bool {
    matches!(class, MojikumiClass::Hiragana | MojikumiClass::Katakana | MojikumiClass::Ideographic)
}

/// The em the gap between two characters is measured in when it is the space of a mark, at the scale
/// the mark is set at along the line ([`em_along`]): a middle dot's, else that of the closing mark
/// before the gap, else that of the opening bracket after it. Between two middle dots, each with a
/// quarter em of its own there, it is the mean of theirs. `None` for a gap without a mark.
/// `vertical`: the type is vertical.
fn mark_em(left: &SGlyph, right: &SGlyph, vertical: bool) -> Option<f64> {
    let dot = |glyph: &SGlyph| (glyph.ch == '・').then(|| em_along(glyph, vertical));
    let bracket = |glyph: &SGlyph, kind| (punct(glyph.ch) == Some(kind)).then(|| em_along(glyph, vertical));
    let dots = dot(left).zip(dot(right)).map(|(left, right)| (left + right) * 0.5);
    dots.or_else(|| dot(left)).or_else(|| dot(right)).or_else(|| bracket(left, Punct::Closing)).or_else(|| bracket(right, Punct::Opening))
}

/// The em a custom set's space beside `glyph` at a line's start or end is measured in: the one the
/// own space of a mark is measured in ([`em_along`]), else the em of the glyph's spacing.
/// `vertical`: the type is vertical.
fn edge_em(glyph: &SGlyph, vertical: bool) -> f64 {
    if glyph.ch == '・' || punct(glyph.ch).is_some() { em_along(glyph, vertical) } else { glyph.spacing_em }
}

/// Removes the difference between the glyph's remaining leading space and the custom line-start gap.
/// `vertical`: the line is a column of vertical type ([`punct_half`]).
pub(super) fn start_credit(set: &MojikumiSet, glyph: &SGlyph, vertical: bool) -> Option<f64> {
    let rule = set.spacing(MojikumiClass::LineStart, class(glyph)?)?;
    let desired = rule.ems()[1] * edge_em(glyph, vertical);
    let credit = leading_space(glyph, vertical) - desired;
    credit.is_finite().then(|| credit.min(glyph.adv.max(0.0)))
}

/// Preferred advance change and the remaining room to adjust one controlled gap.
#[derive(Clone, Copy, Debug)]
pub(super) struct PairSpacing {
    pub change: f64,
    pub stretch: f64,
    pub shrink: f64,
    priority: u8,
    /// The preset gives the gap its range: on a justified line it takes its share of the room left
    /// once every gap is at its maximum. A custom set's gap stays at its maximum.
    pub preset: bool,
    /// The [`SGlyph::lead`] of the mark after the gap without the space that the gap takes off it,
    /// which it has again at the start of a line. `None` when the gap takes nothing off it.
    pub own_lead: Option<f64>,
    /// Before a mark with space of its own left, the space left after the character before the gap:
    /// a justified line that closes the gap closes this first, then the mark's. `None` before any
    /// other character.
    pub before_mark: Option<f64>,
    /// `shrink` and `before_mark` by the rule alone, before the advances of the characters beside the
    /// gap limit them.
    unlimited: (f64, Option<f64>),
}

/// The gap before glyph `index` in `pairs`, which holds the gap after each glyph.
pub(super) fn pair_before(pairs: Option<&[Option<PairSpacing>]>, index: usize) -> Option<PairSpacing> {
    pairs?.get(index.checked_sub(1)?).copied().flatten()
}

/// Adjustment ranges for a line boundary already measured at its desired spacing. `vertical`: the
/// line is a column of vertical type.
pub(super) fn edge_spacing(set: &MojikumiSet, glyph: &SGlyph, start: bool, advance: f64, vertical: bool) -> Option<PairSpacing> {
    let class = class(glyph)?;
    let rule = if start { set.spacing(MojikumiClass::LineStart, class)? } else { set.spacing(class, MojikumiClass::LineEnd)? };
    let em = edge_em(glyph, vertical);
    let [minimum, desired, maximum] = rule.ems().map(|value| value * em);
    let shrink = (desired - minimum).max(0.0).min(advance.max(0.0));
    [minimum, desired, maximum, advance].into_iter().all(f64::is_finite).then(|| PairSpacing {
        change: 0.0,
        stretch: (maximum - desired).max(0.0),
        shrink,
        priority: rule.priority(),
        preset: false,
        own_lead: None,
        before_mark: None,
        unlimited: (shrink, None),
    })
}

/// Applies preferred spacing between two characters of one line. Returns each change in advance
/// so it can be removed when those characters end up on different lines. `rules` holds whether the
/// type is vertical ([`punct_half`]), and `flex` how far a justified line may scale each glyph.
///
/// In a left-to-right paragraph (`rtl` false) the space before an opening bracket or a middle dot
/// comes off that mark, once the space after the character before it is used up: each keeps its ink
/// in its own advance, where the caret and the selection are.
pub(super) fn space_pairs(
    rules: PairRules<'_>,
    sg: &mut [SGlyph],
    flex: &[Flex],
    compressed: &[bool],
    wakan: &[f64],
    rtl: bool,
) -> Vec<Option<PairSpacing>> {
    let vertical = rules.vertical;
    let mut pairs = vec![None; sg.len()];
    for (index, pair) in pairs.iter_mut().enumerate().take(sg.len().saturating_sub(1)) {
        let (left, right) = sg.split_at_mut(index + 1);
        let (Some(left), Some(right)) = (left.last_mut(), right.first_mut()) else { continue };
        if left.byte == right.byte || left.keeps_next || left.level != right.level {
            continue;
        }
        let Some((spacing, preset)) = rules.spacing(left, right) else { continue };
        let em = match mark_em(left, right, vertical) {
            Some(em) => em,
            None if is_cjk(right.ch) && !is_cjk(left.ch) => right.spacing_em,
            None => left.spacing_em,
        };
        let before_right = leading_space(right, vertical);
        let after_left = trailing_space(left, compressed.get(index).copied().unwrap_or(false), vertical) + wakan.get(index).copied().unwrap_or(0.0);
        let existing = after_left + before_right;
        let [minimum, desired, maximum] = spacing.ems().map(|value| value * em);
        let rtl_pair = left.level.is_rtl();
        let available = if rtl_pair { right.adv.min(left.adv) } else { left.adv }.max(0.0);
        let own = if rtl || rtl_pair { 0.0 } else { before_right.min(right.adv.max(0.0)) };
        let from_right = (existing - desired - after_left).max(0.0).min(own);
        let change = (desired - existing + from_right).max(-available);
        if change.is_finite() && from_right.is_finite() {
            let own_lead = (from_right > 0.0).then_some(right.lead);
            left.adv += change;
            right.adv -= from_right;
            right.lead += from_right;
            let actual = existing + change - from_right;
            let closes = (actual - minimum).max(0.0);
            let shrink = closes.min((available + change).max(0.0) + own - from_right);
            let before_mark = (own > from_right).then_some((after_left + change).max(0.0));
            *pair = Some(PairSpacing {
                change,
                stretch: (maximum - actual).max(0.0),
                shrink,
                priority: spacing.priority(),
                preset,
                own_lead,
                before_mark,
                unlimited: (if rtl_pair { shrink } else { closes }, before_mark),
            });
        }
    }
    keep_advances(&mut pairs, sg, flex, vertical);
    pairs
}

/// How much of the advance of glyph `index` a justified line at Minimum Glyph Scaling takes off.
pub(super) fn scaling_loss(flex: &[Flex], index: usize) -> f64 {
    flex.get(index).map_or(0.0, |flex| flex.glyph.1.max(0.0))
}

/// How much of the advance of glyph `index` a justified line at Minimum Glyph Scaling and Minimum
/// Letter Spacing takes off. A gap after the glyph that Mojikumi controls (`controlled`) takes no
/// letter spacing.
pub(super) fn narrowing_loss(flex: &[Flex], index: usize, controlled: bool) -> f64 {
    let letter = flex.get(index).filter(|_| !controlled).map_or(0.0, |flex| flex.letter.1.max(0.0));
    scaling_loss(flex, index) + letter
}

/// Limits each gap's shrink to the advance before it and the leading space of the mark after it,
/// both as they are when the line sets its glyphs at Minimum Glyph Scaling.
/// The mark can give up only the advance available both when the next gap stays on the line
/// and when a line break removes that gap's change and trims the mark's trailing space.
/// The next gap can use any advance that this gap cannot take from the mark.
fn keep_advances(pairs: &mut [Option<PairSpacing>], sg: &[SGlyph], flex: &[Flex], vertical: bool) {
    let mut reserved = 0.0;
    for index in 0..pairs.len() {
        let before = std::mem::take(&mut reserved);
        let from_mark = mark_room(pairs, sg, flex, index, vertical);
        let (Some(Some(pair)), Some(left)) = (pairs.get_mut(index), sg.get(index)) else { continue };
        let room = (left.adv - scaling_loss(flex, index) - before).max(0.0);
        if let (Some(after), Some(mark)) = (pair.before_mark, sg.get(index + 1)) {
            let after = after.min(room);
            pair.before_mark = Some(after);
            let own = leading_space(mark, vertical).min(mark.adv.max(0.0));
            pair.shrink = pair.shrink.min(room + from_mark);
            reserved = own.min((pair.shrink - after).max(0.0));
        } else {
            pair.shrink = pair.shrink.min(room);
        }
    }
}

/// How much of its leading space the mark after gap `index` can give up, whether or not a line ends
/// after the mark, and with its letter spacing and glyph scaling at their Minimum.
fn mark_room(pairs: &[Option<PairSpacing>], sg: &[SGlyph], flex: &[Flex], index: usize, vertical: bool) -> f64 {
    let Some(mark) = sg.get(index + 1) else { return 0.0 };
    let next_change = pairs.get(index + 1).and_then(Option::as_ref).map_or(0.0, |pair| pair.change);
    let range = flex.get(index + 1).copied().unwrap_or_default();
    let loss = scaling_loss(flex, index + 1);
    let scale = if range.width > 0.0 { (1.0 - loss / range.width).max(0.0) } else { 1.0 };
    let narrowed = mark.adv - loss - range.letter.1.max(0.0);
    let advance = narrowed.min(narrowed - next_change - trailing_space(mark, false, vertical)).max(0.0);
    (leading_space(mark, vertical) * scale).min(advance)
}

/// The gap after glyph `index` when that glyph starts a line and has `advance` left there. The gap
/// closes no further than that advance at Minimum Glyph Scaling and the space it takes off the mark
/// after it. The gap before the glyph is not on the line, so nothing of the advance is kept for it.
pub(super) fn line_start_gap(
    pairs: &[Option<PairSpacing>],
    sg: &[SGlyph],
    flex: &[Flex],
    index: usize,
    advance: f64,
    vertical: bool,
) -> Option<PairSpacing> {
    let mut gap = pairs.get(index).copied().flatten()?;
    let advance = (advance - scaling_loss(flex, index)).max(0.0);
    let from_mark = gap.before_mark.map_or(0.0, |after| (gap.shrink - after).max(0.0).min(mark_room(pairs, sg, flex, index, vertical)));
    let (shrink, before_mark) = gap.unlimited;
    gap.before_mark = before_mark.map(|after| after.min(advance));
    gap.shrink = shrink.min(advance + from_mark);
    Some(gap)
}

/// The logical gap between neighboring drawing clusters, stored on the last glyph of the
/// logically earlier cluster.
pub(super) fn drawn_pair_index(sg: &[SGlyph], drawn_first: usize, drawn_next: usize) -> Option<usize> {
    if drawn_first.checked_add(1) == Some(drawn_next) {
        return Some(drawn_first);
    }
    let left_byte = sg.get(drawn_next)?.byte;
    let right_byte = sg.get(drawn_first)?.byte;
    if left_byte >= right_byte || !sg[drawn_next].level.is_rtl() || sg[drawn_next].level != sg[drawn_first].level {
        return None;
    }
    let left_end = drawn_next + sg[drawn_next..drawn_first].iter().take_while(|glyph| glyph.byte == left_byte).count();
    (sg.get(left_end)?.byte == right_byte).then_some(left_end - 1)
}

/// During breaking a gap belongs to the glyph that ends it in logical order, so wrapping can
/// remove it. Once the line has been broken, give a reversed gap to the glyph before it in
/// drawing order. Gaps split by a line break remain on their logical glyph for the end trim.
pub(super) fn relocate_rtl_pairs(sg: &mut [SGlyph], drawn: &[usize], pairs: &[Option<PairSpacing>]) {
    for pair in drawn.windows(2) {
        let [first, next] = [pair[0], pair[1]];
        if first > next
            && let Some(index) = drawn_pair_index(sg, first, next)
            && let Some(spacing) = pairs.get(index).copied().flatten()
        {
            sg[index].adv -= spacing.change;
            sg[first].adv += spacing.change;
        }
    }
}

/// Shares room among the line's controlled gaps in priority order. Gaps at the same priority
/// move by the same fraction of their available range. Other spacing can use the room left over.
pub(super) fn fit_pairs(pairs: &[Option<PairSpacing>], room: f64) -> Vec<Option<f64>> {
    let grow = room > 0.0;
    let capacity = |pair: PairSpacing| if grow { pair.stretch } else { pair.shrink };
    let mut shares = BTreeMap::<u8, f64>::new();
    for &pair in pairs.iter().flatten() {
        *shares.entry(pair.priority).or_default() += capacity(pair);
    }
    let mut remaining = if room.is_finite() { room.abs() } else { 0.0 };
    for value in shares.values_mut() {
        let used = remaining.min(*value);
        let share = if *value > 0.0 { used / *value } else { 0.0 };
        *value = if grow { share } else { -share };
        remaining -= used;
    }
    pairs.iter().map(|pair| pair.map(|pair| capacity(pair) * shares[&pair.priority])).collect()
}

/// The adjustment removed from the final glyph to use the custom set's rule for the line boundary.
/// If no custom set has a rule for that boundary, the built-in rule still applies. `vertical`: the
/// line is a column of vertical type ([`punct_half`]).
pub(super) fn end_credit(
    set: Option<&MojikumiSet>,
    glyph: &SGlyph,
    lost: bool,
    wakan: f64,
    existing_credit: f64,
    pair_change: f64,
    vertical: bool,
) -> f64 {
    let desired = set.zip(class(glyph)).and_then(|(set, class)| set.spacing(class, MojikumiClass::LineEnd));
    let edge_credit =
        desired.map_or(existing_credit, |spacing| trailing_space(glyph, lost, vertical) + wakan - spacing.ems()[1] * edge_em(glyph, vertical));
    (edge_credit + pair_change).min(glyph.adv.max(0.0))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::{PathData, Point, Rect};
    use kurbo::Shape;
    use vectorcraft_doc::{CharStyle, Composer, Justify, Mojikumi, MojikumiSpacing, SingleWordJustify, TextKind, TextObject};

    use super::{MojikumiClass, MojikumiSet, PairSpacing, fit_pairs};
    use crate::{FontDb, layout};

    #[test]
    fn custom_mojikumi_sets_pair_and_line_end_spacing_independently() {
        use MojikumiClass::{LineEnd, WesternDigit, WesternLetter};

        let mut text = TextObject::point(Point::ZERO, "A1", CharStyle { size: 20.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let mut set = MojikumiSet::new("Test spacing".into(), Mojikumi::None);
        set.set_spacing(WesternLetter, WesternDigit, MojikumiSpacing::new(250, 250, 250, 0).unwrap());
        set.set_spacing(WesternDigit, LineEnd, MojikumiSpacing::new(100, 100, 100, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));
        let custom = layout(FontDb::global(), &text);

        assert_eq!(custom.glyphs.len(), 2);
        assert!((custom.glyphs[1].origin.x - original.glyphs[1].origin.x - 5.0).abs() < 0.01);
        assert!((custom.glyphs[1].advance - original.glyphs[1].advance - 2.0).abs() < 0.01);
    }

    #[test]
    fn custom_mojikumi_line_start_moves_the_first_glyph_and_its_following_text() {
        use MojikumiClass::{LineStart, WesternLetter};

        let mut text = TextObject::point(Point::ZERO, "A1", CharStyle { size: 20.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let mut set = MojikumiSet::new("Test spacing".into(), Mojikumi::None);
        set.set_spacing(LineStart, WesternLetter, MojikumiSpacing::new(200, 200, 200, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));

        let custom = layout(FontDb::global(), &text);
        let first_shift = custom.glyphs[0].outline.bounding_box().x0 - original.glyphs[0].outline.bounding_box().x0;
        let next_shift = custom.glyphs[1].origin.x - original.glyphs[1].origin.x;
        assert!((first_shift - 4.0).abs() < 0.01);
        assert!((next_shift - 4.0).abs() < 0.01);
    }

    #[test]
    fn custom_mojikumi_rtl_pair_spacing_moves_the_second_drawn_letter() {
        use MojikumiClass::WesternLetter;
        let mut text = TextObject::point(Point::ZERO, "אב", CharStyle { size: 20.0, ..CharStyle::default() });
        text.para.justify = Justify::Left;
        let original = layout(FontDb::global(), &text);
        let mut set = MojikumiSet::new("RTL gap".into(), Mojikumi::None);
        set.set_spacing(WesternLetter, WesternLetter, MojikumiSpacing::new(250, 250, 250, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));
        let custom = layout(FontDb::global(), &text);
        assert_eq!(custom.glyphs.len(), 2);
        let separation = |glyphs: &[crate::PositionedGlyph]| glyphs[1].origin.x - glyphs[0].origin.x;
        assert!((separation(&custom.glyphs) - separation(&original.glyphs) - 5.0).abs() < 0.01);
    }

    /// The space at a right-to-left line's end is at its left edge, not between its last letters.
    #[test]
    fn custom_mojikumi_rtl_line_end_spacing_keeps_the_letters_together() {
        use MojikumiClass::{LineEnd, WesternLetter};
        let mut text = TextObject::point(Point::ZERO, "אב", CharStyle { size: 20.0, ..CharStyle::default() });
        text.para.justify = Justify::Left;
        let original = layout(FontDb::global(), &text);
        let mut set = MojikumiSet::new("RTL end".into(), Mojikumi::None);
        set.set_spacing(WesternLetter, LineEnd, MojikumiSpacing::new(250, 250, 250, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));
        let custom = layout(FontDb::global(), &text);
        let shift = |k: usize| custom.glyphs[k].outline.bounding_box().x0 - original.glyphs[k].outline.bounding_box().x0;
        assert!((shift(0) - 5.0).abs() < 0.01, "the last letter is 5 pt from the edge: {}", shift(0));
        assert!((shift(1) - shift(0)).abs() < 0.01, "the letters keep their distance: {} and {}", shift(0), shift(1));
    }

    #[test]
    fn mojikumi_justification_uses_priorities_and_stays_within_each_pairs_range() {
        let gap = |stretch, shrink, priority| {
            let unlimited = (shrink, None);
            Some(PairSpacing { change: 0.0, stretch, shrink, priority, preset: false, own_lead: None, before_mark: None, unlimited })
        };
        let pairs = [gap(4.0, 1.0, 2), gap(2.0, 2.0, 1), None, gap(4.0, 4.0, 1), gap(0.0, 0.0, 0)];
        assert_eq!(fit_pairs(&pairs, 3.0), [Some(0.0), Some(1.0), None, Some(2.0), Some(0.0)]);
        assert_eq!(fit_pairs(&pairs, 15.0), [Some(4.0), Some(2.0), None, Some(4.0), Some(0.0)]);
        assert_eq!(fit_pairs(&pairs, -7.0), [Some(-1.0), Some(-2.0), None, Some(-4.0), Some(0.0)]);
    }

    #[test]
    fn justified_mojikumi_line_edges_share_room_in_priority_order() {
        use MojikumiClass::{LineEnd, LineStart, WesternDigit, WesternLetter};

        let mut text = TextObject::point(Point::ZERO, "A1", CharStyle { size: 20.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let line = &original.lines[0];
        let width = line.x1 - line.x0 + 5.0;
        text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 100.0).to_path(0.1)) };
        text.para.justify = Justify::JustifyAll;
        text.para.justification.single_word = SingleWordJustify::FullJustify;
        let mut set = MojikumiSet::new("Edge priority".into(), Mojikumi::None);
        set.set_spacing(LineStart, WesternLetter, MojikumiSpacing::new(0, 0, 100, 0).unwrap());
        set.set_spacing(WesternDigit, LineEnd, MojikumiSpacing::new(0, 0, 300, 1).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));

        let custom = layout(FontDb::global(), &text);
        assert_eq!(custom.glyphs.len(), 2);
        assert!((custom.glyphs[1].origin.x - original.glyphs[1].origin.x - 2.0).abs() < 0.01);
        assert!((custom.glyphs[1].advance - original.glyphs[1].advance - 3.0).abs() < 0.01);
    }

    /// The last line of Justify Left type and a word set with Single Word Justification's Align Left
    /// are not spread, but the every-line composer closes their gaps to fit them on one line.
    #[test]
    fn an_aligned_line_closes_custom_mojikumi_gaps_to_fit() {
        use MojikumiClass::{LineEnd, WesternDigit};

        let mut text = TextObject::point(Point::ZERO, "A1", CharStyle { size: 20.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let width = original.lines[0].x1 - original.lines[0].x0 + 5.0;
        text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 100.0).to_path(0.1)) };
        text.para.composer = Composer::EveryLine;
        let mut set = MojikumiSet::new("Line end".into(), Mojikumi::None);
        set.set_spacing(WesternDigit, LineEnd, MojikumiSpacing::new(0, 500, 500, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));
        for (justify, single_word) in [(Justify::JustifyLeft, SingleWordJustify::FullJustify), (Justify::JustifyAll, SingleWordJustify::AlignLeft)] {
            text.para.justify = justify;
            text.para.justification.single_word = single_word;
            let custom = layout(FontDb::global(), &text);
            assert_eq!(custom.lines.len(), 1);
            let line = &custom.lines[0];
            assert!((line.x1 - line.x0 - width).abs() < 0.01, "{justify:?}: {} in {width}", line.x1 - line.x0);
        }
    }

    /// An aligned line whose characters fit keeps its gaps when only the tracking after its last
    /// character passes the frame's edge.
    #[test]
    fn tracking_after_an_aligned_line_closes_no_custom_mojikumi_gap() {
        use MojikumiClass::{LineEnd, WesternDigit};

        let mut text = TextObject::point(Point::ZERO, "A1", CharStyle { size: 20.0, tracking: 100.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let line = &original.lines[0];
        assert!(line.trailing > 1.5, "tracking follows the line's last character: {}", line.trailing);
        let width = line.x1 - line.x0 - line.trailing + 11.0;
        text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 100.0).to_path(0.1)) };
        text.para.composer = Composer::EveryLine;
        text.para.justify = Justify::JustifyRight;
        let mut set = MojikumiSet::new("Line end".into(), Mojikumi::None);
        set.set_spacing(WesternDigit, LineEnd, MojikumiSpacing::new(0, 500, 500, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));
        let custom = layout(FontDb::global(), &text);
        assert!((custom.glyphs[1].advance - original.glyphs[1].advance - 10.0).abs() < 0.01);
    }

    /// A custom set with no rule for the text leaves a justified right-to-left paragraph to the
    /// composer it has: its lines break where they do with the set's base.
    #[test]
    fn a_custom_mojikumi_set_without_rules_keeps_right_to_left_line_breaks() {
        let words = "שלום עולם זה משפט ארוך של מילים קצרות וארוכות שנשבר לכמה שורות בתוך מסגרת צרה";
        let mut text = TextObject::point(Point::ZERO, words, CharStyle { size: 20.0, ..CharStyle::default() });
        text.para.composer = Composer::EveryLine;
        text.para.justify = Justify::JustifyRight;
        let ends = |text: &TextObject| layout(FontDb::global(), text).lines.iter().map(|line| line.end).collect::<Vec<_>>();
        let mut composed_differently = false;
        for width in (90..240).step_by(10) {
            text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, f64::from(width), 1000.0).to_path(0.1)) };
            text.para.mojikumi_set = None;
            let base = ends(&text);
            text.para.mojikumi_set = Some(Arc::new(MojikumiSet::new("No rules".into(), Mojikumi::None)));
            assert_eq!(ends(&text), base, "{width} pt");
            text.para.composer = Composer::SingleLine;
            composed_differently |= ends(&text) != base;
            text.para.composer = Composer::EveryLine;
        }
        assert!(composed_differently, "the two composers break the text differently at one width at least");
    }

    /// A right-aligned line whose gaps cannot close far enough keeps its right edge at the frame's.
    #[test]
    fn a_line_too_wide_for_its_custom_mojikumi_gaps_keeps_its_alignment() {
        use MojikumiClass::{LineEnd, WesternDigit};

        // Area type sets no line in room narrower than the type's ascent (20 pt here): "A1" is too short.
        let mut text = TextObject::point(Point::ZERO, "A111", CharStyle { size: 20.0, tracking: -100.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let line = &original.lines[0];
        assert!(line.trailing < -1.5, "tracking closes the line's last character up: {}", line.trailing);
        // The line fits with its last tracking and is a point too wide as it is drawn, without it.
        let width = line.x1 - line.x0 - line.trailing - 1.0;
        text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 100.0).to_path(0.1)) };
        text.para.composer = Composer::EveryLine;
        text.para.justify = Justify::JustifyRight;
        let mut set = MojikumiSet::new("Fixed".into(), Mojikumi::None);
        set.set_spacing(WesternDigit, LineEnd, MojikumiSpacing::new(0, 0, 0, 0).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));
        let custom = layout(FontDb::global(), &text);
        assert_eq!(custom.lines.len(), 1);
        assert_eq!(custom.glyphs.len(), 4);
        let last = &custom.glyphs[3];
        let right = last.origin.x + last.advance - custom.lines[0].trailing;
        assert!((right - width).abs() < 0.01, "right edge at {right} in a {width} wide frame");
    }

    /// A hyphenated line takes neither the set's line-end spacing after its last letter nor the
    /// change to the gap the hyphen splits: it is as wide as the same letters and a hyphen typed.
    #[test]
    fn a_hyphen_takes_the_place_of_custom_mojikumi_line_end_spacing() {
        use MojikumiClass::{LineEnd, WesternLetter};

        let mut set = MojikumiSet::new("Hyphen".into(), Mojikumi::None);
        // The gap is wider than a hyphen: the last letter fits only with the hyphen in its place.
        set.set_spacing(WesternLetter, WesternLetter, MojikumiSpacing::new(500, 500, 500, 0).unwrap());
        set.set_spacing(WesternLetter, LineEnd, MojikumiSpacing::new(500, 500, 500, 0).unwrap());
        let mut text = TextObject::point(Point::ZERO, "hyphen-", CharStyle { size: 20.0, ..CharStyle::default() });
        text.para.mojikumi_set = Some(Arc::new(set));
        let typed = layout(FontDb::global(), &text);
        let typed = typed.lines[0].x1 - typed.lines[0].x0;

        let para = text.para.clone();
        text = TextObject::point(Point::ZERO, "hyphenation", CharStyle { size: 20.0, ..CharStyle::default() });
        text.para = para;
        text.para.hyphenate = true;
        text.para.justify = Justify::Left;
        text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, typed + 2.0, 100.0).to_path(0.1)) };
        crate::hyphen::with_hyphenation_exceptions_for_test("hyphen-ation", || {
            for composer in [Composer::SingleLine, Composer::EveryLine] {
                text.para.composer = composer;
                let custom = layout(FontDb::global(), &text);
                let line = &custom.lines[0];
                assert_eq!(line.end, "hyphen".len(), "{composer:?}");
                assert!((line.x1 - line.x0 - typed).abs() < 1.0, "{composer:?}: {} for {typed}", line.x1 - line.x0);
            }
        });
    }

    #[test]
    fn custom_mojikumi_stretches_controlled_gaps_in_justified_area_type() {
        use MojikumiClass::{WesternDigit, WesternLetter};

        let mut text = TextObject::point(Point::ZERO, "A1B2", CharStyle { size: 20.0, ..CharStyle::default() });
        let original = layout(FontDb::global(), &text);
        let first_line = &original.lines[0];
        let width = first_line.x1 - first_line.x0 + 7.5;
        text.kind = TextKind::Area { frame: PathData::from_bezpath(&Rect::new(0.0, 0.0, width, 100.0).to_path(0.1)) };
        text.para.justify = Justify::JustifyAll;
        text.para.justification.single_word = SingleWordJustify::FullJustify;
        let mut set = MojikumiSet::new("Test spacing".into(), Mojikumi::None);
        set.set_spacing(WesternLetter, WesternDigit, MojikumiSpacing::new(0, 0, 250, 1).unwrap());
        text.para.mojikumi_set = Some(Arc::new(set));

        let custom = layout(FontDb::global(), &text);
        assert_eq!(custom.glyphs.len(), 4);
        for index in [0, 2] {
            assert!((custom.glyphs[index].advance - original.glyphs[index].advance - 3.75).abs() < 0.01);
        }
        assert!((custom.lines[0].x1 - custom.lines[0].x0 - width).abs() < 0.01);
    }
}
