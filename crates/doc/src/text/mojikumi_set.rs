//! Custom Mojikumi sets describe the spacing between neighboring character classes.
//!
//! Spacing values are stored in thousandths of an em. See the settings described at
//! <https://helpx.adobe.com/illustrator/desktop/design-with-text/fonts-and-scripts/mojikumi-and-kinsoku-settings.html>.

use std::collections::BTreeMap;
use std::mem::size_of;

use serde::{Deserialize, Serialize};

use super::{Mojikumi, ParaStyle};

/// A character or a line boundary in a custom Japanese composition rule.
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MojikumiClass {
    LineStart,
    OpeningBracket,
    ClosingBracket,
    FullStop,
    Comma,
    MiddleDot,
    Hiragana,
    Katakana,
    Ideographic,
    WesternLetter,
    WesternDigit,
    WordSpace,
    LineEnd,
}

impl MojikumiClass {
    const ALL: [Self; 13] = {
        use MojikumiClass::*;
        [
            LineStart,
            OpeningBracket,
            ClosingBracket,
            FullStop,
            Comma,
            MiddleDot,
            Hiragana,
            Katakana,
            Ideographic,
            WesternLetter,
            WesternDigit,
            WordSpace,
            LineEnd,
        ]
    };
}

/// The allowed spacing for a pair, and when to adjust it relative to other pairs.
/// A lower priority number is adjusted before a higher one.
#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(try_from = "SpacingValues", into = "SpacingValues")]
pub struct MojikumiSpacing(SpacingValues);

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize, Deserialize)]
struct SpacingValues {
    minimum: u16,
    desired: u16,
    maximum: u16,
    priority: u8,
}

impl MojikumiSpacing {
    /// Creates a rule if its preferred gap is within the permitted range.
    pub fn new(minimum: u16, desired: u16, maximum: u16, priority: u8) -> Option<Self> {
        let values = SpacingValues { minimum, desired, maximum, priority };
        Self::try_from(values).ok()
    }

    /// Returns minimum, desired, and maximum spacing, in ems.
    pub fn ems(self) -> [f64; 3] {
        [self.0.minimum, self.0.desired, self.0.maximum].map(|value| f64::from(value) / 1000.0)
    }

    pub fn priority(self) -> u8 {
        self.0.priority
    }

    const fn preset(minimum: u16, desired: u16, maximum: u16, priority: u8) -> Self {
        Self(SpacingValues { minimum, desired, maximum, priority })
    }
}

/// The spacing a preset gives the pairs of characters inside a line.
struct PresetSpacing {
    /// Before an opening bracket and after a closing one.
    bracket: MojikumiSpacing,
    /// After a comma.
    comma: MojikumiSpacing,
    /// After a full stop: before an opening bracket, and before other text.
    full_stop: [MojikumiSpacing; 2],
    /// On each side of a middle dot.
    middle_dot: MojikumiSpacing,
    /// Between two middle dots, each with its own space.
    middle_dots: MojikumiSpacing,
    /// Between Japanese text and a Latin letter, and a digit.
    latin: [MojikumiSpacing; 2],
}

/// The published table gives the space after a full stop priority 0, which is adjusted last: 5 here,
/// after the priorities 1 to 4 of the other pairs.
const ZENKAKU_OR_HANKAKU: PresetSpacing = PresetSpacing {
    bracket: MojikumiSpacing::preset(0, 500, 500, 3),
    comma: MojikumiSpacing::preset(0, 500, 500, 2),
    full_stop: [MojikumiSpacing::preset(0, 500, 500, 3), MojikumiSpacing::preset(0, 500, 500, 5)],
    middle_dot: MojikumiSpacing::preset(0, 250, 250, 1),
    middle_dots: MojikumiSpacing::preset(0, 500, 500, 1),
    latin: [MojikumiSpacing::preset(0, 0, 125, 4), MojikumiSpacing::preset(0, 0, 125, 4)],
};

