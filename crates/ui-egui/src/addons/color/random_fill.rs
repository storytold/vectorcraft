//! Randomize Fill Colors in the interface (Object › Plug-ins › Color Effects › Randomize Fill
//! Colors…): a dialog that picks the colors (any color, tints of a global or spot swatch, or
//! grays), the swatch, the minimum and maximum and the seed, previews on the canvas and runs
//! `addon.color.randomFill` on OK.

use std::borrow::Cow;

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::{Label, UnitKind};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::Spec;
use crate::dialogs::form;

/// The command OK runs, and the dialog's key.
pub const COMMAND: &str = "addon.color.randomFill";
/// The seeds the dialog offers.
const SEEDS: u64 = 1_000_000;
/// The schemes the Colors choice offers: (`scheme`, label).
const SCHEMES: [(&str, &str); 3] = [("color", "Any Color"), ("tint", "Tints of a Swatch"), ("gray", "Grays")];

static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

fn percent(key: &str, label: &'static str, default: f64) -> Param {
    Param::number(key, tl!(label), default, 1.0, 0).bounds(Some(0.0), Some(100.0)).unit(UnitKind::Percent).enabled_when_in("scheme", ["tint", "gray"])
}

/// The dialog's rows; the Swatch choice offers `swatches`.
fn rows(swatches: &[String]) -> Vec<Param> {
    let schemes = SCHEMES.iter().map(|&(id, text)| (id.to_string(), tl!(text).into())).collect();
    let swatches: Vec<(String, Label)> = swatches.iter().map(|name| (name.clone(), name.clone().into())).collect();
    let first = swatches.first().map(|(id, _)| id.clone());
    vec![
        Param::new("scheme", tl!("Colors:"), ParamKind::choice(schemes, Some("color".into()))),
        Param::new("swatch", tl!("Swatch:"), ParamKind::choice(swatches, first)).enabled_when("scheme", "tint"),
        percent("min", "Minimum:", 0.0),
        percent("max", "Maximum:", 100.0),
        Param::new("seed", tl!("Seed:"), ParamKind::int(Some(0), Some(SEEDS as i64 - 1), 0)),
    ]
}

/// The command's params: the swatch only for tints, the minimum and maximum only for tints and grays.
fn params(fields: &DialogFields) -> Value {
    let mut p = form::json_of(&rows(&[]), fields);
    let scheme = fields.text("scheme").unwrap_or("color");
    if scheme != "tint" {
        p.remove("swatch");
    }
    if scheme == "color" {
        p.remove("min");
        p.remove("max");
    }
    Value::Object(p)
}

/// Why OK is off, if it is: a minimum above the maximum, or tints with no swatch to take them from.
fn refusal(fields: &DialogFields) -> Option<&'static str> {
    let scheme = fields.text("scheme").unwrap_or("color");
    if scheme == "tint" && fields.text("swatch").is_none_or(str::is_empty) {
        return Some("Make a global or spot swatch first.");
    }
    let (min, max) = (fields.number("min").unwrap_or(0.0), fields.number("max").unwrap_or(100.0));
    (scheme != "color" && min > max).then_some("The minimum is above the maximum.")
}

/// Opens the dialog on the active document: its global and spot swatches in the Swatch choice, and a new seed whenever
/// the document has changed, so running it again gives other colors while Preview and OK agree.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let st = app.session.active().ok_or("no document")?;
    let swatches: Vec<String> = st.doc.swatches_iter().filter(|w| st.doc.global_color(&w.name).is_some()).map(|w| w.name.clone()).collect();
    let mut opening = json!({ "scheme": "color", "min": 0, "max": 100, "seed": st.revision % SEEDS });
    if let (Some(first), Some(o)) = (swatches.first(), opening.as_object_mut()) {
        o.insert("swatch".into(), json!(first));
    }
    let rows = rows(&swatches);
    let fields = form::fields_of(&rows, opening.as_object().ok_or("no params")?);
    super::super::dialogs::open(app, &SPEC, fields, move |fields| {
        let refused = refusal(fields);
        let mut dialog =
            ParamDialog::new(COMMAND, tl!("Randomize Fill Colors"), Cow::Owned(rows.clone())).previews(true).ok_enabled(refused.is_none());
        if let Some(reason) = refused {
            dialog = dialog.ok_reason(tl!(reason).into());
        }
        dialog.values(Bind::bound(fields))
    })
}

#[cfg(test)]
mod tests;
