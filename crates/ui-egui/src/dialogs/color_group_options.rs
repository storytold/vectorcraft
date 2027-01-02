//! Color Group Options: the name of a color group in the Swatches panel. OK renames the group
//! (`swatch.renameGroup`) and keeps it selected in the panel; its swatches and their colors stay
//! as they are.
//!
//! Fields: `name`. The group being renamed (its name, its place in the list of color groups, the names of
//! its swatches and the document's identity and revert generation at opening) is kept by the dialog's OK.

use craft::ui::patterns::form_dialogs::{DialogFields, Param, ParamKind, ParamResult};
use serde_json::{Value, json};

use super::swatch_options::{NO_WINDOW, field_label, hosted};
use crate::VectorcraftApp;

/// The dialog kind of Color Group Options.
pub const KIND: &str = "colorGroupOptions";

/// A color group as the dialog found it: what tells it apart from the others, since color groups carry nothing else.
struct Identity {
    /// The document and its saved-content generation when the dialog opened.
    doc: u64,
    reverts: u64,
    /// The group's place in the document's list of color groups.
    at: usize,
    /// The group's name.
    group: String,
    /// The names of the group's swatches.
    swatches: Vec<String>,
}

/// `ui.colorGroupOptions {group?}`: open Color Group Options for color group `group`, or without
/// `group` for the color group selected alone in the Swatches panel.
pub fn open(app: &mut VectorcraftApp, p: &Value) -> Result<Value, String> {
    let key = "group";
    let group = match p.get(key) {
        Some(Value::String(g)) => g.clone(),
        None | Some(Value::Null) => {
            crate::panels::swatches::sole_selected_group(app).ok_or("select a color group in the Swatches panel, or pass group")?
        }
        Some(_) => return Err(format!("`{key}` must be a string")),
    };
    let st = app.session.active().ok_or("no document open")?;
    let at = st.doc.swatch_groups.iter().position(|g| g.name == group).ok_or_else(|| format!("no colour group `{group}`"))?;
    let g = &st.doc.swatch_groups[at];
    let identity =
        Identity { doc: st.uid, reverts: st.reverts, at, group: g.name.clone(), swatches: g.swatches.iter().map(|w| w.name.clone()).collect() };
    let mut fields = DialogFields::new();
    fields.set("name", g.name.as_str());
    let ctx = app.ui_ctx.clone().ok_or(NO_WINDOW)?;
    let rows = vec![Param::new("name", field_label(tl!("Name:")), ParamKind::text(""))];
    let dialog = hosted(&ctx, KIND, tl!("Color Group Options"), fields, rows, false, None);
    let ok = move |app: &mut VectorcraftApp, answer: &ParamResult| -> Result<(), String> {
        // A different document, a revert, or a different group closes the draft without renaming.
        if !same_group(app, &identity) {
            return Ok(());
        }
        let name = answer.fields.text("name").unwrap_or_default();
        // The Swatches panel keeps the renamed group selected, [`crate::panels::swatches::after_command`].
        app.run("swatch.renameGroup", json!({ "group": identity.group, "name": name })).map(|_| ())
    };
    super::host::open_held(app, dialog, ok).ok_or(NO_WINDOW)?;
    Ok(Value::Null)
}

/// Whether the dialog's group is still in its document, at the place in the list, under the name
/// and with the swatches it opened with, and the document is still active and has not been reverted.
fn same_group(app: &VectorcraftApp, identity: &Identity) -> bool {
    let Some(st) = app.session.active().filter(|st| st.uid == identity.doc && st.reverts == identity.reverts) else { return false };
    st.doc
        .swatch_groups
        .get(identity.at)
        .is_some_and(|g| g.name == identity.group && g.swatches.iter().map(|w| w.name.as_str()).eq(identity.swatches.iter().map(String::as_str)))
}
