//! The colors of dialog rows: what a row shows for a stored color, what it stores for a picked one, and how a row that
//! draws itself takes a pick.
//!
//! A row, the color picker and automation hold display sRGB. In the parameters of a command or an effect, `#rrggbb`
//! text and `[r, g, b]` are numbers of the working RGB space, which are other numbers when that space is not sRGB. The
//! color text of a plug-in's parameters is display sRGB. [`ColorForm`] names these forms.

use craft::ui::patterns::form_dialogs::{DialogFields, encode};
use serde_json::{Value, json};
use vectorcraft_color::Color;
use vectorcraft_color::css::hex_of;
use vectorcraft_color::value::{color_value, stored_color_value};

use super::revolve::parse_rgb_hex;
use super::three_d_classic::parse_shading_color;

/// The form in which parameters hold the colors of a dialog's rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorForm {
    /// Any color that the effects read, RGB in the working space. The components of a color object are unscaled.
    Working,
    /// Any color that the commands read, RGB in the working space. The inks of a color object are percent when one is
    /// above 1.
    Command,
    /// `#rrggbb` text in the working RGB space, for a command that may take no other form.
    WorkingText,
    /// The custom shading color of a 3D (Classic) effect: `#rrggbb` text in the working RGB space. The effect shades with
    /// black for any other value.
    Shading,
    /// `#rrggbb` text in display sRGB, or a color object: the parameters of a plug-in, and the light of a 3D effect.
    DisplayText,
}

impl ColorForm {
    /// The form in which the params of the effect `id` hold their colors, for a plug-in's effect also when the plug-in
    /// is not installed.
    pub fn of_effect(id: &str) -> Self {
        if vectorcraft_plugins::effect::plugin_id(id).is_some() { Self::DisplayText } else { Self::Working }
    }

    /// The form of the parameter `key` among parameters that hold their colors in this form. A 3D effect holds the color
    /// of its light as display text, and its custom shading color as text.
    pub fn of_param(self, key: &str) -> Self {
        match (self, key) {
            (Self::Working, "lightColor") => Self::DisplayText,
            (Self::Working, "shadingCustom") => Self::Shading,
            _ => self,
        }
    }

    /// The display color that a row shows for the parameter `value`. When it holds no color, that is black for
    /// [`Shading`](Self::Shading) and `None` for the other forms.
    pub fn shown(self, value: &Value) -> Option<[f32; 3]> {
        match (self, value) {
            (Self::Working, _) => shown_value(value, stored_color_value),
            (Self::Command | Self::WorkingText, _) => shown_value(value, color_value),
            (Self::Shading, _) => Some(shown(&parse_shading_color(value.as_str()))),
            // test-lint: allow hex-alpha installed manifests, stored effects and recorded steps can hold one
            (Self::DisplayText, Value::String(hex)) => Color::from_hex(hex).map(|color| color.to_rgb_uncalibrated()),
            (Self::DisplayText, _) => vectorcraft_plugins::manifest::color_value(value).as_ref().map(shown),
        }
    }

    /// The parameter for the display color `rgb` of a row.
    pub fn stored(self, rgb: [f32; 3]) -> Value {
        match self {
            Self::Working | Self::Command => stored(rgb),
            Self::WorkingText | Self::Shading => json!(stored_text(rgb)),
            Self::DisplayText => json!(hex_of(rgb)),
        }
    }

    /// The parameter for a row that holds `value` when the color picker answers it with the display color `rgb`: `value`
    /// itself when it shows as that color, else [`stored`](Self::stored).
    pub fn picked(self, value: &Value, rgb: [f32; 3]) -> Value {
        if self.shown(value).is_some_and(|shown| same_color(shown, rgb)) { value.clone() } else { self.stored(rgb) }
    }

    /// The parameter for `color`. An RGB color keeps its numbers in the working RGB space: `Working` and `Command` hold
    /// them as `#rrggbb` text when that shows as the same color, else as `[r, g, b]`, and `WorkingText` and `Shading` as
    /// text in 256 steps a channel. `DisplayText` holds the display color as text. A color of another model becomes the
    /// RGB color that shows as it.
    pub fn of_color(self, color: &Color) -> Value {
        match (self, color) {
            (Self::Working | Self::Command, Color::Rgb { .. }) => working_value(color.to_rgb_uncalibrated()),
            (Self::WorkingText | Self::Shading, Color::Rgb { .. }) => json!(hex_of(color.to_rgb_uncalibrated())),
            _ => self.stored(shown(color)),
        }
    }
}

