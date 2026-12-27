//! What the dialogs and panels of this crate use of the app's `panels::actions::edits`.

use crate::VectorcraftApp;
use serde_json::Value;

/// The command that makes an action and records into it ([`new_action`]).
pub const NEW_ACTION: &str = "ui.action.new";

/// The command that changes an action's name, function key and color ([`action_options`]).
pub const ACTION_OPTIONS: &str = "ui.action.options";

/// The command that inserts a stop ([`insert_stop`]).
pub const INSERT_STOP: &str = "ui.action.insertStop";

/// The command that inserts a menu item's command as a step ([`insert_menu_item`]).
pub const INSERT_MENU_ITEM: &str = "ui.action.insertMenuItem";

/// The command a Select Object step runs, with {note, caseSensitive, wholeWord} as its params.
pub const SELECT_OBJECT_STEP: &str = "select.byNote";

/// The command that inserts a Select Object step ([`insert_select_object`]).
pub const INSERT_SELECT_OBJECT: &str = "ui.action.insertSelectObject";

/// The longest note a Select Object step searches for, in bytes, as `select.byNote` takes it.
const MAX_SELECT_NOTE: usize = 1024;

/// The note, Case Sensitive and Whole Word in a Select Object step's params, the note without its
/// leading and trailing spaces. Case Sensitive and Whole Word may be left out. No note, an empty
/// note or one longer than 1,024 bytes, a value of another type, or params that are not an object
/// is an error.
pub fn select_object_params(p: &Value) -> Result<(String, bool, bool), String> {
    if !p.is_object() {
        return Err("`params` must be an object".into());
    }
    let key = "note";
    let note = match p.get(key) {
        None | Some(Value::Null) => "",
        Some(v) => v.as_str().ok_or_else(|| format!("`{key}` must be a string"))?,
    }
    .trim();
    if note.is_empty() {
        return Err("the note is empty".into());
    }
    if note.len() > MAX_SELECT_NOTE {
        return Err("the note is longer than 1,024 bytes".into());
    }
    let flag = |key: &str| match p.get(key) {
        None | Some(Value::Null) => Ok(false),
        Some(v) => v.as_bool().ok_or_else(|| format!("`{key}` must be true or false")),
    };
    Ok((note.to_string(), flag("caseSensitive")?, flag("wholeWord")?))
}

/// Makes the set named `name`, empty, and selects it. A name that is empty or taken, or one that would
/// give the set a file Load Actions… refuses ([`model::name_keeps_set_loadable`]), is an error.
pub(crate) fn new_set(app: &mut VectorcraftApp, name: &str) -> Result<(), String> {
    app.panels_actions_edits_new_set(name)
}

/// Renames the set `set` to `name`; a selection, a collapse, the current set and an open dialog keep
/// the set. A name that would give the set a file Load Actions… refuses, counting the steps the
/// recording in progress adds to it ([`model::name_keeps_set_loadable`]), is an error, and then
/// nothing is renamed.
pub(crate) fn rename_set(app: &mut VectorcraftApp, set: &str, name: &str) -> Result<(), String> {
    app.panels_actions_edits_rename_set(set, name)
}

/// Runs the command an answered question confirms. Called once per frame by the dialogs pump; a second
/// pass in the frame finds no answer, as taking removes it. A cancel changes nothing.
pub(crate) fn take_answers(app: &mut VectorcraftApp) {
    app.panels_actions_edits_take_answers()
}
