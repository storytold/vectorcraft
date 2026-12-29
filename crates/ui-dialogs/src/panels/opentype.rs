//! What the dialogs and panels of this crate use of the app's `panels::opentype`.

use vectorcraft_text::{EXTRA_FEATURES, OtFeatures};

/// The choices of Figure, in English.
pub const FIGURES: [&str; 5] = [
    tl_later!("Default Figure"),
    tl_later!("Tabular Lining"),
    tl_later!("Proportional Lining"),
    tl_later!("Proportional Oldstyle"),
    tl_later!("Tabular Oldstyle"),
];

/// The choices of Position, in English.
pub const POSITIONS: [&str; 5] =
    [tl_later!("Default Position"), tl_later!("Superscript"), tl_later!("Subscript"), tl_later!("Numerator"), tl_later!("Denominator")];

/// The features the Position menu's entries after Default Position turn on, in menu order.
pub const POSITION_TAGS: [&str; 4] = ["sups", "subs", "numr", "dnom"];

/// The bit of [`OtFeatures::extra`] that turns `tag` on (0 for a tag outside [`EXTRA_FEATURES`]).
pub fn extra_bit(tag: &str) -> u32 {
    EXTRA_FEATURES.iter().position(|t| *t == tag).map_or(0, |i| 1 << i)
}

/// The Figure menu entry `f` shows: Default Figure, Tabular Lining, Proportional Lining
/// (`pnum` and `lnum`), Proportional Oldstyle or Tabular Oldstyle.
pub fn figure(f: &OtFeatures) -> usize {
    let proportional_lining = extra_bit("pnum") | extra_bit("lnum");
    match (f.tabular_figures, f.oldstyle_figures) {
        (false, false) if f.extra & proportional_lining == proportional_lining => 2,
        (false, false) => 0,
        (true, false) => 1,
        (false, true) => 3,
        (true, true) => 4,
    }
}

/// The Position menu entry `f` shows: Superscript (`sups`), Subscript (`subs`), Numerator
/// (`numr`) or Denominator (`dnom`) when `f` turns that one on, Default Position when it turns
/// none of them on, and `None` when it turns on more than one.
pub fn position(f: &OtFeatures) -> Option<usize> {
    let mut on = POSITION_TAGS.iter().enumerate().filter(|(_, t)| f.extra & extra_bit(t) != 0).map(|(i, _)| i + 1);
    match (on.next(), on.next()) {
        (None, _) => Some(0),
        (Some(i), None) => Some(i),
        (Some(_), Some(_)) => None,
    }
}