const TSUME_GUMI: PresetSpacing = PresetSpacing {
    bracket: MojikumiSpacing::preset(0, 0, 500, 3),
    comma: MojikumiSpacing::preset(0, 0, 500, 2),
    full_stop: [MojikumiSpacing::preset(0, 125, 500, 1), MojikumiSpacing::preset(0, 125, 500, 1)],
    middle_dot: MojikumiSpacing::preset(0, 0, 250, 4),
    middle_dots: MojikumiSpacing::preset(0, 0, 500, 4),
    latin: [MojikumiSpacing::preset(0, 0, 125, 1), MojikumiSpacing::preset(0, 0, 125, 1)],
};

const BETA_GUMI: PresetSpacing = PresetSpacing {
    bracket: MojikumiSpacing::preset(0, 500, 500, 2),
    comma: MojikumiSpacing::preset(0, 500, 500, 3),
    full_stop: [MojikumiSpacing::preset(125, 500, 500, 4), MojikumiSpacing::preset(125, 500, 500, 4)],
    middle_dot: MojikumiSpacing::preset(0, 250, 250, 1),
    middle_dots: MojikumiSpacing::preset(0, 500, 500, 1),
    latin: [MojikumiSpacing::preset(125, 125, 250, 4), MojikumiSpacing::preset(0, 0, 125, 4)],
};

/// Two brackets that open together, or closing marks in a row, stand next to each other.
const SOLID: MojikumiSpacing = MojikumiSpacing::preset(0, 0, 0, 5);

impl Mojikumi {
    /// The space between two characters inside a line, for the presets that give it a range:
    /// GyomatsuYakumonoZenkakuOrHankaku, TsumeGumi and BetaGumi. `None` for a pair the preset leaves
    /// alone, for a line's start and end, and for every other preset.
    ///
    /// The values and priorities are the ones published in the Japanese typography guide, pp. 38 to
    /// 40 (<https://download.adobe.com/pub/adobe/jp/pdf/2604/Ai_Mojikumi_Guide.pdf#page=38>). The guide
    /// has no entry for marks in a row: the solid setting of brackets and closing marks and the space
    /// next to a middle dot there are VectorCraft's own.
    pub fn pair_spacing(self, before: MojikumiClass, after: MojikumiClass) -> Option<MojikumiSpacing> {
        use MojikumiClass::*;
        let preset = match self {
            Mojikumi::GyomatsuYakumonoZenkakuOrHankaku => &ZENKAKU_OR_HANKAKU,
            Mojikumi::TsumeGumi => &TSUME_GUMI,
            Mojikumi::BetaGumi => &BETA_GUMI,
            Mojikumi::None
            | Mojikumi::LineEndHalf
            | Mojikumi::YakumonoHankaku
            | Mojikumi::GyomatsuYakumonoHankaku
            | Mojikumi::GyomatsuYakumonoZenkaku
            | Mojikumi::YakumonoZenkaku => return None,
        };
        let latin = |class| match class {
            WesternLetter => Some(preset.latin[0]),
            WesternDigit => Some(preset.latin[1]),
            _ => None,
        };
        match (before, after) {
            (LineStart | LineEnd | WordSpace, _) | (_, LineStart | LineEnd | WordSpace) => None,
            (MiddleDot, MiddleDot) => Some(preset.middle_dots),
            (MiddleDot, _) | (_, MiddleDot) => Some(preset.middle_dot),
            (OpeningBracket, OpeningBracket) | (ClosingBracket | Comma | FullStop, ClosingBracket | Comma | FullStop) => Some(SOLID),
            (FullStop, OpeningBracket) => Some(preset.full_stop[0]),
            (FullStop, _) => Some(preset.full_stop[1]),
            (Comma, _) => Some(preset.comma),
            (OpeningBracket, _) | (_, ClosingBracket | Comma | FullStop) => None,
            (ClosingBracket, _) | (_, OpeningBracket) => Some(preset.bracket),
            (Hiragana | Katakana | Ideographic, western) => latin(western),
            (western, Hiragana | Katakana | Ideographic) => latin(western),
            (WesternLetter | WesternDigit, WesternLetter | WesternDigit) => None,
        }
    }

