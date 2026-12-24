//! Selection of source artwork for each Repeater placement.

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceSelection {
    /// Put all the source artwork in each placement, as older documents do.
    #[default]
    Together,
    /// Place each source in order, starting over after the last one.
    Cycle,
    /// Select one source per placement with a reproducible seed.
    Random,
    /// Map sampled luminance from dark to light to the first through last source.
    Backdrop,
}

impl SourceSelection {
    /// The single source to place, or `None` to place the whole source list.
    ///
    /// Use the placement's stable ordinal before clipping or culling, so hiding a
    /// placement does not change the source artwork of its neighbors.
    pub fn index(self, count: usize, ordinal: u64, seed: u64, luminance: Option<f64>) -> Option<usize> {
        if count == 0 {
            return None;
        }
        let cycle = (ordinal % count as u64) as usize;
        match self {
            Self::Together => None,
            Self::Cycle => Some(cycle),
            Self::Random => Some(random_index(seed, ordinal, count)),
            Self::Backdrop => {
                let index =
                    luminance.filter(|tone| tone.is_finite()).map_or(cycle, |tone| ((tone.clamp(0.0, 1.0) * count as f64) as usize).min(count - 1));
                Some(index)
            }
        }
    }
}

fn random_index(seed: u64, ordinal: u64, count: usize) -> usize {
    // Index directly into the SplitMix64 sequence so lookup order cannot change a placement.
    let mut word = seed.wrapping_add(ordinal.wrapping_add(1).wrapping_mul(0x9e37_79b9_7f4a_7c15));
    word = (word ^ (word >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    word = (word ^ (word >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((((word ^ (word >> 31)) as u128) * count as u128) >> 64) as usize
}

#[cfg(test)]
mod tests {
    use super::SourceSelection;

    #[test]
    fn retained_source_order_cycles_and_older_defaults_keep_sources_together() {
        assert_eq!(SourceSelection::default().index(3, 9, 0, None), None);
        assert_eq!(SourceSelection::Cycle.index(3, 3, 0, None), SourceSelection::Cycle.index(3, 0, 0, None));
        assert_eq!(SourceSelection::Cycle.index(0, 9, 0, None), None);
    }

    #[test]
    fn random_source_choice_is_stable_when_placements_are_skipped() {
        let choose = |index, seed| SourceSelection::Random.index(4, index, seed, None);
        let before: Vec<_> = (0..32).map(|index| choose(index, 42)).collect();
        let after: Vec<_> = (0..32).step_by(3).map(|index| choose(index, 42)).collect();
        assert_eq!(after, before.iter().step_by(3).copied().collect::<Vec<_>>());
        assert_ne!(before, (0..32).map(|index| choose(index, 43)).collect::<Vec<_>>());
    }

    #[test]
    fn backdrop_sources_follow_luminance_and_missing_samples_cycle() {
        let choose = |luminance| SourceSelection::Backdrop.index(4, 2, 0, luminance);
        assert_eq!(choose(Some(0.0)), Some(0));
        assert_eq!(choose(Some(1.0)), Some(3));
        assert_eq!(choose(Some(f64::NAN)), choose(None));
        assert_eq!(choose(None), SourceSelection::Cycle.index(4, 2, 0, None));
    }
}
