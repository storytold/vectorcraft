//! Helpers for the number, blend and kerning fields the panels build from framework components.

pub use crate::lengths::bare_points;
use craft::behavior::NumberCodec;
use craft::ui::contract::{Bind, Entry};
use craft::ui::patterns::blend_keys::{BlendKeyEntry, BlendShortcut, blend_entries as framework_blend_entries};
use craft::ui::runtime::env::{Env, Label, LengthUnits, Units};
use craft::ui::text::NumberField;
use egui::Ui;
use vectorcraft_color::BlendMode;

/// Every blend mode with its Shift+Alt letter, in the order of the menu.
fn blend_table() -> Vec<(BlendMode, BlendShortcut)> {
    use BlendShortcut as S;
    BlendMode::ALL
        .into_iter()
        .map(|mode| {
            let shortcut = match mode {
                BlendMode::Normal => S::Normal,
                BlendMode::Darken => S::Darken,
                BlendMode::Multiply => S::Multiply,
                BlendMode::ColorBurn => S::ColorBurn,
                BlendMode::Lighten => S::Lighten,
                BlendMode::Screen => S::Screen,
                BlendMode::ColorDodge => S::ColorDodge,
                BlendMode::Overlay => S::Overlay,
                BlendMode::SoftLight => S::SoftLight,
                BlendMode::HardLight => S::HardLight,
                BlendMode::Difference => S::Difference,
                BlendMode::Exclusion => S::Exclusion,
                BlendMode::Hue => S::Hue,
                BlendMode::Saturation => S::Saturation,
                BlendMode::Color => S::Color,
                BlendMode::Luminosity => S::Luminosity,
            };
            (mode, shortcut)
        })
        .collect()
}

/// The blend-mode list: Normal | darken | lighten | contrast | inversion | component modes, the
/// groups separated where the framework's blend list separates them.
pub fn blend_entries() -> Vec<Entry<BlendMode>> {
    let entries: Vec<_> = blend_table().into_iter().map(|(mode, shortcut)| BlendKeyEntry::new(mode, shortcut)).collect();
    framework_blend_entries(&entries, |entry| mode_label(entry.key))
}

/// The modes of an effect's blend-mode row. The entries use the stored IDs and translated names.
/// The framework uses each mode's key metadata to separate the existing groups.
pub fn effect_blend_modes() -> Vec<(BlendKeyEntry<String>, Label)> {
    blend_table()
        .into_iter()
        .map(|(mode, shortcut)| (BlendKeyEntry::new(vectorcraft_effects::blend_mode_id(mode), shortcut), mode_label(mode)))
        .collect()
}

/// `mode`'s name in the interface language.
fn mode_label(mode: BlendMode) -> Label {
    Label::from(crate::i18n::t(mode.label()))
}

/// The codec of a size field: a length field's reader at the document unit's decimals for the shown unit (`35.2778 mm`),
/// and a lone `50%` read as that share of the size the edit began on.
pub fn size_codec(units: &Units, lengths: LengthUnits) -> NumberCodec {
    NumberCodec::new(units.length_reader(lengths), crate::canvas::rulers::length_decimals(lengths.shown)).share_of_start()
}

/// A length field over a size (a width, height, radius or handle length) of `value`, in `lengths.stored`, read with
/// [`size_codec`].
pub fn size_field(ui: &Ui, label: impl Into<Label>, value: Option<f64>, lengths: LengthUnits) -> NumberField<'static> {
    NumberField::length(label, Bind::given(value), lengths).codec(size_codec(&Env::of(ui).units(), lengths))
}

/// `field`, an opacity in percent, with an arrow that opens its slider. The slider moves by whole percents: a fraction
/// can come back from the document's `f32` with another last decimal, which would end the drag. A drag from the arrow or
/// the label keeps two decimals, as many as `transparency.info` gives back.
pub fn opacity_slider(field: NumberField<'_>) -> NumberField<'_> {
    field.range(0.0..=100.0).step(1.0).scrub_decimals(2).popup_slider(0.0..=100.0)
}

/// `v` moved `n` steps of `size` (down when negative): the first step goes to the next multiple of
/// `size` in its direction, each further one adds or takes one `size`. By 1, 5.1 goes up to 6 and
/// down to 5, and 5 goes up to 6 and down to 4. A value within a millionth of a step of a multiple
/// counts as that multiple.
fn step_to_multiple(v: f64, size: f64, n: f64) -> f64 {
    if n == 0.0 {
        return v;
    }
    let q = v / size;
    let from = if n > 0.0 { (q + 1e-6).floor() } else { (q - 1e-6).ceil() };
    (from + n) * size
}

/// `v` moved `n` steps of `size` (down when negative), where each step goes to the nearer of the
/// next multiple of `size` and the next of `stops` in its direction. By 1 with stops at 0.25, 0.5
/// and 0.75, 0.52 goes down to 0.5 and up to 0.75, 1 goes down to 0.75, and 14 goes up to 15. A
/// stop or multiple that `same` finds equal to the value counts as reached: a stop shown with the
/// same text as the value (`0.167 p` for 2 pt) moves on to the next.
pub fn step_through(v: f64, size: f64, n: f64, stops: &[f64], same: impl Fn(f64, f64) -> bool) -> f64 {
    let mut v = v;
    // One call takes at most 1,000 steps.
    for _ in 0..n.abs().min(1000.0) as u32 {
        let mut multiple = step_to_multiple(v, size, n.signum());
        if same(multiple, v) {
            multiple = step_to_multiple(multiple, size, n.signum());
        }
        let ahead = |s: f64| (if n > 0.0 { s > v } else { s < v }) && !same(s, v);
        let stop = stops.iter().copied().filter(|&s| ahead(s));
        v = if n > 0.0 { stop.fold(multiple, f64::min) } else { stop.fold(multiple, f64::max) };
    }
    v
}

/// The stepper of a field whose plain step stops at each of `stops` (a stroke weight at its
/// presets: 0.52 pt goes down to 0.5 pt, not to 0 pt). `size` is the step, `shown` the text of a
/// value, so a stop shown as the value is passed.
pub fn stops_stepper<'a>(size: f64, stops: &'a [f64], shown: impl Fn(f64) -> String + 'a) -> impl Fn(f64, i32, f64) -> f64 + 'a {
    move |from, direction, scale| step_through(from, size * scale, f64::from(direction), stops, |a, b| shown(a) == shown(b))
}

#[cfg(test)]
mod tests;