    /// The space the preset gives any two neighbors, a line's start and end among them: the range of
    /// [`Self::pair_spacing`], and otherwise the empty part of the marks' own width that the preset
    /// leaves, with the space between Japanese and Latin text.
    pub fn full_spacing(self, before: MojikumiClass, after: MojikumiClass) -> MojikumiSpacing {
        use MojikumiClass::*;
        if let Some(spacing) = self.pair_spacing(before, after) {
            return spacing;
        }
        let half_width = matches!(self, Mojikumi::YakumonoHankaku | Mojikumi::TsumeGumi);
        let mark = |class| matches!(class, OpeningBracket | ClosingBracket | FullStop | Comma);
        let closing = |class| matches!(class, ClosingBracket | FullStop | Comma);
        // Line-end Punctuation Half Width gives marks in a row one half em between them.
        let shared = self == Mojikumi::LineEndHalf && mark(before) && mark(after);
        let (flush_start, half_end) = match self {
            // A closing mark that ends a line is full width where it fits, and half width where it does not.
            Mojikumi::GyomatsuYakumonoZenkakuOrHankaku | Mojikumi::BetaGumi if closing(before) && after == LineEnd => {
                return MojikumiSpacing::preset(0, 500, 500, 3);
            }
            Mojikumi::GyomatsuYakumonoZenkakuOrHankaku | Mojikumi::BetaGumi => (true, false),
            Mojikumi::LineEndHalf | Mojikumi::GyomatsuYakumonoHankaku => (true, true),
            _ => (false, false),
        };
        let trailing = match before {
            _ if half_width => 0,
            ClosingBracket | FullStop | Comma if shared || (half_end && after == LineEnd) => 0,
            ClosingBracket | FullStop | Comma => 500,
            MiddleDot if self == Mojikumi::GyomatsuYakumonoHankaku && after == LineEnd => 0,
            MiddleDot => 250,
            _ => 0,
        };
        let leading = match after {
            _ if half_width => 0,
            OpeningBracket if (flush_start && before == LineStart) || (shared && before == OpeningBracket) => 0,
            OpeningBracket => 500,
            MiddleDot => 250,
            _ => 0,
        };
        let paragraph = ParaStyle { mojikumi: self, ..ParaStyle::default() };
        let western = |class| match class {
            WesternLetter => paragraph.mojikumi_roman_spacing(),
            WesternDigit => paragraph.mojikumi_digit_spacing(),
            _ => (0, 0),
        };
        let between = match (before, after) {
            (Hiragana | Katakana | Ideographic, after) => western(after).0,
            (before, Hiragana | Katakana | Ideographic) => western(before).1,
            _ => 0,
        };
        let space = trailing + leading + between;
        MojikumiSpacing::preset(space, space, space, 0)
    }
}

impl From<MojikumiSpacing> for SpacingValues {
    fn from(spacing: MojikumiSpacing) -> Self {
        spacing.0
    }
}

impl TryFrom<SpacingValues> for MojikumiSpacing {
    type Error = &'static str;

    fn try_from(spacing: SpacingValues) -> Result<Self, Self::Error> {
        if (spacing.minimum..=spacing.maximum).contains(&spacing.desired) {
            Ok(Self(spacing))
        } else {
            Err("Mojikumi spacing must satisfy minimum <= desired <= maximum")
        }
    }
}

/// A document's named custom set. Pairs without a rule take the spacing of its base preset.
#[derive(Clone, Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MojikumiSet {
    pub name: String,
    pub base: Mojikumi,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    rules: BTreeMap<MojikumiClass, BTreeMap<MojikumiClass, MojikumiSpacing>>,
}

impl MojikumiSet {
    pub fn new(name: String, base: Mojikumi) -> Self {
        Self { name, base, rules: BTreeMap::new() }
    }

    pub fn spacing(&self, before: MojikumiClass, after: MojikumiClass) -> Option<MojikumiSpacing> {
        self.rules.get(&before)?.get(&after).copied()
    }

    /// The space between two neighbors: the set's own rule, else its base preset's ([`Mojikumi::full_spacing`]).
    pub fn full_spacing(&self, before: MojikumiClass, after: MojikumiClass) -> MojikumiSpacing {
        self.spacing(before, after).unwrap_or_else(|| self.base.full_spacing(before, after))
    }

