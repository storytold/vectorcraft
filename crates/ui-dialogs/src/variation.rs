//! The row of a tip value with a variation menu (Angle, Roundness, Size of the Eraser and the Blob Brush,
//! the brush options' scatter rows): the value with its menu of modes, then the Variation field the menu's
//! modes other than Fixed take.

use craft::behavior::EditEvents;
use craft::ui::contract::{Bind, Entry, FieldLabelRole, Props as _, Show as _, ShowContainer as _, SideLabel};
use craft::ui::form::{Field, Help};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::patterns::form_dialogs::{CustomContext, DialogFields, FieldValue, Param};
use craft::ui::pickers::Select;
use craft::ui::runtime::env::UnitKind;
use craft::ui::text::NumberField;
use egui::{Response, Ui};
use vectorcraft_brush::Variation;

use super::set_rules::SetRule;

/// A `Number` row `key` with a mode menu before the field and a Variation field under it, greyed while the mode
/// is Fixed. The mode is kept under `<key>Mode` (the mode's id) and the Variation under `<key>Variation`; both
/// are companions of the row, so automation sets them as it sets `key`. `offered` lists the modes the menu has;
/// a stored mode outside it reads as the default. `ranges` are the value's and the Variation's. `rule` sets the row's
/// three keys from outside it: it refuses a mode outside `offered` and a number outside `ranges`.
pub fn variation_param(
    key: &'static str,
    label: &'static str,
    unit: UnitKind,
    decimals: u32,
    ranges: ((f64, f64), (f64, f64)),
    offered: &'static [Variation],
    rule: SetRule,
) -> Param {
    let (mode_key, var_key) = (format!("{key}Mode"), format!("{key}Variation"));
    let keys = [mode_key.clone(), var_key.clone()];
    let caption = label.trim_end_matches([':', '：', ' ', '\u{a0}']);
    Param::custom(key, label, move |ui, fields, cx| {
        variation_rows(ui, fields, cx, (key, &mode_key, &var_key, caption), (unit, decimals as usize), ranges, offered)
    })
    .companions(keys)
    .on_set(rule)
}

/// The Variation field `field` of a value whose mode is `varies` (not Fixed), with a help line under it that says the
/// value does not change while its Variation `spread` is 0. A Fixed mode, or a Variation above 0, leaves it as it is.
pub fn zero_variation_help(field: Field<'_>, varies: bool, spread: f64) -> Field<'_> {
    if varies && spread == 0.0 { field.help(Help::Text(tl!("At a Variation of 0, the value does not change.").into())) } else { field }
}

/// Draws the rows of [`variation_param`] over `fields` and reports the two number fields' edits and parse state.
fn variation_rows(
    ui: &mut Ui,
    fields: &mut DialogFields,
    cx: &mut CustomContext,
    (key, mode_key, var_key, caption): (&str, &str, &str, &str),
    (unit, decimals): (UnitKind, usize),
    (range, variation): ((f64, f64), (f64, f64)),
    offered: &[Variation],
) -> Response {
    let mode_at = fields.text(mode_key).and_then(Variation::parse).and_then(|m| offered.iter().position(|o| *o == m)).unwrap_or_default();
    let mode = offered.get(mode_at).copied().unwrap_or_default();
    let entries: Vec<Entry<usize>> = offered.iter().enumerate().map(|(i, m)| Entry::new(i, tl!(m.label()))).collect();
    let (value, spread) = (fields.number(key).unwrap_or(range.0), fields.number(var_key).unwrap_or(0.0));
    let (mut set_value, mut set_mode, mut set_spread) = (None, None, None);
    let mut edits = EditEvents::new();
    let name = |label: &str| format!("{caption} {label}");
    let mut field = |label: String, shown: f64, (lo, hi): (f64, f64), enabled: bool, salt: &str, ui: &mut Ui| {
        let typed = NumberField::new(label, Bind::given(Some(shown)))
            .range(lo..=hi)
            .unit_kind(unit)
            .fixed_decimals(decimals)
            .enabled(enabled)
            .id_salt(salt.to_owned())
            .show(ui);
        cx.unparsed(typed.edit.unparsed);
        let events = typed.edit.events;
        let landed = events.landed().and_then(|typed| typed.to_owned());
        edits.extend(events);
        landed
    };
    let shown = Stack::new().fill_width().show(ui, |ui, _| {
        Row::new().show(ui, |ui, _| {
            if let Some(picked) = Select::new(name(tl!("Mode")), Bind::given(mode_at), &entries).id_salt("mode").show(ui).events.committed() {
                set_mode = offered.get(*picked).copied();
            }
            set_value = field(name(tl!("Value")), value, range, true, "value", ui);
        });
        let variation_label = tl!("Variation:");
        let variation_field = Field::new(variation_label).side(SideLabel::new().role(FieldLabelRole::Describes)).id_salt("variation");
        zero_variation_help(variation_field, mode != Variation::Fixed, spread).show(ui, |ui, _| {
            let label = variation_label.trim_end_matches([':', '：', ' ', '\u{a0}']);
            set_spread = field(format!("{label} ({caption})"), spread, variation, mode != Variation::Fixed, "spread", ui);
        });
    });
    if let Some(m) = set_mode {
        fields.set(mode_key, FieldValue::Text(m.id().to_owned()));
    }
    if let Some(v) = set_value {
        fields.set(key, FieldValue::Number(v));
    }
    if let Some(v) = set_spread {
        fields.set(var_key, FieldValue::Number(v));
    }
    cx.gesture(&edits);
    shown.output
}
