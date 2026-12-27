//! The Variables dialogs (`variable.define`, `variable.rename` as Variable Options, `variable.bind`,
//! `dataset.new`, `dataset.set`, `dataset.rename` and `dataset.select`), opened from Window ›
//! Variables or the command palette. Variable Options shows the variable's name and kind, and OK
//! changes either or both.
//!
//! One dialog covers all of them: what it shows is what the command takes. A variable is a
//! name and a kind; a dataset is a name and one field per variable — a text field for a
//! `text`, `image` (a path) or `graph` (CSV) variable, a checkbox for a `visibility` one.
//! `dataset.set` opens with the row's current values, so editing a row is editing what it
//! already says, and its Name field renames the row. The data set dialogs stay open when OK
//! fails, keeping what was typed.

use craft::ui::contract::Bind;
use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, Param, ParamDialog, ParamKind, ParamResult};
use craft::ui::runtime::env::Label;
use serde_json::{Value, json};
use vectorcraft_doc::{DataValue, VariableKind, Variables};

use crate::VectorcraftApp;

/// The host key of every Variables dialog: one dialog at a time, so opening another command
/// replaces the open one.
pub(crate) const KEY: &str = "variables";

/// The field of Edit Data Set that holds the name of the row it edits, which its Name field
/// renames.
const EDITED: &str = "__dataset";

/// The kinds a variable can have, as `variable.define` names them.
const KINDS: [&str; 4] = ["text", "visibility", "image", "graph"];

/// What the dialog shows for each of [`KINDS`].
fn kind_labels() -> [&'static str; 4] {
    [tl!("Text"), tl!("Visibility"), tl!("Image"), tl!("Graph")]
}

/// The command the dialog runs and what it is called.
fn opened(id: &str) -> Option<&'static str> {
    Some(match id {
        "variable.define" => "New Variable",
        "variable.rename" => "Variable Options",
        "variable.bind" => "Bind Variable",
        "dataset.new" => "New Data Set",
        "dataset.set" => "Edit Data Set",
        "dataset.rename" => "Rename Data Set",
        "dataset.select" => "Select Data Set",
        _ => return None,
    })
}

/// The row `id` renames, which the dialog offers as a dropdown when the document has more than
/// one. Variable Options edits the one the panel has highlighted, so it starts there.
fn rename_of(id: &str) -> Option<&'static str> {
    Some(match id {
        "variable.rename" => "variable",
        "dataset.rename" => "name",
        _ => return None,
    })
}

/// Open `id`'s dialog: OK runs the command with the fields below. `preselect` names the row
/// a rename starts on (the panel's highlighted variable, the active dataset); without it, or
/// when it no longer exists, the first row — the dialog still offers the dropdown.
pub fn open(app: &mut VectorcraftApp, id: &str, preselect: Option<&str>) -> bool {
    let Some(label) = opened(id) else { return false };
    let Some(st) = app.session().active() else {
        app.status(tl!("no document").to_string());
        return true;
    };
    let document = (st.uid, st.reverts);
    let vars = st.doc.variables.clone();
    let mut fields = DialogFields::new();
    match id {
        "variable.define" => {
            fields.set("name", "");
            fields.set("kind", KINDS[0]);
        }
        "variable.bind" => fields.set("variable", ""),
        "dataset.new" => {
            fields.set("name", "");
            value_fields(&vars, vars.datasets.first().map(|d| &d.values), &mut fields);
        }
        "dataset.set" => {
            // Without a row to edit there is nothing to open.
            let Some(name) = vars.active_dataset.clone().or_else(|| vars.datasets.first().map(|d| d.name.clone())) else {
                app.status(tl!("no data set to edit").to_string());
                return true;
            };
            let Some(current) = vars.dataset(&name) else { return true };
            fields.set("name", name.as_str());
            // The row being edited; the Name field renames it.
            fields.set(EDITED, name.as_str());
            value_fields(&vars, Some(&current.values), &mut fields);
            // An empty text value is a value, but its field looks like a field with no value:
            // mark it so OK keeps it until the field is edited.
            for (var, value) in &current.values {
                if matches!(value, DataValue::Text(t) if t.is_empty()) {
                    fields.set(empty_marker(&value_key(var)), true);
                }
            }
        }
        "dataset.select" => fields.set("name", ""),
        _ => {
            // A rename: which row, and its new name.
            let key = rename_of(id).unwrap_or("name");
            let names: Vec<&str> = if key == "variable" {
                vars.variables.iter().map(|v| v.name.as_str()).collect()
            } else {
                vars.datasets.iter().map(|d| d.name.as_str()).collect()
            };
            if names.is_empty() {
                app.status(if key == "variable" { tl!("no variable to rename").to_string() } else { tl!("no data set to rename").to_string() });
                return true;
            }
            let row = preselect.filter(|p| names.contains(p)).or(names.first().copied()).unwrap_or_default();
            fields.set(key, row);
            // Variable Options' Name and Kind rows default to the variable's own.
            if key != "variable" {
                fields.set("newName", "");
            }
        }
    }
    let Some(ctx) = app.ui_ctx() else {
        app.status(tl!("no window").to_string());
        return true;
    };
    let (command, title) = (id.to_string(), tl!(label).to_string());
    let build_id = command.clone();
    let dialog = HostedParamDialog::new(&ctx, KEY, fields, move |fields| {
        let rows = params(&vars, &build_id, fields);
        ParamDialog::command(KEY, Label::from(title.clone()), rows).values(Bind::bound(fields))
    });
    crate::host::open_held(app, dialog, move |app, result| ok(app, document, &command, result));
    true
}