    /// Compares the base, the full spacing of all pairs, the priority of adjustable gaps and which pairs have a rule:
    /// a justified line opens a gap that comes from the base further, and one with a rule only as far as it says. The
    /// names are ignored.
    pub fn has_same_spacing(&self, other: &Self) -> bool {
        self.base == other.base
            && MojikumiClass::ALL.into_iter().all(|before| {
                MojikumiClass::ALL.into_iter().all(|after| {
                    let own = self.full_spacing(before, after);
                    let theirs = other.full_spacing(before, after);
                    let range = own.ems();
                    range == theirs.ems()
                        && (range[0] == range[2] || own.priority() == theirs.priority())
                        && self.spacing(before, after).is_some() == other.spacing(before, after).is_some()
                })
            })
    }

    pub fn set_spacing(&mut self, before: MojikumiClass, after: MojikumiClass, spacing: MojikumiSpacing) {
        self.rules.entry(before).or_default().insert(after, spacing);
    }

    /// Takes the rule of a pair out, which then has the spacing of the base preset.
    pub fn remove_spacing(&mut self, before: MojikumiClass, after: MojikumiClass) {
        if let Some(next) = self.rules.get_mut(&before) {
            next.remove(&after);
            if next.is_empty() {
                self.rules.remove(&before);
            }
        }
    }

