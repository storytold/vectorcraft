//! Release All Containers in the interface: its dialog (where to release, the selection or the
//! whole document, and which containers: groups, clipping masks and compound paths), which
//! previews on the canvas and runs `addon.cleanup.releaseAll` on OK, one undo step. It opens on the
//! selection, or the document while nothing is selected, with every kind ticked.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamDialog, ParamKind};
use serde_json::{Value, json};

use crate::VectorcraftApp;
use crate::addons::dialogs::{self, Spec};
use crate::dialogs::form;

/// The command.
pub const COMMAND: &str = "addon.cleanup.releaseAll";
/// Where it releases, as the command's `scope` names it, and the labels.
const SCOPES: [(&str, &str); 2] = [("selection", "Selection"), ("document", "Document")];
/// The kinds of container, as the command names them, and their labels.
const KINDS: [(&str, &str); 3] = [("groups", "Groups"), ("clipGroups", "Clipping Masks"), ("compoundPaths", "Compound Paths")];

/// How the dialog's values reach the command.
pub(crate) static SPEC: Spec = Spec { command: COMMAND, params, found: None, pin_opening_artboard: false };

/// The dialog's rows.
fn rows() -> Vec<Param> {
    let scopes = SCOPES.iter().map(|&(id, label)| (id.to_string(), tl!(label).into())).collect();
    let mut rows = vec![Param::new("scope", tl!("Release In:"), ParamKind::choice(scopes, Some(SCOPES[0].0.into())))];
    rows.extend(KINDS.iter().map(|&(key, label)| Param::new(key, tl!(label), ParamKind::bool(true))));
    rows
}

/// The command's parameters from the dialog's fields.
pub(crate) fn params(fields: &DialogFields) -> Value {
    Value::Object(form::json_of(&rows(), fields))
}

/// Opens the dialog on the selection, or the document while nothing is selected, with every kind
/// of container ticked.
pub(crate) fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let selected = !app.session.active().ok_or("no document open")?.selection.is_empty();
    let scope = if selected { "selection" } else { "document" };
    let opening = json!({ "scope": scope, "groups": true, "clipGroups": true, "compoundPaths": true });
    let fields = form::fields_of(&rows(), opening.as_object().ok_or("no options")?);
    dialogs::open(app, &SPEC, fields, move |fields| {
        let any = KINDS.iter().any(|(key, _)| fields.bool(key).unwrap_or(true));
        let somewhere = selected || fields.text("scope") != Some("selection");
        let reason = if any { tl!("Nothing is selected.") } else { tl!("Tick at least one kind of container.") };
        ParamDialog::new(COMMAND, tl!("Release All Containers"), rows())
            .previews(true)
            .ok_enabled(any && somewhere)
            .ok_reason(reason.into())
            .values(Bind::bound(fields))
    })
}

#[cfg(test)]
mod tests;
