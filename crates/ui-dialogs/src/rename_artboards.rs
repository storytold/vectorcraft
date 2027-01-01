//! The Artboard tool's canvas menu › Rename, and the Artboards panel's row menu › Rename: a name
//! for the selected artboards. OK runs
//! `artboard.rename` as one undo step; with several artboards the name is numbered.
//!
//! Fields: `name` (the artboard's name with one artboard, empty with several). The artboards the
//! dialog opened on are held by its OK.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, FieldValue, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use serde_json::{Value, json};

use super::host::open_held;
use crate::VectorcraftApp;

/// The command Rename answers for; the key of its dialog.
pub const CMD: &str = "artboard.rename";

const TARGET: &str = "__target";

/// `artboard.rename` for the selected artboards: opens the dialog on the one artboard's name, or on an empty name
/// for several.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let ctx = app.ui_ctx().ok_or("no window")?;
    let st = app.session().active().ok_or_else(|| tl!("No document").to_owned())?;
    let selected: Vec<_> =
        crate::panels::artboards::picked(app, st.doc.artboards.len()).into_iter().filter_map(|index| st.doc.artboards.get(index)).collect();
    let name = match selected.as_slice() {
        [one] => one.name.clone(),
        _ => String::new(),
    };
    let artboards: Vec<_> = selected.iter().map(|board| board.id).collect();
    let mut fields = DialogFields::new();
    fields.set("name", name);
    // The held answer carries the target of the draft being confirmed, including after reopening.
    fields.set(TARGET, FieldValue::Json(json!({"document": st.uid, "reverts": st.reverts, "artboards": artboards})));
    let dialog = HostedParamDialog::command(&ctx, CMD, fields, |fields| {
        let rows = vec![Param::new("name", tl!("Name:"), ParamKind::text(""))];
        ParamDialog::command(CMD, tl!("Rename"), rows).values(Bind::bound(fields))
    });
    let ok = |app: &mut VectorcraftApp, result: &ParamResult| {
        let name = result.fields.text("name").unwrap_or_default();
        // An empty name keeps the names as they are, as the Artboards panel's name field does.
        if name.trim().is_empty() {
            return Ok(());
        }
        let Some(FieldValue::Json(target)) = result.fields.get(TARGET) else {
            return Err(tl_later!("The artboards being renamed could not be found.").to_owned());
        };
        let st = app
            .session()
            .active()
            .filter(|st| Some(st.uid) == target["document"].as_u64())
            .ok_or_else(|| tl_later!("This dialog was opened in a different document.").to_owned())?;
        if Some(st.reverts) != target["reverts"].as_u64() {
            return Err(tl_later!("The document was reverted. Reopen the dialog to rename artboards.").to_owned());
        }
        let indices = target["artboards"]
            .as_array()
            .ok_or_else(|| tl_later!("The artboards being renamed could not be found.").to_owned())?
            .iter()
            .map(|id| st.doc.artboards.iter().position(|board| Some(u64::from(board.id)) == id.as_u64()))
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| tl_later!("One of the artboards being renamed no longer exists.").to_owned())?;
        if let Err(e) = app.run(CMD, json!({ "indices": indices, "name": name })) {
            app.status(e);
        }
        Ok(())
    };
    open_held(app, dialog, ok).ok_or("no window")?;
    Ok(Value::Null)
}
