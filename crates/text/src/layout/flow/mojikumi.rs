use vectorcraft_doc::{MojikumiClass, MojikumiSet};

use crate::justify::is_format_control;
use crate::shape::{Punct, SGlyph, is_cjk, punct};

use super::{dot_quarter, punct_half};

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

fn trailing_space(glyph: &SGlyph, lost: bool) -> f64 {
    if lost { 0.0 } else { punct_half(glyph, Punct::Closing).or_else(|| dot_quarter(glyph)).unwrap_or(0.0) }
}

fn leading_space(glyph: &SGlyph) -> f64 {
    let space = punct_half(glyph, Punct::Opening).or_else(|| dot_quarter(glyph)).unwrap_or(0.0);
    (space - glyph.lead).max(0.0)
}

/// Applies preferred spacing between two characters of one line. Returns each change in advance
/// so it can be removed when those characters end up on different lines.
pub(super) fn space_pairs(set: &MojikumiSet, sg: &mut [SGlyph], compressed: &[bool], wakan: &[f64]) -> Vec<f64> {
    let mut changes = vec![0.0; sg.len()];
    for (index, change) in changes.iter_mut().enumerate().take(sg.len().saturating_sub(1)) {
        let (left, right) = sg.split_at_mut(index + 1);
        let (Some(left), Some(right)) = (left.last_mut(), right.first()) else { continue };
        if left.byte == right.byte || left.keeps_next || left.level != right.level {
            continue;
        }
        let Some(spacing) = class(left).zip(class(right)).and_then(|(left, right)| set.spacing(left, right)) else { continue };
        let em = if is_cjk(right.ch) && !is_cjk(left.ch) { right.spacing_em } else { left.spacing_em };
        let existing =
            trailing_space(left, compressed.get(index).copied().unwrap_or(false)) + leading_space(right) + wakan.get(index).copied().unwrap_or(0.0);
        let desired = spacing.ems()[1] * em;
        let delta = (desired - existing).max(-left.adv.max(0.0));
        if delta.is_finite() {
            *change = delta;
            left.adv += delta;
        }
    }
    changes
}

/// The adjustment removed from the final glyph to use this set's rule for the line boundary.
/// If the set leaves that boundary alone, the built-in rule still applies.
pub(super) fn end_credit(set: &MojikumiSet, glyph: &SGlyph, lost: bool, wakan: f64, existing_credit: f64, pair_change: f64) -> f64 {
    let desired = class(glyph).and_then(|class| set.spacing(class, MojikumiClass::LineEnd));
    let edge_credit = desired.map_or(existing_credit, |spacing| trailing_space(glyph, lost) + wakan - spacing.ems()[1] * glyph.spacing_em);
    (edge_credit + pair_change).min(glyph.adv.max(0.0))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft_geom::Point;
    use vectorcraft_doc::{CharStyle, Mojikumi, MojikumiSpacing, TextObject};

    use super::{MojikumiClass, MojikumiSet};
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
}