/// Runs `command` with what the confirmed `result` says. A data set dialog answers the error, which
/// keeps it open with what was typed (a taken or empty name); any other command's error goes to the
/// status line and the dialog closes.
fn ok(app: &mut VectorcraftApp, (document, reverts): (u64, u64), command: &str, result: &ParamResult) -> Result<(), String> {
    let Some(st) = app.session().active().filter(|st| st.uid == document) else {
        return Err(tl!("These changes belong to the document this dialog was opened for.").to_owned());
    };
    if st.reverts != reverts {
        return Err(tl!("The document was reverted. Reopen this dialog to continue.").to_owned());
    }
    let params = params_of(command, result, &st.doc.variables);
    let Err(e) = app.run(command, params) else { return Ok(()) };
    if matches!(command, "dataset.new" | "dataset.set") {
        return Err(e);
    }
    app.status(e);
    Ok(())
}

/// Variable Options' Name and Kind defaults for the variable `name`: its name, and its kind as
/// `variable.rename` takes it (empty for a variable of unknown kind, which OK leaves as it is).
fn defaults_of(vars: &Variables, name: &str) -> (String, &'static str) {
    let kind = vars.variable(name).map(|v| v.kind).filter(|k| *k != VariableKind::Unknown).map(VariableKind::label).unwrap_or_default();
    (name.to_string(), kind)
}

/// Whether `id` opens one of these dialogs.
pub fn opens(id: &str) -> bool {
    opened(id).is_some()
}

/// One field per variable, prefilled from `current` (the row being edited, else the first row
/// so a new one starts from something rather than from nothing).
fn value_fields(vars: &Variables, current: Option<&std::collections::BTreeMap<String, DataValue>>, out: &mut DialogFields) {
    for v in &vars.variables {
        let key = value_key(&v.name);
        match (current.and_then(|c| c.get(&v.name)), v.kind) {
            (Some(DataValue::Text(t)), _) => out.set(key, t.to_string()),
            (Some(DataValue::Visible(b)), _) => out.set(key, *b),
            (Some(DataValue::Image(p)), _) => out.set(key, p.to_string()),
            (Some(DataValue::Graph(c)), _) => out.set(key, c.to_string()),
            // Without a value in the row a text, image or graph field starts empty (no value in
            // this row) and a visibility one starts shown: its false is a value, so it is never
            // "unset".
            (None, VariableKind::Text | VariableKind::Image | VariableKind::Graph) => out.set(key, ""),
            (None, VariableKind::Visibility) => out.set(key, true),
            // A variable of unknown kind takes no value, so it has no field.
            (None, VariableKind::Unknown) => {}
        }
    }
}

/// A variable name as a field key. A field key shares the dialog's flat namespace with the
/// command's own parameters, so names are prefixed to stay clear of `name` and `values`.
fn value_key(name: &str) -> String {
    format!("value:{name}")
}

/// The key that marks the field `key` as holding the edited row's empty text value. Editing the
/// field removes the mark.
fn empty_marker(key: &str) -> String {
    format!("__empty:{key}")
}

/// A dropdown row over the document's names (shown as they are, never translated). The empty
/// option is first so a fresh dialog can still be filled in.
fn names_row(key: &str, label: &'static str, names: Vec<&str>) -> Param {
    let options =
        std::iter::once((String::new(), Label::from(""))).chain(names.into_iter().map(|n| (n.to_string(), Label::from(n.to_string())))).collect();
    Param::new(key, Label::from(label), ParamKind::choice(options, None))
}

/// A text row.
fn text_row(key: &str, label: &'static str, default: &str) -> Param {
    Param::new(key, Label::from(label), ParamKind::text(default))
}

/// The Kind row: the kinds by their translated names, while the field keeps the command's own word.
fn kind_row(default: Option<String>) -> Param {
    let options = KINDS.iter().zip(kind_labels()).map(|(k, l)| (k.to_string(), Label::from(l))).collect();
    Param::new("kind", Label::from(tl!("Kind")), ParamKind::choice(options, default))
}

