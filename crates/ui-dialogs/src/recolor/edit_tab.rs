//! What the dialogs and panels of this crate use of the app's `dialogs::recolor::edit_tab`.

/// The name of row `row` in the wheel's menus, the bars, the chips and the Prominent Colors bar: "Color N".
pub fn color_name(row: usize) -> String {
    format!("{} {}", tl!("Color"), row + 1)
}
