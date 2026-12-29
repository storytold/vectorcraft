//! Select → Edit Selection…: the document's saved selections in a list, renamed in place or deleted.
//! Nothing changes until OK, which applies every rename and delete as one undo step
//! (`select.editSaved` `edits`); Cancel leaves them as they were. The dialog is the saved-names dialog,
//! which Edit Views shares ([`super::saved_names`]).

use serde_json::{Value, json};
use vectorcraft_engine::doc::SavedSelection;

use super::saved_names::{self, SavedNames};
use crate::VectorcraftApp;

/// The dialog kind of Edit Selection.
pub const KIND: &str = "editSelection";

/// Open Edit Selection on the active document's saved selections.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let names = app.run("select.savedList", json!({}))?;
    let names: Vec<String> = names.as_array().map(|a| a.iter().filter_map(|n| n.as_str().map(str::to_owned)).collect()).unwrap_or_default();
    if names.is_empty() {
        return Err("No saved selections (Select → Save Selection…)".into());
    }
    let dialog =
        SavedNames { kind: KIND, title: tl!("Edit Selection"), list: tl!("Saved Selections"), command: "select.editSaved", max: SavedSelection::MAX };
    saved_names::open(app, dialog, names)?;
    Ok(Value::Null)
}