/// The rows of `id`'s dialog over the document's `vars` and the dialog's current `fields`.
fn params(vars: &Variables, id: &str, fields: &DialogFields) -> Vec<Param> {
    let variables: Vec<&str> = vars.variables.iter().map(|v| v.name.as_str()).collect();
    let datasets: Vec<&str> = vars.datasets.iter().map(|d| d.name.as_str()).collect();
    match id {
        "variable.define" => vec![text_row("name", tl!("Name"), ""), kind_row(Some(KINDS[0].to_string()))],
        // Variable Options: which variable, and its name and kind; picking another variable
        // starts the two rows over from that one.
        "variable.rename" => {
            let (name, kind) = defaults_of(vars, fields.text("variable").unwrap_or_default());
            vec![
                names_row("variable", tl!("Variable"), variables).resets(["newName", "kind"]),
                text_row("newName", tl!("Name"), &name),
                kind_row((!kind.is_empty()).then(|| kind.to_string())),
            ]
        }
        "variable.bind" => vec![names_row("variable", tl!("Variable"), variables)],
        "dataset.select" => vec![names_row("name", tl!("Data Set"), datasets)],
        "dataset.rename" => vec![names_row("name", tl!("Data Set"), datasets), text_row("newName", tl!("New Name"), "")],
        _ => {
            let mut rows = vec![text_row("name", tl!("Name"), "")];
            if vars.variables.is_empty() {
                rows.push(Param::read_only_text("note", "", tl!("Define a variable first")));
                return rows;
            }
            // One row per variable, in the order they are defined, each with the editor its kind takes.
            for v in &vars.variables {
                let key = value_key(&v.name);
                let label = Label::from(v.name.clone());
                match v.kind {
                    VariableKind::Text | VariableKind::Image => {
                        rows.push(Param::new(key.as_str(), label, ParamKind::text("")).resets([empty_marker(&key)]));
                    }
                    VariableKind::Graph => rows.push(Param::new(key.as_str(), label, ParamKind::text("")).multiline(4)),
                    VariableKind::Visibility => rows.push(Param::new(key.as_str(), label, ParamKind::bool(true))),
                    VariableKind::Unknown => {}
                }
            }
            rows
        }
    }
}

/// The `values` object the dialog's fields mean: a text, image or graph variable whose field is
/// empty carries no value in this row, except a text variable whose value in the edited row was
/// already the empty text, which keeps it. A visibility checkbox is always a value — its false,
/// too.
fn values_of(fields: &DialogFields, vars: &Variables) -> Value {
    let mut out = serde_json::Map::new();
    for v in &vars.variables {
        let key = value_key(&v.name);
        match v.kind {
            VariableKind::Text | VariableKind::Image | VariableKind::Graph => {
                let text = fields.text(&key).unwrap_or_default();
                if !text.is_empty() || (v.kind == VariableKind::Text && fields.bool(&empty_marker(&key)).unwrap_or(false)) {
                    out.insert(v.name.clone(), json!(text));
                }
            }
            VariableKind::Visibility => {
                out.insert(v.name.clone(), json!(fields.bool(&key).unwrap_or(false)));
            }
            VariableKind::Unknown => {}
        }
    }
    Value::Object(out)
}

/// The params of `command` for the confirmed `result`.
fn params_of(command: &str, result: &ParamResult, vars: &Variables) -> Value {
    let f = &result.fields;
    let text = |key: &str| f.text(key).unwrap_or_default().to_string();
    let name = text("name");
    match command {
        "variable.define" => json!({"name": name, "kind": text("kind")}),
        "variable.bind" => json!({"variable": text("variable")}),
        // A Name the Variable field just reset keeps the variable's name (an emptied one is sent,
        // and refused), and a reset or empty Kind (a variable of unknown kind) keeps its kind.
        "variable.rename" => {
            let variable = text("variable");
            let new_name = f.text("newName").map_or_else(|| defaults_of(vars, &variable).0, str::to_string);
            match f.text("kind").filter(|k| !k.is_empty()) {
                // Any kind word goes to the command, which refuses one it doesn't know.
                Some(kind) => json!({"name": variable, "newName": new_name, "kind": kind}),
                None => json!({"name": variable, "newName": new_name}),
            }
        }
        "dataset.rename" => json!({"name": name, "newName": text("newName")}),
        "dataset.new" => json!({"name": name, "values": values_of(f, vars)}),
        "dataset.set" => json!({"name": text(EDITED), "newName": name, "values": values_of(f, vars)}),
        "dataset.select" => json!({"name": name}),
        _ => json!({}),
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {

    /// `KEY` of this module.
    pub const KEY: &str = super::KEY;

    /// `value_key` of this module.
    pub fn value_key(name: &str) -> String {
        super::value_key(name)
    }
}
