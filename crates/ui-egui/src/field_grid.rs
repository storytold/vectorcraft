//! The grids that lay fields and buttons out side by side in dialogs and panels, and the fields that fill their places.
//!
//! [`field_pair`] is for a dialog, whose fields need a wide place each. [`halves`] is for a panel: its two columns stay
//! beside each other as long as the fields in them fit. [`controls_line`] keeps buttons at the width of their labels, and
//! [`bar_lines`] does so in a bar.

use craft::behavior::ColumnWidth;
use craft::ui::contract::{Bind, Entry, FieldLayout, Gap, Props as _, Show as _, ShowContainer as _, Sizing, WrapWidth};
use craft::ui::display::Text;
use craft::ui::form::Field;
use craft::ui::layout::CellAlign;
use craft::ui::layout_components::{Grid, Row};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::{Env, InBar, with_values};
use craft::ui::text::TextField;

#[cfg(test)]
mod tests;

/// Two fields beside each other, which share the width.
const FIELD_PAIR: [ColumnWidth; 2] = [ColumnWidth::fill(1.), ColumnWidth::fill(1.)];

/// A part that takes the width left by the controls at the end of its line.
pub(crate) const LINE: [ColumnWidth; 2] = [ColumnWidth::fill(1.), ColumnWidth::Content];

/// The width under which the fields of a [`field_pair`] stand one under the other.
const NARROW_PAIR: f32 = 350.;

/// The width under which a panel whose fields need more than a number field's width shows one label and its field to a
/// line.
pub(crate) const NARROW_PANEL: f32 = 220.;

/// The two fields that `fields` shows, beside each other, or one under the other where the dialog is too narrow for both.
pub(crate) fn field_pair(ui: &mut egui::Ui, key: impl egui::AsIdSalt, fields: impl FnMut(&mut egui::Ui)) {
    let columns = if ui.available_width() < NARROW_PAIR { 1 } else { 2 };
    columns_of(ui, &FIELD_PAIR[..columns], key, fields);
}

/// The fields that `fields` shows, in two columns from left to right. The columns share the width equally where both have
/// room for their widest field, and the fields stand one under the other where the two columns do not fit. A field that
/// fills its column gives the grid no least width, so each column also has the theme's width of a number field.
pub(crate) fn halves(ui: &mut egui::Ui, key: impl egui::AsIdSalt, fields: impl FnMut(&mut egui::Ui)) {
    let number = Env::of(ui).tokens.size.length.number.md;
    let columns = if ui.available_width() < 2. * number { 1 } else { 2 };
    columns_of(ui, &FIELD_PAIR[..columns], key, fields);
}

/// The fields that `fields` shows, in `columns`, each at the top of its place.
fn columns_of(ui: &mut egui::Ui, columns: &'static [ColumnWidth], key: impl egui::AsIdSalt, mut fields: impl FnMut(&mut egui::Ui)) {
    Grid::new(columns).fill_width().cells(CellAlign::Top).id_salt(key).show(ui, |ui, _| fields(ui));
}

/// Controls that keep their natural width and stand beside each other; one that the line has no room for goes to the next
/// line.
pub(crate) fn controls_line(ui: &mut egui::Ui, key: impl egui::AsIdSalt, mut controls: impl FnMut(&mut egui::Ui)) {
    Row::new().wrap(true).wrap_width(WrapWidth::Room).id_salt(key).show(ui, |ui, _| controls(ui));
}

/// The `members` of a bar, side by side with their names whole; one that the line has no room for goes to the next line.
/// A wrapping row in a bar cuts names first, to keep its members on one line. This row is laid out as one outside a bar,
/// and the members in it keep the look and widths of a bar's. → what `members` returned.
pub(crate) fn bar_lines<R>(ui: &mut egui::Ui, mut members: impl FnMut(&mut egui::Ui) -> R) -> Option<R> {
    fn in_bar<R>(ui: &mut egui::Ui, on: bool, body: impl FnOnce(&mut egui::Ui) -> R) -> R {
        with_values(ui, |values| _ = values.set(InBar(on)), body)
    }
    in_bar(ui, false, |ui| Row::new().wrap(true).gap(Gap::Item).show(ui, |ui, _| in_bar(ui, true, &mut members)).inner)
}

/// A text field of `lines` lines under its caption, as wide as its place. The text is applied as it is typed, so Escape
/// keeps it. → its id, and whether the text changed.
pub(crate) fn wide_text(ui: &mut egui::Ui, caption: &str, lines: usize, value: &mut String) -> (egui::Id, bool) {
    wide_field(ui, caption, value, |field| {
        let field = field.limit(None).escape_keeps();
        if lines > 1 { field.lines(lines).tab_inserts(false) } else { field }
    })
}

/// A text field under its caption, as wide as its place, with the options that `set` gives it. → its id, and whether the
/// text changed.
pub(crate) fn wide_field(ui: &mut egui::Ui, caption: &str, value: &mut String, set: impl Fn(TextField<'_>) -> TextField<'_>) -> (egui::Id, bool) {
    let before = value.clone();
    let mut id = egui::Id::NULL;
    Field::new(caption.to_owned()).layout(FieldLayout::Above).id_salt(("wide-text", caption)).show(ui, |ui, _| {
        id = set(TextField::new(caption.to_owned(), Bind::bound(&mut *value)).sizing(Sizing::FillWidth)).show(ui).response.id;
    });
    (id, *value != before)
}

/// A select under its caption, which also names it, as wide as its place. → the entry that was picked.
pub(crate) fn wide_select<T: craft::behavior::Value>(ui: &mut egui::Ui, caption: &str, current: &T, entries: &[Entry<T>]) -> Option<T> {
    let mut picked = None;
    Field::new(caption.to_owned()).layout(FieldLayout::Above).id_salt(("wide-select", caption)).show(ui, |ui, _| {
        let select = Select::new(caption.to_owned(), Bind::given(current.clone()), entries).sizing(Sizing::FillWidth);
        picked = select.show(ui).events.committed().cloned();
    });
    picked
}

/// A list row with `text` and buttons in a trailing column. The buttons keep their natural width and wrap when needed.
/// The button IDs belong to `key`.
pub(crate) fn button_row(ui: &mut egui::Ui, key: impl egui::AsIdSalt, text: &str, mut buttons: impl FnMut(&mut egui::Ui)) {
    Grid::new(&LINE).fill_width().id_salt(key).show(ui, |ui, _| {
        Text::new(text.to_owned()).show(ui);
        Row::new().wrap(true).wrap_width(WrapWidth::Room).show(ui, |ui, _| buttons(ui));
    });
}
