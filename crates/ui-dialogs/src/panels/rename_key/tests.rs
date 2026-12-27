use super::*;
use craft::ui::patterns::presets::PresetRow;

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
