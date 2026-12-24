//! Renaming with F2 in the preset lists. A list opens a field over a preset's name wherever its source's `can_rename`
//! does not answer false, so a list that takes no name from the field turns it off: one that renames in an Options
//! dialog asks [`renamed_preset`] instead, and one of fixed presets is a [`fixed_presets`].

use std::hash::Hash;

use craft::ui::contract::{MemoProps, lead_position};
use craft::ui::patterns::presets::{PresetBrowser, PresetFns, PresetRow, PresetSource};
use craft::ui::runtime::env::Env;
use craft::ui::runtime::keys::{self, Intent};
use craft::ui::runtime::measure;
use egui::Ui;

/// The rows `rows` of a list that only picks a preset: none is renamed or deleted there.
pub(crate) fn fixed_presets<K>(rows: &[PresetRow<K>]) -> PresetSource<'_, K>
where
    K: Clone + PartialEq + MemoProps + Send + Sync + 'static,
{
    PresetSource::new(rows, PresetFns::new(|rows: &&[PresetRow<K>], _| rows.to_vec()).can_rename(|_, _| false).can_delete(|_, _| false))
}

/// The preset F2 asks to rename in the browser with the id `browser`: the one with the keyboard cursor, which the
/// arrows move without selecting. `None` while the key did not reach the browser's list in this pass, and on a group.
/// The key is taken here, so it renames once.
///
/// Called after the browser showed `source`, whose `can_rename` answers false, with its groups open and no search.
pub(super) fn renamed_preset<K>(ui: &Ui, browser: egui::Id, source: &PresetSource<'_, K>) -> Option<K>
where
    K: Clone + Eq + Hash + Send + Sync + MemoProps + 'static,
{
    let ctx = ui.ctx();
    if measure::active(ctx) {
        return None;
    }
    let list = PresetBrowser::<K>::list_id(browser);
    let mut intents = keys::intents_of(ctx, Some(list), false);
    if !intents.take(Intent::Rename) {
        return None;
    }
    keys::settle(ctx, Some(list), &intents);
    // The cursor's position counts the group rows, as the source's rows do.
    let rows = source.rows(ctx, &Env::of(ui));
    let row = rows.get(lead_position(ctx, list)?)?;
    (!row.is_group()).then(|| row.key.clone())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The presets of a list that only picks take neither a new name nor a Delete.
    #[test]
    fn fixed_presets_are_neither_renamed_nor_deleted() {
        let rows = [PresetRow::group(0u32, "Library", 0), PresetRow::item(1u32, "Preset", 1)];
        let source = fixed_presets(&rows);
        for row in &rows {
            assert!(!source.can_rename(&row.key), "{} takes no name", row.label);
            assert!(!source.can_delete(&row.key), "{} is not deleted", row.label);
        }
    }
}
