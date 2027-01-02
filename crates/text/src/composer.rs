//! Adapters from VectorCraft's shaped glyphs to the shared paragraph composer.

use crate::justify::Flex;
use crate::shape::SGlyph;
pub(crate) use craft::text::composer::{CustomSpacing, DetailedBreakpoint as Breakpoint, DetailedParams as Params, Exhausted, Measure};
use craft::text::composer::{Flexibility, Glyph, Spacing, SpacingFlex};

fn spacing<'a>((flex, custom): (&'a [Flex], &'a [CustomSpacing])) -> Spacing<'a, Flex> {
    let spacing = Spacing::new(flex, custom);
    #[cfg(test)]
    let spacing = spacing.with_candidate_callback(|| crate::layout::count_layout_work(1));
    spacing
}

pub(crate) fn compose(
    g: &[SGlyph],
    width: &dyn Fn(usize) -> f64,
    start: &dyn Fn(usize) -> f64,
    end: &dyn Fn(usize) -> f64,
    cands: &[Breakpoint],
    flex: (&[Flex], &[CustomSpacing]),
    params: &Params,
) -> Option<Vec<(usize, bool)>> {
    craft::text::composer::compose_detailed(g, width, start, end, cands, spacing(flex), params)
}

pub(crate) fn compose_with<M: Measure>(
    g: &[SGlyph],
    measure: &mut M,
    start: &dyn Fn(usize) -> f64,
    end: &dyn Fn(usize) -> f64,
    cands: &[Breakpoint],
    flex: (&[Flex], &[CustomSpacing]),
    params: &Params,
) -> Option<Vec<(usize, bool)>> {
    craft::text::composer::compose_detailed_with(g, measure, start, end, cands, spacing(flex), params)
}

impl Glyph for SGlyph {
    fn advance(&self) -> f64 {
        self.adv
    }
    fn is_space(&self) -> bool {
        SGlyph::is_space(self)
    }
    fn is_soft_hyphen(&self) -> bool {
        SGlyph::is_soft_hyphen(self)
    }
    fn is_word_space(&self) -> bool {
        crate::justify::is_word_space(self)
    }
    fn limits_letter_shrink(&self, previous: Option<&Self>) -> bool {
        previous.is_none_or(|before| before.byte != self.byte) && !self.continues_tcy() && !crate::justify::is_format_control(self.ch)
    }
}

impl Flexibility for Flex {
    fn stretch(&self) -> f64 {
        Flex::stretch(self)
    }
    fn shrink(&self) -> f64 {
        Flex::shrink(self)
    }
    fn spacing(&self) -> SpacingFlex {
        SpacingFlex { word: self.word, letter: self.letter, glyph: self.glyph }
    }
}
