//! Edit → Edit Colors → Saturate: an intensity slider (−100..100 %) previewed live on the canvas;
//! OK keeps the preview as one undo step (`edit.colors.saturate`). Hosted like Adjust Color Balance
//! (`color_balance::Adjust`).
//!
//! Fields: `intensity`. The preview check box is the host's.

use craft::theme::Srgba;
use craft::ui::patterns::form_dialogs::{DialogFields, Param};
use serde_json::{Value, json};
use vectorcraft_color::hsb_to_rgb;

use super::color_balance::{Adjust, PERCENT_RANGE, percent_row};
use super::color_context::OwnerProfiles;
use super::set_rules::set_number_in;
use crate::VectorcraftApp;

pub use super::color_balance::Open;

/// The dialog kind of Saturate.
pub const KIND: &str = "saturate";

const CMD: &str = "edit.colors.saturate";

const ADJUST: Adjust = Adjust { kind: KIND, cmd: CMD, label: "Saturate", slot, initial, rows, params };

fn slot(app: &mut VectorcraftApp) -> &mut Option<Open> {
    app.color_dialogs_saturate_mut()
}

/// Opens the dialog at intensity 0.
pub fn open(app: &mut VectorcraftApp) {
    ADJUST.open(app);
}

/// Previews the open dialog; one line of `dialogs::host::pump`.
pub fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    ADJUST.pump(app);
}

fn initial() -> DialogFields {
    DialogFields::from_pairs([("intensity", 0.0)])
}

fn params(fields: &DialogFields) -> Value {
    json!({"intensity": fields.number("intensity").unwrap_or(0.0)})
}

fn intensity_rail(x: f32) -> Srgba {
    let [r, g, b] = hsb_to_rgb([12.0, x, 0.85]);
    Srgba::rgb(r, g, b)
}

/// The Intensity row, whose rail is the same sRGB colors in every drawing.
fn rows(_: &OwnerProfiles) -> Vec<Param> {
    vec![
        Param::custom("intensity", tl!("Intensity"), |ui, fields, _cx| {
            // The rail runs from grey to a fully saturated colour.
            percent_row(ui, fields, "intensity", tl!("Intensity"), intensity_rail);
            ui.response()
        })
        .on_set(|fields, key, value| set_number_in(fields, key, &value, PERCENT_RANGE))
        // The slider row draws its own caption.
        .hide_caption(),
    ]
}

#[cfg(test)]
mod tests;