/// The display color that a row shows for `color`, in the 256 steps a channel of the color picker's hex code.
pub fn shown(color: &Color) -> [f32; 3] {
    in_steps(color.to_rgb())
}

/// `rgb` in 256 steps a channel.
fn in_steps(rgb: [f32; 3]) -> [f32; 3] {
    rgb.map(|v| f32::from(encode(v)) / 255.0)
}

/// Whether the display colors `a` and `b` have the same hex code.
pub fn same_color(a: [f32; 3], b: [f32; 3]) -> bool {
    a.map(encode) == b.map(encode)
}

/// The display color that a row shows for the color that `read` reads in `value`; `None` when it reads none.
fn shown_value(value: &Value, read: fn(&Value) -> Option<Color>) -> Option<[f32; 3]> {
    let color = match value {
        // test-lint: allow hex-alpha a row shows the color that the effect draws, which leaves out the alpha of its text
        Value::String(hex) => Color::from_hex(hex).or_else(|| read(value)),
        _ => read(value),
    };
    color.as_ref().map(shown)
}

/// The numbers of the working RGB space that show as the display color `rgb`, read in 256 steps a channel.
fn working(rgb: [f32; 3]) -> [f32; 3] {
    Color::from_display_rgb(in_steps(rgb)).to_rgb_uncalibrated()
}

/// What a command or an effect takes for the color with the numbers `rgb` in the working RGB space: `#rrggbb` text when
/// it shows as the same color, as it always does when that space is sRGB, else `[r, g, b]`.
fn working_value(rgb: [f32; 3]) -> Value {
    let [r, g, b] = rgb;
    let text = json!(hex_of(rgb));
    if ColorForm::Working.shown(&text) == Some(shown(&Color::rgb(r, g, b))) { text } else { json!(rgb) }
}

/// What a command or an effect takes for the display color `rgb` of a row: [`stored_text`] when it shows as that color,
/// else the color's `[r, g, b]` in the working RGB space.
fn stored(rgb: [f32; 3]) -> Value {
    working_value(working(rgb))
}

/// The `#rrggbb` text that a command or an effect takes for the display color `rgb` of a row: the nearest color that
/// 256 steps a channel of the working RGB space give.
pub fn stored_text(rgb: [f32; 3]) -> String {
    hex_of(working(rgb))
}

/// The key under which the row `row` that draws itself asks for a color. It ends with `held`, the display color that the
/// row shows for its value, and with nothing for a value that is no color. A dialog writes the color picker's answer
/// under a key without a row, and not under the row's own key.
pub fn ask_key(row: &str, held: Option<[f32; 3]>) -> String {
    format!("__{row}Picked{}", held.map(hex_of).unwrap_or_default())
}

/// The row that asked for a color under `key`, and the display color that it showed for its value ([`ask_key`]). A color
/// row asks under its own key, which names no color.
pub fn asked(key: &str) -> (&str, Option<[f32; 3]>) {
    let Some((row, held)) = key.strip_prefix("__").and_then(|key| key.rsplit_once("Picked")) else { return (key, None) };
    (row, parse_rgb_hex(held).map(|color| color.to_rgb_array()))
}

/// Takes the display color that the color picker answered the row `row` with ([`ask_key`]) out of `fields`. `None` also
/// for the color that the row showed as it asked, which keeps the row's value under another RGB profile too.
pub fn take_picked(fields: &mut DialogFields, row: &str) -> Option<[f32; 3]> {
    let (key, held) = fields.iter().find_map(|(key, _)| {
        let (name, held) = asked(key);
        (key != row && name == row).then(|| (key.to_owned(), held))
    })?;
    let picked = fields.color(&key)?;
    fields.remove(&key);
    held.is_none_or(|held| !same_color(held, picked)).then_some(picked)
}

#[cfg(test)]
mod tests;
