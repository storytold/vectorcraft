//! Attributes panel › Panel Options…: how many recent URLs the panel's URL menu lists.
//!
//! Field: `count` (1–30). OK runs `ui.attributesPanelOptions` with it (kept with the UI state).

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::RECENT_URLS;

use crate::VectorcraftApp;
use crate::dialogs::host::open_held;
use crate::panels::attributes::{DEFAULT_RECENT_URLS, side_name};

/// The dialog's key: the command's dialog name and the one its fields are set under.
pub const KEY: &str = "attributesPanelOptions";

/// `ui.attributesPanelOptions` without options: open the dialog on the panel's options. OK runs
/// the command, and a count it refuses keeps the dialog open with the reason.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx.clone().ok_or("no window")?;
    let mut fields = DialogFields::new();
    fields.set("count", app.ui.attributes_panel.shown() as f64);
    let dialog = HostedParamDialog::new(&ctx, KEY, fields, |fields| {
        let count = Param::number("count", side_name(tl!("Number of Recent URLs:")), f64::from(DEFAULT_RECENT_URLS), 1.0, 0)
            .bounds(Some(1.0), Some(RECENT_URLS as f64));
        ParamDialog::command(KEY, tl!("Attributes Panel Options"), vec![count]).values(Bind::bound(fields))
    });
    open_held(app, dialog, |app, answer| {
        // A missing count goes on as null, which the command refuses by its own rule.
        let count = answer.fields.number("count").map_or(Value::Null, |n| json!(n));
        app.run("ui.attributesPanelOptions", json!({ "count": count })).map(|_| ())
    })
    .ok_or("no window")?;
    Ok(Value::Null)
}
