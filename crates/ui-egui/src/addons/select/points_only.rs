//! Edit Points Only in the interface: its item in Object › Plug-ins › Selection Tools and its
//! dialog, which previews the narrowed selection on the canvas and runs
//! `addon.select.editPointsOnly` on OK; Cancel puts the selection back.

use std::borrow::Cow;

use craft::menu::Node;
use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamDialog, ParamKind};
use serde_json::{Map, Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::Spec;
use crate::dialogs::form;
use crate::menus::c;

/// Edit Points Only: the dialog's key and the command its OK runs.
pub const COMMAND: &str = "addon.select.editPointsOnly";

static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

/// The menu item.
pub fn menu() -> Vec<Node> {
    vec![c("Edit Points Only…", COMMAND)]
}

/// The dialog's rows.
fn rows() -> Vec<Param> {
    vec![Param::new("segmentEnds", tl!("Keep Ends of Selected Segments"), ParamKind::bool(false))]
}

/// The command's params for the dialog's `fields`.
fn params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&rows(), fields))
}

/// Opens the dialog on the active document, with the ends of selected segments left out.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    if app.session.active().is_none() {
        return Err("no document".into());
    }
    let mut opening = Map::new();
    opening.insert("segmentEnds".into(), json!(false));
    let fields = form::fields_of(&rows(), &opening);
    crate::addons::dialogs::open(app, &SPEC, fields, |fields| {
        ParamDialog::new(COMMAND, tl!("Edit Points Only"), Cow::Owned(rows())).previews(true).values(Bind::bound(fields))
    })
}

#[cfg(test)]
mod tests;
