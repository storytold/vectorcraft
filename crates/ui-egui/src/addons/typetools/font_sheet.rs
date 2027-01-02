//! Create Font Sheet in the interface (Object › Plug-ins › Type Tools › Create Font Sheet…): a
//! dialog for the sample text, its size or size ladder, a filter on the family names, whether each style gets an
//! entry and a label, and the columns, gap and margin of the pages. Its Preview box starts off;
//! switched on, it previews on the canvas. It runs `addon.type.fontSheet` on OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, Param, ParamDialog, ParamKind};
use craft::ui::runtime::env::UnitKind;
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::canvas::rulers::general_lengths;

/// The command.
pub const COMMAND: &str = "addon.type.fontSheet";
/// The sample text the dialog opens on.
const SAMPLE: &str = "The quick brown fox jumps over the lazy dog";

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: true };

fn requested_sizes(fields: &DialogFields) -> Result<Option<Vec<f64>>, ()> {
    let written = fields.text("sizes").unwrap_or("").trim();
    if written.is_empty() {
        return Ok(None);
    }
    let mut sizes = Vec::new();
    for part in written.split(',') {
        let size: f64 = part.trim().parse().map_err(|_| ())?;
        if sizes.len() == 8 || !(1.0..=1296.0).contains(&size) || sizes.contains(&size) {
            return Err(());
        }
        sizes.push(size);
    }
    Ok(Some(sizes))
}

/// The command's parameters from the dialog's fields; an empty filter sets every family.
pub(crate) fn params(fields: &DialogFields) -> Value {
    let mut p = json!({
        "text": fields.text("text").unwrap_or(SAMPLE),
        "size": fields.number("size").unwrap_or(12.0),
        "allStyles": fields.bool("allStyles").unwrap_or(false),
        "labels": fields.bool("labels").unwrap_or(true),
        "columns": fields.int("columns").unwrap_or(2),
        "gap": fields.number("gap").unwrap_or(12.0),
        "margin": fields.number("margin").unwrap_or(36.0),
        "newArtboards": fields.bool("newArtboards").unwrap_or(true),
    });
    if let Some(filter) = fields.text("filter").map(str::trim).filter(|f| !f.is_empty()) {
        p["filter"] = json!(filter);
    }
    match requested_sizes(fields) {
        Ok(Some(sizes)) => p["sizes"] = json!(sizes),
        Err(()) => p["sizes"] = json!([]),
        Ok(None) => {}
    }
    p
}

/// Opens Create Font Sheet's dialog on the command's defaults, with Preview off: each preview sets
/// the whole sheet again.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let fields = DialogFields::from_pairs([
        ("text", FieldValue::Text(SAMPLE.into())),
        ("size", FieldValue::Number(12.0)),
        ("sizes", FieldValue::Text(String::new())),
        ("filter", FieldValue::Text(String::new())),
        ("allStyles", FieldValue::Bool(false)),
        ("labels", FieldValue::Bool(true)),
        ("columns", FieldValue::Int(2)),
        ("gap", FieldValue::Number(12.0)),
        ("margin", FieldValue::Number(36.0)),
        ("newArtboards", FieldValue::Bool(true)),
    ]);
    let lengths = general_lengths(app);
    dialogs::open_with(
        app,
        &SPEC,
        fields,
        move |fields| {
            let written = fields.text("text").is_some_and(|t| !t.trim().is_empty());
            let valid_sizes = requested_sizes(fields).is_ok();
            let rows = vec![
                Param::new("text", tl!("Sample Text:"), ParamKind::text(SAMPLE)),
                Param::number("size", tl!("Size:"), 12.0, 1.0, 1).unit(UnitKind::Points).bounds(Some(1.0), Some(1296.0)),
                Param::new("sizes", tl!("Sizes (pt):"), ParamKind::text(""))
                    .hint(tl!("Separate sizes with commas"))
                    .tooltip(tl!("Separate sizes with commas")),
                Param::new("filter", tl!("Font Names Containing:"), ParamKind::text("")),
                Param::new("allStyles", tl!("Every Style"), ParamKind::bool(false)),
                Param::new("labels", tl!("Label Each Font"), ParamKind::bool(true)),
                Param::new("columns", tl!("Columns:"), ParamKind::int(Some(1), Some(50), 2)),
                Param::number("gap", tl!("Gap:"), 12.0, 1.0, 2).length(lengths).bounds(Some(0.0), Some(1000.0)).beside_previous(),
                Param::number("margin", tl!("Margin:"), 36.0, 1.0, 2).length(lengths).bounds(Some(0.0), Some(1000.0)),
                Param::new("newArtboards", tl!("Add Artboards When Full"), ParamKind::bool(true)),
            ];
            let reason =
                if !written { tl!("Type a sample text.") } else { tl!("Enter up to eight different sizes from 1 to 1296 pt, separated by commas.") };
            ParamDialog::new(COMMAND, tl!("Create Font Sheet"), rows)
                .ok_enabled(written && valid_sizes)
                .ok_reason(reason.into())
                .values(Bind::bound(fields))
                .previews(true)
        },
        false,
    )
}

#[cfg(test)]
mod tests;
