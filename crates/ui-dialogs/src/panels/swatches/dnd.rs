//! What the dialogs and panels of this crate use of the app's `panels::swatches::dnd`.

use super::{Document, Swatch, SwatchIndex};
use std::sync::Weak;
use vectorcraft_color::{Color, SwatchGroup};
use vectorcraft_engine::{DocState, HistoryEntry, HistorySteps};

/// A row dragged from the list as it was when the drag started: its swatch or its colour group.
#[derive(Clone, PartialEq)]
pub enum HeldRow {
    /// A swatch.
    Swatch(Swatch),
    /// A color group.
    Group(SwatchGroup),
}

impl HeldRow {
    /// Row `name` of `d`: its swatch, else the color group of that name. With no index, looks directly in `d`.
    pub fn of(d: &Document, index: Option<&SwatchIndex>, name: &str) -> Option<Self> {
        match index.map_or_else(|| d.swatch(name), |index| index.swatch(d, name)) {
            Some(w) => Some(HeldRow::Swatch(w.clone())),
            None => index
                .map_or_else(|| d.swatch_groups.iter().find(|g| g.name == name), |index| index.groups(d, name).next())
                .cloned()
                .map(HeldRow::Group),
        }
    }
    /// Whether `d` holds this row unchanged. With no index, looks directly in `d`.
    pub fn unchanged_in(&self, d: &Document, index: Option<&SwatchIndex>) -> bool {
        match self {
            HeldRow::Swatch(w) => index.map_or_else(|| d.swatch(&w.name), |index| index.swatch(d, &w.name)) == Some(w),
            HeldRow::Group(g) => index.map_or_else(|| d.swatch_groups.iter().any(|x| x == g), |index| index.groups(d, &g.name).any(|x| x == g)),
        }
    }
}

/// The newest undo step of `st` and the one under it, and the next redo step and the one under it
/// ([`HistoryEntry::serial`]), 0 for none.
pub fn steps(st: &DocState) -> [u64; 4] {
    let serial = |list: &HistorySteps, back: usize| list.len().checked_sub(back).and_then(|i| list.get(i)).map_or(0, HistoryEntry::serial);
    let h = &st.history;
    [serial(&h.undo, 1), serial(&h.undo, 2), serial(&h.redo, 1), serial(&h.redo, 2)]
}

/// The rows a drag from the list carries, in the order of its names, and the document (`uid`, and
/// its count of File › Revert) and the state and undo history they were last checked against. A
/// row is `None` once a state of the document since the drag started did not hold it unchanged:
/// deleted, edited, or deleted and made again under its name, also with the same paint.
#[derive(Clone, Default)]
pub struct HeldRows {
    /// The document's uid.
    pub uid: u64,
    /// The document's count of File › Revert.
    pub reverts: u64,
    /// The document's state when the rows were last checked.
    pub doc: Weak<Document>,
    /// The newest undo step of the document and the one under it, and the next redo step and the
    /// one under it ([`steps`]).
    pub steps: [u64; 4],
    /// The rows by name.
    pub rows: Vec<(String, Option<HeldRow>)>,
    /// For each row, whether the document undoing the newest step gives back (that step's
    /// document) holds it unchanged.
    pub back: Vec<bool>,
    /// The solid color that the grabbed swatch gave art when the drag started: a tint of its base's color, and for a
    /// Lab spot color that the document shows in CMYK that CMYK color. `None` for the other rows.
    pub shown: Option<Color>,
}

impl PartialEq for HeldRows {
    fn eq(&self, other: &Self) -> bool {
        self.uid == other.uid
            && self.reverts == other.reverts
            && self.doc.ptr_eq(&other.doc)
            && self.steps == other.steps
            && self.rows == other.rows
            && self.back == other.back
            && self.shown == other.shown
    }
}

impl std::fmt::Debug for HeldRows {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let held: Vec<(&str, bool)> = self.rows.iter().map(|(n, r)| (n.as_str(), r.is_some())).collect();
        f.debug_struct("HeldRows").field("uid", &self.uid).field("steps", &self.steps).field("held", &held).finish_non_exhaustive()
    }
}
