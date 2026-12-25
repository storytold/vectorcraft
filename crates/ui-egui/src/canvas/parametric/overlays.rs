//! Canvas visibility is transient. It never changes the solved rules or the active tool.
use super::{Kind, Kind::*};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Ord, PartialOrd)]
pub(super) enum Group {
    Linear,
    Angular,
    Circular,
    CurveLength,
    ShapeSize,
    Relations,
}

impl Group {
    pub const ALL: [Self; 6] = [Self::Linear, Self::Angular, Self::Circular, Self::CurveLength, Self::ShapeSize, Self::Relations];

    pub fn for_kind(kind: Kind) -> Self {
        match kind {
            Distance | DistanceX | DistanceY | DistanceToLine | DoubledDistance => Self::Linear,
            Angle => Self::Angular,
            Radius | Diameter | Clearance => Self::Circular,
            ArcLength => Self::CurveLength,
            ProfileFirst | ProfileSecond => Self::ShapeSize,
            _ => Self::Relations,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Linear => tl!("Linear"),
            Self::Angular => tl!("Angular"),
            Self::Circular => tl!("Circular"),
            Self::CurveLength => tl!("Curve Length"),
            Self::ShapeSize => tl!("Shape Size"),
            Self::Relations => tl!("Relation Icons"),
        }
    }
}

#[derive(Default)]
pub(super) struct Visibility {
    paused: bool,
    excluded: BTreeSet<Group>,
}

impl Visibility {
    pub fn visible(&self, group: Group) -> bool {
        !self.paused && !self.excluded.contains(&group)
    }

    pub fn hidden(&self) -> bool {
        self.paused || self.excluded.len() == Group::ALL.len()
    }

    pub fn toggle_all(&mut self) {
        if self.excluded.len() == Group::ALL.len() {
            self.excluded.clear();
        } else {
            self.paused = !self.paused;
        }
    }

    pub fn set(&mut self, group: Group, visible: bool) {
        // Checking one box while paused should reveal only that group.
        if self.paused {
            self.excluded = Group::ALL.into_iter().collect();
            self.paused = false;
        }
        if visible {
            self.excluded.remove(&group);
        } else {
            self.excluded.insert(group);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_rules_have_a_visibility_group() {
        for &kind in Kind::ALL {
            assert_eq!(Group::for_kind(kind) != Group::Relations, kind.dimension());
        }
        for (group, count) in Group::ALL.into_iter().zip([5, 1, 3, 1, 2, 19]) {
            assert_eq!(Kind::ALL.iter().filter(|&&k| Group::for_kind(k) == group).count(), count);
        }
    }

    #[test]
    fn eye_restores_a_subset_and_can_recover_from_an_empty_selection() {
        let mut view = Visibility::default();
        view.set(Group::Linear, false);
        view.set(Group::Relations, false);
        view.toggle_all();
        assert!(view.hidden());
        for group in Group::ALL {
            assert!(!view.visible(group), "{group:?} is still visible");
        }
        view.toggle_all();
        for g in Group::ALL {
            assert_eq!(view.visible(g), !matches!(g, Group::Linear | Group::Relations));
        }
        view.toggle_all();
        view.set(Group::Linear, true);
        assert_eq!(Group::ALL.into_iter().filter(|&g| view.visible(g)).collect::<Vec<_>>(), [Group::Linear]);
        view.set(Group::Linear, false);
        assert!(view.hidden());
        view.toggle_all();
        assert!(!view.hidden());
        for group in Group::ALL {
            assert!(view.visible(group), "{group:?} was not restored");
        }
    }
}