    /// The pairs with a rule of their own.
    pub fn pairs(&self) -> impl Iterator<Item = (MojikumiClass, MojikumiClass)> + '_ {
        self.rules.iter().flat_map(|(before, next)| next.keys().map(|after| (*before, *after)))
    }

    /// Whether a rule names a line's end as its first class or a line's start as its second: no text
    /// has such a pair.
    pub fn has_misplaced_line_edge(&self) -> bool {
        self.rules.contains_key(&MojikumiClass::LineEnd) || self.rules.values().any(|next| next.contains_key(&MojikumiClass::LineStart))
    }

    /// Approximate the storage used by the name and the entries in the two levels of maps.
    pub(crate) fn heap_bytes(&self) -> usize {
        let entry = 2 * size_of::<usize>();
        self.name.capacity()
            + self.rules.len() * (entry + size_of::<BTreeMap<MojikumiClass, MojikumiSpacing>>())
            + self.rules.values().map(|next| next.len() * (entry + size_of::<MojikumiSpacing>())).sum::<usize>()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    #[test]
    fn custom_mojikumi_spacing_round_trips_by_ordered_pair() {
        use MojikumiClass::{ClosingBracket, Hiragana, LineEnd};

        let mut set = MojikumiSet::new("Editorial".into(), Mojikumi::LineEndHalf);
        let spacing = MojikumiSpacing::new(0, 250, 500, 3).unwrap();
        let fixed = MojikumiSpacing::new(100, 100, 100, 1).unwrap();
        set.set_spacing(Hiragana, ClosingBracket, spacing);
        set.set_spacing(ClosingBracket, LineEnd, fixed);

        let saved = serde_json::to_string(&set).unwrap();
        let loaded: MojikumiSet = serde_json::from_str(&saved).unwrap();
        assert_eq!(loaded, set);
        assert_eq!(loaded.spacing(Hiragana, ClosingBracket).unwrap().ems(), [0.0, 0.25, 0.5]);
        assert_eq!(loaded.spacing(ClosingBracket, LineEnd).unwrap().priority(), 1);
        assert_eq!(loaded.spacing(ClosingBracket, Hiragana), None);
    }

    /// A set whose last rule was taken out equals one that never had a rule, so saving it changes nothing.
    #[test]
    fn a_removed_rule_leaves_no_trace_in_the_set() {
        use MojikumiClass::{Comma, FullStop, LineEnd};

        let plain = MojikumiSet::new("Editorial".into(), Mojikumi::BetaGumi);
        let mut set = plain.clone();
        let spacing = MojikumiSpacing::new(0, 250, 500, 3).unwrap();
        set.set_spacing(Comma, LineEnd, spacing);
        set.set_spacing(FullStop, LineEnd, spacing);
        set.remove_spacing(Comma, LineEnd);
        set.remove_spacing(LineEnd, Comma);
        assert_eq!(set.pairs().collect::<Vec<_>>(), [(FullStop, LineEnd)]);
        set.remove_spacing(FullStop, LineEnd);
        assert_eq!(set, plain);
    }

    #[test]
    fn mojikumi_set_spacing_comparison_checks_adjustment_and_rules() {
        use MojikumiClass::{Comma, Hiragana, Ideographic, LineEnd, WesternDigit, WesternLetter};

        let mut own = MojikumiSet::new("Editorial".into(), Mojikumi::BetaGumi);
        own.set_spacing(WesternLetter, WesternDigit, MojikumiSpacing::new(100, 100, 100, 1).unwrap());
        let mut other = own.clone();
        other.name = "Book".into();
        other.set_spacing(WesternLetter, WesternDigit, MojikumiSpacing::new(100, 100, 100, 2).unwrap());
        assert!(own.has_same_spacing(&other));

        let mut adjusted = other.clone();
        let MojikumiSpacing(spacing) = own.full_spacing(Comma, LineEnd);
        adjusted.set_spacing(Comma, LineEnd, MojikumiSpacing(SpacingValues { priority: spacing.priority + 1, ..spacing }));
        assert!(!own.has_same_spacing(&adjusted));

        // A rule holds a gap that a justified line opens without it, also when it has the base's own spacing.
        for (before, after) in [(Hiragana, Ideographic), (Comma, Ideographic), (Comma, LineEnd), (WesternDigit, WesternLetter)] {
            let mut ruled = other.clone();
            ruled.set_spacing(before, after, own.full_spacing(before, after));
            assert!(!own.has_same_spacing(&ruled), "{before:?} {after:?}");
            assert!(!ruled.has_same_spacing(&own), "{before:?} {after:?}");
        }

        other.set_spacing(WesternLetter, WesternDigit, MojikumiSpacing::new(200, 200, 200, 1).unwrap());
        assert!(!own.has_same_spacing(&other));
        let plain = MojikumiSet::new("Plain".into(), Mojikumi::None);
        let mut different_base = plain.clone();
        different_base.base = Mojikumi::BetaGumi;
        assert!(!plain.has_same_spacing(&different_base));
    }

    /// Every preset keeps its saved name, and the values the three presets with a range give each
    /// pair are in order.
    #[test]
    fn mojikumi_presets_give_pairs_ordered_ranges() {
        use MojikumiClass::*;
        for (name, preset, latin) in [
            ("gyomatsuYakumonoZenkakuOrHankaku", Mojikumi::GyomatsuYakumonoZenkakuOrHankaku, [0.0, 0.0, 0.125]),
            ("tsumeGumi", Mojikumi::TsumeGumi, [0.0, 0.0, 0.125]),
            ("betaGumi", Mojikumi::BetaGumi, [0.125, 0.125, 0.25]),
        ] {
            assert_eq!(serde_json::to_value(preset).unwrap(), name);
            assert_eq!(serde_json::from_value::<Mojikumi>(name.into()).unwrap(), preset);
            assert_eq!(preset.pair_spacing(Hiragana, WesternLetter).unwrap().ems(), latin, "{name}");
            assert_eq!(preset.pair_spacing(Comma, LineEnd), None, "{name}");
            for before in MojikumiClass::ALL {
                for after in MojikumiClass::ALL {
                    if let Some(spacing) = preset.pair_spacing(before, after) {
                        let [minimum, desired, maximum] = spacing.ems();
                        assert!(minimum <= desired && desired <= maximum, "{name} {before:?} {after:?}");
                    }
                }
            }
        }
        assert_eq!(Mojikumi::YakumonoHankaku.pair_spacing(Comma, Ideographic), None);
        // The least space after a full stop gives way to the middle dot's space and to marks in a row.
        let after_full_stop =
            |preset: Mojikumi| [Ideographic, MiddleDot, ClosingBracket].map(|after| preset.pair_spacing(FullStop, after).unwrap().ems());
        assert_eq!(after_full_stop(Mojikumi::BetaGumi), [[0.125, 0.5, 0.5], [0.0, 0.25, 0.25], [0.0; 3]]);
        assert_eq!(after_full_stop(Mojikumi::TsumeGumi), [[0.0, 0.125, 0.5], [0.0, 0.0, 0.25], [0.0; 3]]);
    }

    /// `full_spacing` has a value for every pair: the set's rule, then the preset's range, then the
    /// empty part of the marks' width with the space next to Latin text.
    #[test]
    fn full_mojikumi_spacing_names_the_space_of_pairs_without_a_rule() {
        use MojikumiClass::*;
        let thousandths = |preset: Mojikumi, before, after| preset.full_spacing(before, after).ems().map(|em| (em * 1000.0) as u16);
        assert_eq!(thousandths(Mojikumi::None, FullStop, MiddleDot), [750; 3], "half an em after the stop, a quarter before the dot");
        assert_eq!(thousandths(Mojikumi::GyomatsuYakumonoZenkaku, Hiragana, WesternDigit), [250; 3]);
        assert_eq!(thousandths(Mojikumi::BetaGumi, Comma, LineEnd), [0, 500, 500], "full width where the line has room for it");
        assert_eq!(
            thousandths(Mojikumi::BetaGumi, Comma, Hiragana),
            Mojikumi::BetaGumi.pair_spacing(Comma, Hiragana).unwrap().ems().map(|em| (em * 1000.0) as u16)
        );

        let mut set = MojikumiSet::new("Editorial".into(), Mojikumi::YakumonoHankaku);
        let own = MojikumiSpacing::new(0, 100, 200, 1).unwrap();
        set.set_spacing(Comma, LineEnd, own);
        assert_eq!(set.full_spacing(Comma, LineEnd), own);
        assert_eq!(set.full_spacing(FullStop, LineEnd), Mojikumi::YakumonoHankaku.full_spacing(FullStop, LineEnd));
    }

    #[test]
    fn custom_mojikumi_spacing_rejects_an_inverted_range() {
        assert_eq!(MojikumiSpacing::new(500, 250, 1000, 1), None);
        assert_eq!(MojikumiSpacing::new(0, 250, 100, 1), None);
        let spacing = serde_json::json!({"minimum": 500, "desired": 300, "maximum": 200, "priority": 1});
        assert!(serde_json::from_value::<MojikumiSpacing>(spacing).is_err());
    }

    #[test]
    fn a_paragraph_saves_custom_mojikumi_with_a_compatible_builtin_fallback() {
        let mut set = MojikumiSet::new("Editorial".into(), Mojikumi::LineEndHalf);
        set.set_spacing(MojikumiClass::Ideographic, MojikumiClass::Comma, MojikumiSpacing::new(0, 200, 350, 2).unwrap());
        let set = Arc::new(set);
        let paragraph = ParaStyle { mojikumi: Mojikumi::LineEndHalf, mojikumi_set: Some(set.clone()), ..ParaStyle::default() };

        let mut saved = serde_json::to_value(&paragraph).unwrap();
        assert_eq!(saved["mojikumi"], "lineEndHalf");
        let loaded: ParaStyle = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(loaded, paragraph);

        saved.as_object_mut().unwrap().remove("mojikumi_set");
        let preset_only: ParaStyle = serde_json::from_value(saved).unwrap();
        assert_eq!(preset_only.mojikumi, set.base);
        assert!(preset_only.mojikumi_set.is_none());
    }

    #[test]
    fn a_document_saves_unused_custom_mojikumi_sets() {
        let mut document = crate::Document::new(200.0, 100.0);
        assert!(serde_json::to_value(&document).unwrap().get("mojikumi_sets").is_none());
        let mut set = MojikumiSet::new("Editorial".into(), Mojikumi::YakumonoHankaku);
        set.set_spacing(MojikumiClass::Comma, MojikumiClass::LineEnd, MojikumiSpacing::new(50, 150, 200, 1).unwrap());
        document.mojikumi_sets.push(set.clone());

        let saved = serde_json::to_value(&document).unwrap();
        let loaded: crate::Document = serde_json::from_value(saved).unwrap();
        assert_eq!(loaded.mojikumi_sets.as_slice(), &[set]);
    }
}
