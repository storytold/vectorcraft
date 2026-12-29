//! Variables (data merge): named values bound to objects, applied per dataset.
//!
//! One template document produces many variants: bind a type object to a `text`
//! variable, anything to a `visibility` variable, a linked image or placed document to an `image`
//! variable, or a graph root to a `graph` variable (CSV data), put a row of values in
//! each dataset, and `dataset.select` swaps the whole document to that row in one undo
//! step. `dataset.import` / `dataset.export` move those rows as CSV (header: one
//! variable name per column, which export writes with `#` before a visibility variable and `@`
//! before an image variable); import replaces the datasets, names the rows Data Set 1, 2…,
//! also reads tab-separated files, and reads header cells that define new variables (`#` for
//! visibility, `@` for image, `%` for graph, whose cells name graph data files, no prefix for
//! text). `variable.loadLibrary` replaces the variables and data sets with the
//! variables and data sets of a variable library, the XML file of the reference app's Save
//! Variable Library, and `variable.saveLibrary` writes the variables and data sets as one.
//! `variable.import` (the panel's Import…) runs one of the two readers by the file's extension.
//! Agents reach every command through `run_command`, like all engine commands.

use std::collections::{BTreeMap, BTreeSet};

use serde_json::{Value, json};
use vectorcraft_doc::{DataSet, DataValue, Document, NodeId, NodeKind, Selection, Variable, VariableKind, Variables};

use super::edit::selected_roots;
use super::fileio::{absolute_path, read_file_head, write_file};
use super::textedit::set_story_text;
use super::{
    CommandSpec, EngineError, Result, Session, bad, checked_ids_or_selection, checked_ids_param, cmd, has_doc, has_selection, links,
    recorded_switch_or, str_param,
};

mod csv;
pub(crate) use csv::csv_escape;
mod library;

pub use csv::utf16_order_without_mark;
use csv::{MAX_GRAPH_CSV, dataset_export, dataset_import};
pub(crate) use library::{give_svg_library, percent_decoded, svg_library};
use library::{load_library, save_library};

/// The longest variable or dataset name, in characters (names arrive from MCP and files).
const MAX_NAME: usize = 255;

/// Lock Variables refuses New Variable, Delete Variable, Rename Variable (Variable Options),
/// Make … Dynamic, an import whose header would define a variable and a Load Variable Library
/// that would delete or define one; binding, unbinding and the other dataset commands still run.
fn variables_unlocked(s: &Session) -> std::result::Result<(), String> {
    has_doc(s)?;
    if s.active().is_some_and(|st| st.doc.variables.locked) { Err("variables are locked".into()) } else { Ok(()) }
}

/// Make … Dynamic needs a selection, and defines a variable, which Lock Variables refuses.
fn selection_and_unlocked(s: &Session) -> std::result::Result<(), String> {
    has_selection(s)?;
    variables_unlocked(s)
}

/// Ends a typing session as [`Session::edit`] would, before a command compares the document,
/// so the typing is its own undo step whether or not the command then changes anything.
pub(super) fn settle_typing(s: &mut Session) -> Result<()> {
    if !s.previewing && super::typing_in_progress(s) {
        super::settle_interaction(s)?;
    }
    Ok(())
}

/// [`Session::edit`] for a command that changes only the variables and data sets and may change
/// nothing, such as binding art to the variable it already has: `f` runs on a copy of them, and
/// only a copy that differs becomes an undo step. When nothing changed, the undo and redo steps and
/// the saved state stay as they were.
fn edit_variables<T>(s: &mut Session, label: &str, f: impl FnOnce(&mut Variables) -> Result<T>) -> Result<T> {
    settle_typing(s)?;
    let st = s.doc()?;
    let mut vars = st.doc.variables.clone();
    let v = f(&mut vars)?;
    if vars != st.doc.variables {
        s.edit(label, |d, _| {
            d.variables = vars;
            Ok(())
        })?;
    }
    Ok(v)
}

/// [`Session::edit`] for applying a data set, which may change nothing when the art already shows
/// the active row: `f` runs on a copy of the document and the selection, and only a document that
/// differs becomes an undo step, with the selection `f` left. When the document did not change, the
/// undo and redo steps and the saved state stay as they were, and a selection `f` changed is set
/// without an undo step. When the active row is applied again and the art already shows it,
/// threaded type is compared after its story flows through its frames, as [`Session::edit`] flows
/// it; any other change is an undo step without that extra flow.
fn edit_if_changed<T>(s: &mut Session, label: &str, f: impl FnOnce(&mut Document, &mut Selection) -> Result<T>) -> Result<T> {
    settle_typing(s)?;
    let st = s.doc()?;
    let mut doc = (*st.doc).clone();
    let mut sel = st.selection.clone();
    let v = f(&mut doc, &mut sel)?;
    let vars = &st.doc.variables;
    if doc != *st.doc
        && !doc.text_threads.is_empty()
        && doc.variables == *vars
        && vars.active_dataset.as_deref().and_then(|n| vars.dataset(n)).is_some_and(|ds| ds.matches(&st.doc.captured_values()))
    {
        super::fileio::reflow_edited_threads(&st.doc, &mut doc);
    }
    if doc != *st.doc {
        s.edit(label, |d, selection| {
            *d = doc;
            *selection = sel;
            Ok(())
        })?;
    } else if sel != st.selection {
        s.select(|_, selection| *selection = sel)?;
    }
    Ok(v)
}

fn var_name(p: &Value, cmd: &str) -> Result<String> {
    named(str_param(p, "name"), "name", cmd)
}

/// `key`'s value, as a name: trimmed, not empty and at most [`MAX_NAME`] characters.
fn named(v: Option<&str>, key: &str, cmd: &str) -> Result<String> {
    match v.map(str::trim).filter(|v| !v.is_empty()) {
        Some(v) if v.chars().count() > MAX_NAME => Err(bad(cmd, format!("`{key}` is longer than {MAX_NAME} characters"))),
        Some(v) => Ok(v.to_string()),
        None => Err(bad(cmd, format!("missing `{key}`"))),
    }
}

/// `key`'s value as a name, or `None` when it is missing or empty.
fn optional_name(p: &Value, key: &str, cmd: &str) -> Result<Option<String>> {
    super::trimmed_param(p, key, cmd)?.map(|v| named(Some(v), key, cmd)).transpose()
}

/// The `names` of a delete, or without them `fallback` (what the panel acts on) as the one name.
fn names_param(p: &Value, cmd: &str, fallback: Option<String>, nothing: &str) -> Result<Vec<String>> {
    let Some(given) = p.get("names") else {
        return fallback.map(|n| vec![n]).ok_or_else(|| bad(cmd, nothing.to_string()));
    };
    match given.as_array() {
        Some(names) if !names.is_empty() => names.iter().map(|n| named(n.as_str(), "names", cmd)).collect(),
        _ => Err(bad(cmd, "`names` must be a list of names")),
    }
}

/// Refuse what a variable of `kind` can't be bound to: art on a hidden layer or in a hidden group,
/// art on a locked artboard, and, unless `kind` is visibility, art that is locked or on a locked
/// layer or in a locked group; a text variable only drives type; an image variable only drives an
/// image object or a placed document; a variable of unknown kind drives nothing.
fn check_bindable(doc: &vectorcraft_doc::Document, ids: &[NodeId], kind: VariableKind, cmd: &str) -> Result<()> {
    if kind == VariableKind::Unknown {
        return Err(bad(cmd, "a variable of unknown kind can't be bound to objects"));
    }
    let locks = doc.locked_artboards();
    for id in ids {
        match doc.node(*id) {
            None => return Err(EngineError::NoNode(*id)),
            Some(_) if !doc.variable_target_with(&locks, *id, kind) => return Err(bad(cmd, not_a_target(doc, *id, kind))),
            Some(n) if kind == VariableKind::Text && !matches!(n.kind, NodeKind::Text(_)) => {
                return Err(bad(cmd, format!("node {} is not type", id.0)));
            }
            Some(n) if kind == VariableKind::Image && !n.takes_image_variable() => {
                return Err(bad(cmd, format!("node {} is not an image or a linked file", id.0)));
            }
            Some(n) if kind == VariableKind::Graph && n.extras().graph.is_none() => {
                return Err(bad(cmd, format!("node {} is not a graph", id.0)));
            }
            Some(_) => {}
        }
    }
    Ok(())
}

/// Why `variable_target` refuses `id` for a variable of `kind`: the object is locked, a group or
/// layer that holds it is locked, one that holds it is hidden, or it is on a locked artboard,
/// checked in that order. For a visibility variable, the object and group lock checks are skipped.
fn not_a_target(doc: &vectorcraft_doc::Document, id: NodeId, kind: VariableKind) -> String {
    let holders: Vec<&vectorcraft_doc::Node> =
        doc.ancestry(id).unwrap_or_default().into_iter().filter(|i| *i != id).filter_map(|i| doc.node(i)).collect();
    let locks = kind != VariableKind::Visibility;
    if locks && doc.node(id).is_some_and(|n| n.locked) {
        format!("node {} is locked", id.0)
    } else if locks && holders.iter().any(|n| n.locked) {
        format!("node {} is in a locked group or layer", id.0)
    } else if holders.iter().any(|n| !n.visible) {
        format!("node {} is in a hidden group or layer", id.0)
    } else {
        format!("node {} is on a locked artboard", id.0)
    }
}

/// Refuse to bind the text variable `name` to type that already has a different text variable:
/// a type object holds one text variable. The error names the one it has (the first defined, in
/// a document that holds two). An object already bound to `name` is not refused, and variables
/// of other kinds are not counted.
fn check_one_text_variable(doc: &vectorcraft_doc::Document, ids: &[NodeId], name: &str, cmd: &str) -> Result<()> {
    for id in ids {
        let Some(bound) = doc.variables.bindings.get(id).filter(|b| !b.contains(name)) else { continue };
        let held = doc.variables.variables.iter().find(|v| v.kind == VariableKind::Text && bound.contains(&v.name));
        if let Some(v) = held {
            return Err(bad(cmd, format!("node {} already has the text variable `{}`", id.0, v.name)));
        }
    }
    Ok(())
}

fn dataset_value(cmd: &str, var: &str, kind: VariableKind, v: &Value) -> Result<DataValue> {
    match kind {
        VariableKind::Text => v.as_str().map(|t| DataValue::Text(t.to_string())),
        VariableKind::Visibility => v.as_bool().map(DataValue::Visible),
        // An image value is a path string; empty is not a file to open.
        VariableKind::Image => v.as_str().map(str::trim).filter(|t| !t.is_empty()).map(|t| DataValue::Image(t.to_string())),
        VariableKind::Graph => v
            .as_str()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .and_then(|t| if t.len() > MAX_GRAPH_CSV { None } else { Some(DataValue::Graph(t.to_string())) }),
        VariableKind::Unknown => None,
    }
    .ok_or_else(|| bad(cmd, format!("value for `{var}` must match its variable kind")))
}

/// The `values` object of `dataset.new` / `dataset.set`, each entry checked against its
/// variable's kind. Every name must be a variable the document defines: a value nothing
/// reads is a typo, not a value to keep.
fn values_param(vars: &Variables, p: &Value, cmd: &str) -> Result<BTreeMap<String, DataValue>> {
    let mut out = BTreeMap::new();
    let Some(given) = p.get("values") else { return Ok(out) };
    let Some(obj) = given.as_object() else { return Err(bad(cmd, "`values` must be an object")) };
    for (var, v) in obj {
        let kind = vars.variable(var).map(|d| d.kind).ok_or_else(|| bad(cmd, format!("no variable named `{var}`")))?;
        out.insert(var.clone(), dataset_value(cmd, var, kind, v)?);
    }
    Ok(out)
}

fn define(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.define";
    let name = var_name(p, C)?;
    let kind = str_param(p, "kind").and_then(VariableKind::parse).ok_or_else(|| bad(C, "`kind` must be `text`, `visibility`, `image` or `graph`"))?;
    if s.doc()?.doc.variables.variable(&name).is_some() {
        return Err(bad(C, format!("variable `{name}` is already defined")));
    }
    s.edit("New Variable", |d, _| {
        d.variables.variables.push(Variable { name: name.clone(), kind });
        Ok(())
    })?;
    Ok(json!({"name": name, "kind": kind.label()}))
}

/// Whether the object `id`, bound to the variable `name`, can stay bound to it once the variable
/// is of `kind`: a text variable drives type that holds no other text variable, an image variable
/// drives an image object or a placed document, a graph variable drives a graph root, and a visibility variable drives
/// any object. Locks and hidden layers don't count, as they don't unbind anything else either.
fn keeps_binding(doc: &Document, id: NodeId, name: &str, kind: VariableKind) -> bool {
    let Some(n) = doc.node(id) else { return false };
    match kind {
        VariableKind::Text => {
            matches!(n.kind, NodeKind::Text(_))
                && !doc.variables.bindings.get(&id).is_some_and(|bound| {
                    doc.variables.variables.iter().any(|v| v.kind == VariableKind::Text && v.name != name && bound.contains(&v.name))
                })
        }
        VariableKind::Visibility => true,
        VariableKind::Image => n.takes_image_variable(),
        VariableKind::Graph => n.extras().graph.is_some(),
        VariableKind::Unknown => false,
    }
}

/// Variable Options: rename a variable (`newName`), change its kind (`kind`), or both, in one undo
/// step, carrying its bindings and its values in every data set to the new name. A kind change
/// unbinds the objects that can't hold the new kind ([`keeps_binding`]) and drops the variable's
/// value in every data set. A call that changes nothing adds no undo step.
fn rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.rename";
    let from = var_name(p, C)?;
    // An omitted key is no change; a null, like any other value that isn't a name or a kind, is refused.
    let to = match p.get("newName") {
        None => None,
        Some(v) => Some(named(v.as_str(), "newName", C)?),
    };
    let kind = match p.get("kind") {
        None => None,
        Some(v) => Some(v.as_str().and_then(VariableKind::parse).ok_or_else(|| bad(C, "`kind` must be `text`, `visibility`, `image` or `graph`"))?),
    };
    if to.is_none() && kind.is_none() {
        return Err(bad(C, "missing `newName` or `kind`"));
    }
    let doc = &s.doc()?.doc;
    let Some(old) = doc.variables.variable(&from) else {
        return Err(bad(C, format!("no variable named `{from}`")));
    };
    let to = to.unwrap_or_else(|| from.clone());
    if to != from && doc.variables.variable(&to).is_some() {
        return Err(bad(C, format!("variable `{to}` already exists")));
    }
    let kind = kind.unwrap_or(old.kind);
    let retyped = kind != old.kind;
    let unbound: Vec<NodeId> =
        if retyped { doc.variables.objects_of(&from).into_iter().filter(|id| !keeps_binding(doc, *id, &from, kind)).collect() } else { Vec::new() };
    let label = if retyped { "Variable Options" } else { "Rename Variable" };
    let dropped = edit_variables(s, label, |vars| {
        let v = vars.variables.iter_mut().find(|v| v.name == from).ok_or_else(|| bad(C, format!("no variable named `{from}`")))?;
        v.name = to.clone();
        v.kind = kind;
        for id in &unbound {
            vars.unbind(*id, &from);
        }
        for bound in vars.bindings.values_mut() {
            if bound.remove(&from) {
                bound.insert(to.clone());
            }
        }
        let mut dropped = 0;
        for ds in &mut vars.datasets {
            match ds.values.remove(&from) {
                // A rename alone carries every value, one that doesn't fit the kind included; a kind
                // change drops them all, as none was given for the new kind.
                Some(value) if !retyped => {
                    ds.values.insert(to.clone(), value);
                }
                Some(_) => dropped += 1,
                None => {}
            }
        }
        Ok(dropped)
    })?;
    // The highlight names a variable, so it follows the rename rather than going stale. A call
    // that leaves the name as it was leaves the revision alone too.
    let st = s.doc_mut()?;
    if to != from && st.variables_highlight.as_deref() == Some(from.as_str()) {
        st.variables_highlight = Some(to.clone());
        st.revision += 1;
    }
    Ok(json!({"from": from, "name": to, "kind": kind.label(), "unbound": unbound.iter().map(|i| i.0).collect::<Vec<_>>(), "droppedValues": dropped}))
}

/// Make Text / Visibility / Image / Graph Dynamic: define a variable of that kind and bind the
/// selection to it in one step, naming it after what it drives — the panel's buttons.
fn make_dynamic(s: &mut Session, kind: VariableKind, stem: &str) -> Result<Value> {
    // Errors name the command that ran: `variable.make{stem}Dynamic`.
    let c = &format!("variable.make{stem}Dynamic");
    let ids = selected_roots(s)?;
    if ids.is_empty() {
        return Err(bad(c, "select the objects to bind"));
    }
    let doc = &s.doc()?.doc;
    check_bindable(doc, &ids, kind, c)?;
    // Named after the first object it drives, as the reference panel does; a second variable
    // over the same art takes a number rather than colliding.
    let shown = ids.first().and_then(|id| doc.node(*id)).map(|n| n.display_name()).unwrap_or_default();
    let base: String = match shown.trim() {
        "" => stem.to_string(),
        b => b.chars().take(MAX_NAME - 8).collect(),
    };
    let mut name = base.clone();
    let mut n = 2;
    while doc.variables.variable(&name).is_some() {
        name = format!("{base} {n}");
        n += 1;
    }
    if kind == VariableKind::Text {
        check_one_text_variable(doc, &ids, &name, c)?;
    }
    s.edit("Make Dynamic", |d, _| {
        d.variables.variables.push(Variable { name: name.clone(), kind });
        for id in &ids {
            d.variables.bind(*id, &name);
        }
        Ok(())
    })?;
    Ok(json!({"name": name, "kind": kind.label(), "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>()}))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    // Without `names`, the highlighted variable: what the panel's bin and the menu item delete.
    let highlighted = s.doc()?.variables_highlight.clone();
    let names = names_param(p, "variable.delete", highlighted, "no variable highlighted")?;
    let n = edit_variables(s, "Delete Variables", |v| Ok(v.prune(&names)))?;
    // A highlight of a variable that is gone highlights nothing.
    let st = s.doc_mut()?;
    st.drop_stale_variables_highlight();
    st.revision += 1;
    Ok(json!({"deleted": n}))
}

fn list(s: &mut Session, _p: &Value) -> Result<Value> {
    let xml_id = s.prefs.identify_objects_by == "xmlId";
    let st = s.doc()?;
    let vars = &st.doc.variables.variables;
    let objects = st.doc.variables.objects_by_name();
    let variables: Vec<Value> = variable_order(st, xml_id)
        .into_iter()
        .filter_map(|i| vars.get(i))
        .map(|v| {
            let bindings = objects.get(v.name.as_str()).map_or(0, Vec::len);
            json!({"name": v.name, "kind": v.kind.label(), "bindings": bindings})
        })
        .collect();
    let sort = json!({"by": st.variables_sort.by.id(), "descending": st.variables_sort.descending});
    Ok(json!({"variables": variables, "locked": st.doc.variables.locked, "sort": sort}))
}

/// Lock Variables: without `locked` it toggles. Setting the state the document already has
/// does not edit the document or add an undo step.
fn lock(s: &mut Session, p: &Value) -> Result<Value> {
    let was = s.doc()?.doc.variables.locked;
    let locked = recorded_switch_or(p, "locked", !was, "variable.lock")?;
    if locked != was {
        s.edit(if locked { "Lock Variables" } else { "Unlock Variables" }, |d, _| {
            d.variables.locked = locked;
            Ok(())
        })?;
    }
    Ok(json!({"locked": locked}))
}

fn bind(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.bind";
    let name = named(str_param(p, "variable"), "variable", C)?;
    let ids = checked_ids_or_selection(s, p, C)?;
    if ids.is_empty() {
        return Err(bad(C, "nothing to bind"));
    }
    let doc = &s.doc()?.doc;
    let kind = doc.variables.variable(&name).map(|v| v.kind).ok_or_else(|| bad(C, format!("no variable named `{name}`")))?;
    check_bindable(doc, &ids, kind, C)?;
    if kind == VariableKind::Text {
        check_one_text_variable(doc, &ids, &name, C)?;
    }
    // Binding again is not a second binding, and says so rather than counting as a change.
    let already: Vec<u64> = ids.iter().filter(|id| doc.variables.objects_of(&name).contains(id)).map(|id| id.0).collect();
    let n = edit_variables(s, "Bind Variable", |v| Ok(ids.iter().filter(|id| v.bind(**id, &name)).count()))?;
    Ok(json!({"variable": name, "ids": ids.iter().map(|i| i.0).collect::<Vec<_>>(), "bound": n, "already": already}))
}

fn unbind(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.unbind";
    // Explicit bindings can include both a group and its children; retain every supplied ID.
    let ids = if p.get("ids").is_some_and(|v| !v.is_null()) { checked_ids_param(s, p, "ids", C)? } else { checked_ids_or_selection(s, p, C)? };
    let name = defined_variable(s, p, C)?;
    let n = edit_variables(s, "Unbind Variable", |vars| {
        let mut n = 0;
        for id in &ids {
            // With `variable` only that one binding goes; without it, every one the object has.
            match &name {
                Some(v) => n += usize::from(vars.unbind(*id, v)),
                None => n += usize::from(vars.bindings.remove(id).is_some()),
            }
        }
        Ok(n)
    })?;
    Ok(json!({"unbound": n}))
}

/// The kind of variable that drives the content of `n`: text for type, image for an image object
/// or a placed document, and graph for a graph root. `None` for other objects, which have only a visibility slot.
pub(crate) fn content_kind(n: &vectorcraft_doc::Node) -> Option<VariableKind> {
    match &n.kind {
        NodeKind::Text(_) => Some(VariableKind::Text),
        NodeKind::Image(_) | NodeKind::PlacedDocument(_) => Some(VariableKind::Image),
        _ if n.extras().graph.is_some() => Some(VariableKind::Graph),
        _ => None,
    }
}

/// The variables of `kind` bound to `id`, in the order they are defined.
fn bound_of_kind(vars: &Variables, id: NodeId, kind: VariableKind) -> Vec<String> {
    let Some(bound) = vars.bindings.get(&id) else { return Vec::new() };
    vars.variables.iter().filter(|v| v.kind == kind && bound.contains(&v.name)).map(|v| v.name.clone()).collect()
}

/// The slot `variable.setBinding` names: an object's visibility, or its content.
fn slot_kind(doc: &Document, id: NodeId, p: &Value, cmd: &str) -> Result<(&'static str, VariableKind)> {
    let node = doc.node(id).ok_or(EngineError::NoNode(id))?;
    match str_param(p, "slot") {
        Some("visibility") => Ok(("visibility", VariableKind::Visibility)),
        Some("content") => {
            content_kind(node).map(|k| ("content", k)).ok_or_else(|| bad(cmd, format!("node {} has no content a variable can drive", id.0)))
        }
        _ => Err(bad(cmd, "`slot` must be `visibility` or `content`")),
    }
}

/// Bind one object's visibility or content to one variable, or to none, in one undo step: the
/// object's other variables of that slot's kind are unbound. The content of type takes a text
/// variable, of a linked image or a placed document an image variable and of a graph root a graph variable; an embedded
/// image can't be bound to an image variable. The checks of `variable.bind` apply, and nothing
/// changes when one fails. A call that leaves the bindings as they were adds no undo step.
fn set_binding(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.setBinding";
    let id = p.get("id").and_then(Value::as_u64).map(NodeId).ok_or_else(|| bad(C, "`id` must be an object id"))?;
    let variable = match p.get("variable") {
        None | Some(Value::Null) => None,
        Some(v) => Some(named(v.as_str(), "variable", C)?),
    };
    let doc = &s.doc()?.doc;
    let (slot, kind) = slot_kind(doc, id, p, C)?;
    if let Some(name) = &variable {
        let have = doc.variables.variable(name).map(|v| v.kind).ok_or_else(|| bad(C, format!("no variable named `{name}`")))?;
        if have != kind {
            return Err(bad(C, format!("variable `{name}` is a {} variable, and this slot takes a {} variable", have.label(), kind.label())));
        }
        check_bindable(doc, &[id], kind, C)?;
        if kind == VariableKind::Image && matches!(doc.node(id).map(|n| &n.kind), Some(NodeKind::Image(im)) if im.link.is_none()) {
            return Err(bad(C, format!("node {} is an embedded image, and an image variable drives only a linked image", id.0)));
        }
    }
    let unbound: Vec<String> = bound_of_kind(&doc.variables, id, kind).into_iter().filter(|n| Some(n) != variable.as_ref()).collect();
    let label = if variable.is_some() { "Bind Variable" } else { "Unbind Variable" };
    edit_variables(s, label, |vars| {
        for n in &unbound {
            vars.unbind(id, n);
        }
        if let Some(n) = &variable {
            vars.bind(id, n);
        }
        Ok(())
    })?;
    Ok(json!({"id": id.0, "slot": slot, "variable": variable, "unbound": unbound}))
}

/// The `variable` a command names, which must be defined; `None` when it names none.
fn defined_variable(s: &Session, p: &Value, cmd: &str) -> Result<Option<String>> {
    let name = optional_name(p, "variable", cmd)?;
    if let Some(v) = &name
        && s.doc()?.doc.variables.variable(v).is_none()
    {
        return Err(bad(cmd, format!("no variable named `{v}`")));
    }
    Ok(name)
}

/// Highlight one Variables panel row: what the panel's Delete, Options… and Select Bound
/// Object act on. Panel state, not art selection: not saved, not an undo step (an empty
/// or missing `variable` clears it), like `layer.highlight`.
fn highlight(s: &mut Session, p: &Value) -> Result<Value> {
    let name = defined_variable(s, p, "variable.highlight")?;
    let st = s.doc_mut()?;
    st.variables_highlight = name.clone();
    st.revision += 1;
    Ok(json!({"variable": name}))
}

/// The column the Variables panel sorts its list by (`variable.sort`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum VariableSortKey {
    /// The order the variables were defined in.
    #[default]
    Defined,
    /// The Variables column: the variable's name.
    Name,
    /// The Objects column: the name of the object the variable is bound to.
    Object,
    /// The type column: text, image, graph, visibility, then variables of unknown kind.
    Type,
}

impl VariableSortKey {
    /// The values `variable.sort` takes for `by`, in the order of [`Self::id`].
    const IDS: [&'static str; 4] = ["name", "object", "type", "none"];

    /// The value `variable.sort` takes for `by` and `variable.list` reports.
    pub fn id(self) -> &'static str {
        match self {
            Self::Name => "name",
            Self::Object => "object",
            Self::Type => "type",
            Self::Defined => "none",
        }
    }

    fn parse(s: &str) -> Option<Self> {
        match s {
            "name" => Some(Self::Name),
            "object" => Some(Self::Object),
            "type" => Some(Self::Type),
            "none" => Some(Self::Defined),
            _ => None,
        }
    }
}

/// How the Variables panel orders its list: a column, and whether the order is reversed. Panel
/// state, not saved and not an undo step.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VariableSort {
    pub by: VariableSortKey,
    pub descending: bool,
}

/// The place of a variable's kind in the order the type column sorts by.
fn kind_rank(kind: VariableKind) -> u8 {
    match kind {
        VariableKind::Text => 0,
        VariableKind::Image => 1,
        VariableKind::Graph => 2,
        VariableKind::Visibility => 3,
        VariableKind::Unknown => 4,
    }
}

/// The Variables panel's rows in its sort order, as indices into the document's variables.
/// Names compare without regard to case. Sorted by object, a variable bound to nothing comes
/// first and one bound to several objects comes after those bound to one; `xml_id` names objects
/// by their XML ids, as the panel does with Identify Objects By set to XML ID. Ties go by name.
pub fn variable_order(st: &crate::DocState, xml_id: bool) -> Vec<usize> {
    let vars = &st.doc.variables.variables;
    let sort = st.variables_sort;
    let mut order: Vec<usize> = (0..vars.len()).collect();
    if sort.by != VariableSortKey::Defined {
        let objects = if sort.by == VariableSortKey::Object { st.doc.variables.objects_by_name() } else { BTreeMap::new() };
        order.sort_by_cached_key(|&i| {
            let v = &vars[i];
            let (rank, label) = match sort.by {
                VariableSortKey::Object => match objects.get(v.name.as_str()).map(Vec::as_slice).unwrap_or_default() {
                    [] => (0, String::new()),
                    [one] => (1, st.doc.node(*one).map(|n| n.identify_label(xml_id)).unwrap_or_default()),
                    _ => (2, String::new()),
                },
                VariableSortKey::Type => (kind_rank(v.kind), String::new()),
                VariableSortKey::Name | VariableSortKey::Defined => (0, String::new()),
            };
            (rank, label.to_lowercase(), label, v.name.to_lowercase(), v.name.clone())
        });
    }
    if sort.descending {
        order.reverse();
    }
    order
}

/// Sort the Variables panel's list. Panel state, like `variable.highlight`: not saved and not an
/// undo step. Setting the order the panel already has changes nothing.
fn sort(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.sort";
    let key = "by";
    let by = match p.get(key) {
        None => return Err(bad(C, format!("missing `{key}`"))),
        Some(v) => v
            .as_str()
            .and_then(VariableSortKey::parse)
            .ok_or_else(|| bad(C, format!("`{key}` must be one of {}", VariableSortKey::IDS.join(", "))))?,
    };
    // A `descending` that is given must be true or false: null is refused, not read as omitted.
    let key = "descending";
    let descending = match p.get(key) {
        None => false,
        Some(v) => v.as_bool().ok_or_else(|| bad(C, format!("`{key}` must be true or false")))?,
    };
    let sort = VariableSort { by, descending };
    let st = s.doc_mut()?;
    if st.variables_sort != sort {
        st.variables_sort = sort;
        st.revision += 1;
    }
    Ok(json!({"by": by.id(), "descending": descending}))
}

fn dataset_new(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "dataset.new";
    let name = var_name(p, C)?;
    let st = s.doc()?;
    // A dataset and a variable are separate namespaces, so a dataset may share a variable's
    // name; it is its own row of values either way.
    let values = values_param(&st.doc.variables, p, C)?;
    if st.doc.variables.dataset(&name).is_some() {
        return Err(bad(C, format!("dataset `{name}` already exists")));
    }
    s.edit("New Data Set", |d, _| {
        d.variables.datasets.push(DataSet { name: name.clone(), values: values.clone() });
        Ok(())
    })?;
    Ok(json!({"name": name}))
}

/// Replace a dataset's values. A variable left out of `values` loses its value in this row,
/// so the dataset ends up holding exactly what the call asked for. With `newName` the row is
/// also renamed, in the same undo step, as `dataset.rename` would rename it.
fn dataset_set(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "dataset.set";
    let name = var_name(p, C)?;
    let to = match p.get("newName") {
        None | Some(Value::Null) => name.clone(),
        Some(v) => named(v.as_str(), "newName", C)?,
    };
    let st = s.doc()?;
    if st.doc.variables.dataset(&name).is_none() {
        return Err(bad(C, format!("no dataset named `{name}`")));
    }
    if to != name && st.doc.variables.dataset(&to).is_some() {
        return Err(bad(C, format!("dataset `{to}` already exists")));
    }
    let values = values_param(&st.doc.variables, p, C)?;
    let (set, removed) = edit_variables(s, "Edit Data Set", |v| {
        let ds = v.datasets.iter_mut().find(|x| x.name == name).ok_or_else(|| bad(C, format!("no dataset named `{name}`")))?;
        let removed: Vec<String> = ds.values.keys().filter(|k| !values.contains_key(*k)).cloned().collect();
        ds.values = values.clone();
        ds.name = to.clone();
        if v.active_dataset.as_deref() == Some(name.as_str()) {
            v.active_dataset = Some(to.clone());
        }
        Ok((values.len(), removed))
    })?;
    Ok(json!({"name": to, "values": set, "removed": removed}))
}

fn dataset_rename(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "dataset.rename";
    let from = var_name(p, C)?;
    let to = named(p.get("newName").and_then(Value::as_str), "newName", C)?;
    let st = s.doc()?;
    if st.doc.variables.dataset(&from).is_none() {
        return Err(bad(C, format!("no dataset named `{from}`")));
    }
    if st.doc.variables.dataset(&to).is_some() {
        return Err(bad(C, format!("dataset `{to}` already exists")));
    }
    s.edit("Rename Data Set", |d, _| {
        let ds = d.variables.datasets.iter_mut().find(|d| d.name == from).ok_or_else(|| bad(C, format!("no dataset named `{from}`")))?;
        ds.name = to.clone();
        if d.variables.active_dataset.as_deref() == Some(from.as_str()) {
            d.variables.active_dataset = Some(to.clone());
        }
        Ok(())
    })?;
    Ok(json!({"from": from, "name": to}))
}

/// Capture Data Set: record what the bound objects hold right now as a new row. This, rather
/// than typing values, is how rows are made — change the art, then capture it.
fn dataset_capture(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "dataset.capture";
    let st = s.doc()?;
    let values = st.doc.captured_values();
    if values.is_empty() {
        if anything_bound(&st.doc) {
            return Err(bad(C, "no bound object reports a value (locked objects and embedded images report none)"));
        }
        return Err(bad(C, "bind something to a variable first"));
    }
    let name = match optional_name(p, "name", C)? {
        Some(n) => n,
        // "Data Set 1", the first free number, as the reference panel's rows are named.
        None => (1..).map(|i| format!("Data Set {i}")).find(|n| st.doc.variables.dataset(n).is_none()).unwrap_or_default(),
    };
    if s.doc()?.doc.variables.dataset(&name).is_some() {
        return Err(bad(C, format!("dataset `{name}` already exists")));
    }
    s.edit("Capture Data Set", |d, _| {
        d.variables.datasets.push(DataSet { name: name.clone(), values: values.clone() });
        d.variables.active_dataset = Some(name.clone());
        Ok(())
    })?;
    Ok(json!({"name": name, "values": values.len()}))
}

/// Update Data Set: write what the bound objects hold now into the row that is active, for each
/// variable the row holds. A variable whose objects report no value (gone, or, for a variable
/// other than a visibility variable, locked or inside a locked layer or group, or, for any
/// variable, on a locked artboard) keeps the row's value. With `all`, every other variable the
/// objects report a value for is added to the row. Without an active row there is nothing to
/// update, so say so rather than picking one. `name` updates that row instead, and leaves the
/// active row as it is. With every bound object locked, no value is written; an update that
/// writes no value adds no undo step.
fn dataset_update(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "dataset.update";
    let all = recorded_switch_or(p, "all", false, C)?;
    let given = match p.get("name") {
        None => None,
        Some(v) => Some(named(v.as_str(), "name", C)?),
    };
    let st = s.doc()?;
    let Some(name) = given.or_else(|| st.doc.variables.active_dataset.clone()) else {
        return Err(bad(C, "no active data set"));
    };
    if !anything_bound(&st.doc) {
        return Err(bad(C, "bind something to a variable first"));
    }
    let ds = st.doc.variables.dataset(&name).ok_or_else(|| bad(C, format!("no dataset named `{name}`")))?;
    let writes: BTreeMap<String, DataValue> = st.doc.captured_values().into_iter().filter(|(var, _)| all || ds.values.contains_key(var)).collect();
    let left: Vec<String> = st.doc.variables.variables.iter().filter(|v| !writes.contains_key(&v.name)).map(|v| v.name.clone()).collect();
    let written = writes.len();
    edit_variables(s, "Update Data Set", |vars| {
        let ds = vars.datasets.iter_mut().find(|d| d.name == name).ok_or_else(|| bad(C, format!("no dataset named `{name}`")))?;
        ds.values.extend(writes);
        Ok(())
    })?;
    Ok(json!({"name": name, "values": written, "left": left}))
}

/// Whether any object in the document is bound to a variable. A locked one counts: it is
/// bound, though it reports no value.
fn anything_bound(doc: &Document) -> bool {
    doc.variables.bindings.iter().any(|(id, names)| !names.is_empty() && doc.node(*id).is_some())
}

fn dataset_delete(s: &mut Session, p: &Value) -> Result<Value> {
    // Without `names`, the active dataset: what the panel's Delete Data Set deletes.
    let active = s.doc()?.doc.variables.active_dataset.clone();
    let names = names_param(p, "dataset.delete", active, "no active data set")?;
    let n = edit_variables(s, "Delete Data Sets", |v| {
        let before = v.datasets.len();
        v.datasets.retain(|d| !names.contains(&d.name));
        // The active dataset's own name is the one that goes, not a variable's.
        if v.active_dataset.as_ref().is_some_and(|a| names.contains(a)) {
            v.active_dataset = None;
        }
        Ok(before - v.datasets.len())
    })?;
    Ok(json!({"deleted": n}))
}

fn dataset_list(s: &mut Session, _p: &Value) -> Result<Value> {
    let st = s.doc()?;
    let current = st.doc.captured_values();
    let datasets: Vec<Value> = st
        .doc
        .variables
        .datasets
        .iter()
        // `matches` says whether the art still holds what the row says, which is what the
        // panel shows in italics.
        .map(|d| json!({"name": d.name, "values": d.values, "matches": d.matches(&current)}))
        .collect();
    Ok(json!({"datasets": datasets, "active": st.doc.variables.active_dataset}))
}

fn apply_dataset(s: &mut Session, name: &str) -> Result<Value> {
    const C: &str = "dataset.select";
    let doc_path = s.doc()?.path.clone();
    let (applied, skipped, mut typed, bound, notes) = edit_if_changed(s, "Apply Data Set", |d, sel| {
        let ds = d.variables.dataset(name).cloned().ok_or_else(|| bad(C, format!("no dataset named `{name}`")))?;
        // One object may be driven by several variables; walk them in definition order, so two
        // text variables on the same object land the later one's value and both are counted.
        let mut pairs: Vec<(NodeId, String)> = Vec::new();
        for v in &d.variables.variables {
            pairs.extend(d.variables.objects_of(&v.name).into_iter().map(|id| (id, v.name.clone())));
        }
        // Which bound objects the row may rewrite, measured once before any of them changes, so
        // text that grows onto a locked artboard part way through is still rewritten. Each id is
        // keyed by whether a text value is meant for it, which checks every frame of its story,
        // and by whether a visibility value is, which ignores locks.
        let targets: BTreeSet<(NodeId, bool, bool)> = {
            let locks = d.locked_artboards();
            let mut out = BTreeSet::new();
            for (id, var) in &pairs {
                let kind = d.variables.variable(var).map_or(VariableKind::Unknown, |v| v.kind);
                let text = kind == VariableKind::Text;
                if if text { d.story_target_with(&locks, *id) } else { d.dataset_target_with(&locks, *id, kind) } {
                    out.insert((*id, text, kind == VariableKind::Visibility));
                }
            }
            out
        };
        // Whether an object is bound to a variable that this row has a value for (the reply's `warning`).
        let bound = pairs.iter().any(|(_, var)| ds.values.contains_key(var));
        let mut applied = 0usize;
        let mut skipped = 0usize;
        // Collects the type objects whose text the row rewrote, for the reply's `overflow`.
        let mut typed = Vec::new();
        // What the row's image files warn of, each file once, for the reply's `warnings`.
        let mut notes = links::ProfileNotes::default();
        let mut refused = links::ProfileNotes::default();
        let images = d.variables.variables.iter().any(|v| v.kind == VariableKind::Image).then(|| links::shown_files(d));
        for (id, var) in pairs {
            // A binding whose variable is gone, whose value this row doesn't carry, or whose
            // value doesn't fit the variable's kind, is left alone and counted, never
            // silently reinterpreted.
            let (kind, value) = match (d.variables.variable(&var).map(|v| v.kind), ds.values.get(&var)) {
                (Some(kind), Some(value)) if value.fits(kind) => (kind, value.clone()),
                _ => {
                    skipped += 1;
                    continue;
                }
            };
            // Art that is gone, art on a locked artboard, and art that is locked or in a locked
            // layer or group, is skipped and counted, like the rest, except that a visibility value
            // shows and hides locked art off a locked artboard. Hidden art is rewritten, in a hidden layer or group too,
            // and stays hidden unless a visibility value shows it. A text value rewrites the whole
            // story of threaded text, so it skips when any frame of it is locked or on a locked
            // artboard.
            if !targets.contains(&(id, kind == VariableKind::Text, kind == VariableKind::Visibility)) {
                skipped += 1;
                continue;
            }
            let done = match (kind, &value) {
                // The Type tool's own whole-range replace, so a dataset's text is styled and
                // laid out exactly as typing it would be. A frame of threaded text has its whole
                // story replaced, the value capture reads from it; the story's last frame is the
                // one that overflows.
                (VariableKind::Text, DataValue::Text(text)) => set_story_text(d, id, text).is_ok_and(|last| {
                    typed.push(last);
                    true
                }),
                (VariableKind::Visibility, DataValue::Visible(show)) => d.node_mut(id).is_some_and(|n| {
                    n.visible = *show;
                    true
                }),
                // Swap the linked file; keep the object's bounds. A missing path skips.
                (VariableKind::Image, DataValue::Image(path)) => {
                    match links::set_image_from_path(d, id, path, doc_path.as_deref(), &mut notes, &mut refused) {
                        Err(EngineError::Cancelled) => return Err(EngineError::Cancelled),
                        set => set.is_ok(),
                    }
                }
                (VariableKind::Graph, DataValue::Graph(csv)) => super::graph::apply_csv(d, id, csv).is_ok(),
                _ => false,
            };
            if done {
                applied += 1;
            } else {
                skipped += 1;
            }
        }
        if let Some(before) = images {
            links::note_dataset_given(d, before);
        }
        let refused = refused.warnings();
        // When distortion prevents the row from applying anything, keep the active row and undo history.
        if applied > 0 || refused.is_empty() {
            d.variables.active_dataset = Some(name.to_string());
        }
        // Every selected object left hidden or locked, such as one the row hid, is deselected.
        sel.deselect_uneditable(d);
        let mut warnings = notes.warnings();
        warnings.extend(refused);
        Ok((applied, skipped, typed, bound, warnings))
    })?;
    // Two text variables on one object rewrite it twice; it is named once.
    typed.sort_unstable();
    typed.dedup();
    let mut out = super::typecmd::with_overflow(s, &typed, json!({"name": name, "applied": applied, "skipped": skipped}));
    // A row with no value for any bound variable applies nothing. The reply then carries a
    // `warning`, which the app shows in its status bar.
    if !bound {
        out["warning"] = json!(format!("nothing in data set {name} was applied: no object is bound to a variable it has a value for"));
    }
    if !notes.is_empty() {
        out["warnings"] = json!(notes);
    }
    Ok(out)
}

fn dataset_select(s: &mut Session, p: &Value) -> Result<Value> {
    apply_dataset(s, &var_name(p, "dataset.select")?)
}

fn dataset_step(s: &mut Session, cmd: &str, forward: bool) -> Result<Value> {
    let st = s.doc()?;
    let n = st.doc.variables.datasets.len();
    if n == 0 {
        return Err(bad(cmd, "no datasets"));
    }
    let at = st.doc.variables.active_dataset.as_deref().and_then(|a| st.doc.variables.datasets.iter().position(|d| d.name == a));
    let next = match (at, forward) {
        (Some(i), true) => (i + 1) % n,
        (Some(i), false) => (i + n - 1) % n,
        (None, true) => 0,
        (None, false) => n - 1,
    };
    let name = st.doc.variables.datasets.get(next).map(|d| d.name.clone()).ok_or_else(|| bad(cmd, "no datasets"))?;
    apply_dataset(s, &name)
}

/// The Variables panel's Import…: a data source file read by its extension, a CSV, TSV or TXT
/// file as `dataset.import` reads it and an XML file as `variable.loadLibrary` reads it. The
/// result is that command's, with `format` set to `csv` or `xml`.
fn variable_import(s: &mut Session, p: &Value) -> Result<Value> {
    const C: &str = "variable.import";
    let (name, input) = if let Some(path) = str_param(p, "path") {
        (path, json!({"path": path}))
    } else {
        let name = str_param(p, "name").ok_or_else(|| bad(C, "missing `path` or `name` with `dataBase64`"))?;
        let bytes = str_param(p, "dataBase64").ok_or_else(|| bad(C, "missing `dataBase64`"))?;
        (name, json!({"dataBase64": bytes}))
    };
    let ext = std::path::Path::new(name).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase);
    let (format, mut out) = match ext.as_deref() {
        Some("csv" | "tsv" | "txt") => ("csv", dataset_import(s, &input)?),
        Some("xml") => ("xml", load_library(s, &input)?),
        _ => return Err(bad(C, "Import reads a data source file ending in .csv, .tsv, .txt or .xml")),
    };
    out["format"] = json!(format);
    Ok(out)
}

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(
            "variable.define",
            "New Variable…",
            ["Window", "Variables"],
            None,
            "{name, kind: text|visibility|image|graph} define a variable (graph: CSV data on a graph root); refused while the variables are locked",
            variables_unlocked,
            define
        ),
        cmd!(
            "variable.delete",
            "Delete Variable",
            ["Window", "Variables"],
            None,
            "{names?} delete variables with their bindings and values (default: the highlighted one); refused while the variables are locked",
            variables_unlocked,
            delete
        ),
        cmd!(
            "variable.rename",
            "Rename Variable",
            ["Window", "Variables"],
            None,
            "{name, newName?, kind?: text|visibility|image|graph} Variable Options: rename a variable, with its bindings and its values in every dataset, change its kind, or both, in one undo step (none when the name and the kind are the ones it has). A kind change unbinds every object that can't hold the new kind (a text variable keeps type that has no other text variable, an image variable keeps image objects, a graph variable keeps graph roots, a visibility variable keeps every object) and drops the variable's values in every dataset; locked and hidden objects keep their binding when they can hold it. Needs `newName` or `kind`, and a null or empty one is refused; refused while the variables are locked → {from, name, kind, unbound: [id…], droppedValues}",
            variables_unlocked,
            rename
        ),
        cmd!(
            query "variable.list",
            "List Variables",
            [],
            None,
            "{} → variables with kinds and binding counts in the Variables panel's order, whether they are locked, and the panel's sort (as variable.sort sets it) → {variables, locked, sort: {by, descending}}",
            has_doc,
            list
        ),
        cmd!(
            "variable.makeTextDynamic",
            "Make Text Dynamic",
            ["Window", "Variables"],
            None,
            "{} define a text variable over the selection, named after it and bound to it; refused while the variables are locked",
            selection_and_unlocked,
            |s, _| make_dynamic(s, VariableKind::Text, "Text")
        ),
        cmd!(
            "variable.makeVisibilityDynamic",
            "Make Visibility Dynamic",
            ["Window", "Variables"],
            None,
            "{} define a visibility variable over the selection, named after it and bound to it; refused while the variables are locked",
            selection_and_unlocked,
            |s, _| make_dynamic(s, VariableKind::Visibility, "Visibility")
        ),
        cmd!(
            "variable.makeImageDynamic",
            "Make Image Dynamic",
            ["Window", "Variables"],
            None,
            "{} define an image variable over the selection, named after it and bound to it; refused while the variables are locked",
            selection_and_unlocked,
            |s, _| make_dynamic(s, VariableKind::Image, "Image")
        ),
        cmd!(
            "variable.makeGraphDynamic",
            "Make Graph Dynamic",
            ["Window", "Variables"],
            None,
            "{} define a graph variable over the selected graph root(s), named after it and bound to it; each dataset row supplies CSV as graph.setData; refused while the variables are locked",
            selection_and_unlocked,
            |s, _| make_dynamic(s, VariableKind::Graph, "Graph")
        ),
        cmd!(
            "variable.bind",
            "Bind Variable",
            ["Window", "Variables"],
            None,
            "{variable, ids?} bind objects (default: the selection) to a variable; text needs type, image needs an image object or a placed document, graph needs a graph root, art on a locked artboard is refused, and so are locked art and art in a locked layer or group except by a visibility variable. A type object holds one text variable: binding it to another text variable is refused, and the error names the one it has. Variables of other kinds can share an object, and binding an object to a variable it already has changes nothing → {bound, already}",
            has_doc,
            bind
        ),
        cmd!(
            "variable.unbind",
            "Unbind Variable",
            ["Window", "Variables"],
            None,
            "{ids?, variable?} drop bindings (default: the selection): `variable` drops that one, else every variable the object has",
            has_doc,
            unbind
        ),
        cmd!(
            "variable.setBinding",
            "Bind Variable",
            [],
            None,
            "{id, slot: visibility|content, variable?} bind the object `id`'s visibility or content to one variable, or with `variable` left out or null to none, in one undo step (none when the bindings stay as they were): the object's other variables of that slot's kind are unbound. The content of type takes a text variable, of a linked image or a placed document an image variable and of a graph root a graph variable; other objects have no content slot, and an embedded image can't be bound to an image variable. A variable of another kind is refused, and so is art variable.bind refuses → {id, slot, variable, unbound: [name…]}",
            has_doc,
            set_binding
        ),
        cmd!(
            "variable.lock",
            "Lock Variables",
            ["Window", "Variables"],
            None,
            "{locked?: bool} lock or unlock the variables (default: toggle); saved with the document; a change is one undo step. While locked, variable.define, variable.delete, variable.rename, variable.make…Dynamic and a variable.loadLibrary that would delete or define a variable are refused; binding, unbinding and the dataset commands still run, except a dataset.import whose header would define a variable → {locked}",
            has_doc,
            lock
        ),
        cmd!(
            "variable.highlight",
            "Highlight Variable",
            [],
            None,
            "{variable?} highlight one Variables panel row (a click); what the panel's Delete, Options… and Select Bound Object act on. An empty or missing `variable` clears it. Not an undo step → {variable}",
            has_doc,
            highlight
        ),
        cmd!(
            "variable.sort",
            "Sort Variables",
            [],
            None,
            "{by: name|object|type|none, descending?: bool} sort the Variables panel's list (a click on a column header) by variable name, by the name of the bound object, or by type (text, image, graph, visibility, then unknown); `none` is the order the variables were defined in, and `descending` reverses the order. Names compare without regard to case; by object, unbound variables come first and variables bound to several objects last, and ties go by name. Panel state: not saved and not an undo step; variable.list reports it → {by, descending}",
            has_doc,
            sort
        ),
        cmd!("dataset.new", "New Data Set…", ["Window", "Variables"], None, "{name, values?: {variable: value}} add a dataset", has_doc, dataset_new),
        cmd!(
            "dataset.set",
            "Edit Data Set…",
            ["Window", "Variables"],
            None,
            "{name, newName?, values?: {variable: value}} replace a dataset's values; a variable left out loses its value in this row. `newName` also renames the dataset in the same undo step, refused when another dataset has that name → {name, values, removed}",
            has_doc,
            dataset_set
        ),
        cmd!("dataset.rename", "Rename Data Set", ["Window", "Variables"], None, "{name, newName} rename a dataset", has_doc, dataset_rename),
        cmd!(
            "dataset.capture",
            "Capture Data Set",
            ["Window", "Variables"],
            None,
            "{name?} record what the bound objects hold right now as a new dataset (Data Set 1…), and make it the active one; a frame of threaded text holds its whole story, every frame's text in thread order",
            has_doc,
            dataset_capture
        ),
        cmd!(
            "dataset.update",
            "Update Data Set",
            ["Window", "Variables"],
            None,
            "{all?: bool, name?} write what the bound objects hold now into the active dataset (with `name`, into that dataset, leaving the active one as it is), for each variable the dataset holds; a variable whose objects report no value (gone, on a locked artboard, or, for a variable other than a visibility variable, locked or inside a locked layer or group) keeps the dataset's value. `all: true` also adds every other variable the objects report a value for; `left` names the variables it didn't write → {values, left}",
            has_doc,
            dataset_update
        ),
        cmd!(
            "dataset.delete",
            "Delete Data Set",
            ["Window", "Variables"],
            None,
            "{names?} delete datasets (default: the active one)",
            has_doc,
            dataset_delete
        ),
        cmd!(
            query "dataset.list",
            "List Data Sets",
            [],
            None,
            "{} → datasets with their values, the active one, and which rows the art still matches",
            has_doc,
            dataset_list
        ),
        cmd!(
            "dataset.select",
            "Select Data Set",
            ["Window", "Variables"],
            None,
            "{name} apply a dataset in one undo step (none when it leaves the document as it was), deselecting every selected object left hidden or locked (the key object too); a text value bound to a frame of threaded text replaces the whole story → {applied, skipped, overflow?: [id…] (area type and type on a path whose text it rewrote and that no longer fits, the story's last frame for threaded text; left out when all fits), warning? (when no object is bound to a variable that the dataset has a value for, so nothing was applied), warnings?: [text…] (when an image file embeds a CMYK profile that can't be used)}",
            has_doc,
            dataset_select
        ),
        cmd!("dataset.next", "Next Data Set", ["Window", "Variables"], None, "{} apply the next dataset, wrapping", has_doc, |s, _| dataset_step(
            s,
            "dataset.next",
            true
        )),
        cmd!("dataset.prev", "Previous Data Set", ["Window", "Variables"], None, "{} apply the previous dataset, wrapping", has_doc, |s, _| {
            dataset_step(s, "dataset.prev", false)
        }),
        cmd!(
            "dataset.import",
            "Import Data Sets…",
            ["Window", "Variables"],
            None,
            "{path? | data? | dataBase64? | csv?, base?: folder} replace every dataset with the rows of a CSV, in UTF-16 (with a byte-order mark, or without one when at least half of its two-byte units hold a NUL byte and only one byte order reads a line break; any other file with NUL bytes is refused), UTF-8 or else Windows-1252 (header: one variable name per column, whatever its case; one row per dataset, named Data Set 1, 2… in file order). The cells are separated as a first line `sep=;` says (a tab or an ASCII punctuation character other than a straight quote after `sep=`; the line is not a row); else by tabs when the header has a tab and no comma outside quotes, by semicolons when the header has a semicolon and no comma or tab outside quotes and one of the ten rows after it has a semicolon too, or there are no rows, and else by commas. A file whose lines each read as one comma-separated cell without a straight quote inside an unquoted one, the first naming an existing variable under the usual prefix rules, takes precedence over the semicolon guess and over a line such as `sep=;`, but not over `sep=` and a tab. A quote that never closes is an error. A decimal comma in a semicolon-separated file stays in its cell. The document's variables and their bindings stay. A header that names no variable defines one, unbound: `#Name` defines a visibility variable, `@Name` defines an image variable, `%Name` defines a graph variable, and a header without a prefix defines a text variable. A `%Name` column's cells are paths of graph data files, each read as Graph Data's Import Data reads one (at most 1 MB; separated as a first line `sep=;` says, else by semicolons when the first nonblank line and one of the next ten rows have semicolons outside quotes, or there are no data rows after such a first line, provided the first line has no comma outside quotes and no line has a tab outside quotes in the semicolon reading; a line of only semicolons counts as a header for unnamed series, and a value with a decimal comma is read with a decimal point. Otherwise, by tabs when a tab is outside quoted cells in both the tab and comma readings, else by commas; UTF-16 by dataset.import's rule, else UTF-8, with bytes that aren't UTF-8 read as replacement characters; the first row holds the series labels and the first column the category labels) and kept as the data set's graph value, which applies as graph.setData applies it. The files are read at import. A relative path is taken from `base`, else from the folder of the CSV file at `path`; with neither, it is refused (an `@Name` column's relative paths are kept as they are and taken from the document's folder when a data set is selected). A path on another computer, or on a network share other than the one `base` or the CSV is on, a device and a URL other than a `file:` URL without a host are refused, as image variables' paths are, before anything is read. A file that is missing, can't be read or is larger than 1 MB, a file that gives a graph value longer than 256 KB, and `%` columns whose files and graph values hold more than 256 MB in all (each file counted once, each cell's value every time) refuse the import, naming the line and the column. A prefixed header whose name is a variable of another kind is refused, and so are two headers that name one variable and a header that would define a variable while the variables are locked. An import that leaves the variables and data sets as they were adds no undo step → {imported, names, separator (the character between the cells), defined, deletedDataSets}",
            has_doc,
            dataset_import
        ),
        cmd!(
            "variable.import",
            "Import…",
            ["Window", "Variables"],
            None,
            "{path | name | dataBase64 (a file's path, or its name with its bytes)} import a data source chosen by its extension (any case): a .csv, .tsv or .txt file is read as dataset.import reads it, and an .xml file as variable.loadLibrary reads it, with their refusals and undo steps; any other extension, or none, is refused before the file is read → the result of that command with `format`: `csv` or `xml`",
            has_doc,
            variable_import
        ),
        cmd!(
            query "dataset.export",
            "Export Data Sets…",
            ["Window", "Variables"],
            None,
            "{path?} write every dataset as CSV (header: one column per variable and no dataset names: `#Name` for a visibility variable, `@Name` for an image variable, and the name alone for a text or graph variable, as dataset.import reads them). Refused when the document has more than 1000 data sets or 256 variables, the most dataset.import reads, or when a variable's header is another variable's name (a visibility variable `Show` next to a text variable `#Show`) → {path, datasets, warning?}; without path → {csv, datasets, warning?}. `warning` names the variables whose header or values make a document without them refuse the file (a % header, a # header whose values aren't true or false); otherwise it names the variables such a document doesn't read back with their kind (text variables whose names start with # or @, graph variables)",
            has_doc,
            dataset_export
        ),
        cmd!(
            "variable.loadLibrary",
            "Load Variable Library…",
            ["Window", "Variables"],
            None,
            "{path? | xml? | dataBase64?} replace the document's variables and data sets with a variable library's (XML: `variableSets` › `variableSet` › `variables` of `variable` elements with `varName` and `trait`, and `sampleDataSets` of `sampleDataSet` elements with `dataSetName`) in one undo step (none when the document already holds what the library gives). Every data set is deleted, and every variable of the document is deleted with its bindings and values except a variable the library also declares with the same kind, which keeps its bindings; then the library's other variables are defined, unbound, with the kind of their `trait`: `textcontent` text, `visibility` visibility, `fileref` image, `graphdata` graph, and any other or none unknown (no values). Each data set takes a variable's value from the element named after it: a text value from its `p` elements, one paragraph each; a visibility value from `true` or `false`; an image value from a file's absolute path or a `file:` URL (the file isn't read); a graph value from a `data` element (`propertyRow` series names, `values` › `row` with a first `value` key=\"name\" category), read as the CSV graph.setData takes. A value that doesn't fit its kind is refused. Refused while the variables are locked when it would delete or define a variable → {variables, deleted, deletedDataSets, names}",
            has_doc,
            load_library
        ),
        cmd!(
            query "variable.saveLibrary",
            "Save Variable Library…",
            ["Window", "Variables"],
            None,
            "{path?} write the document's variables and every data set as a variable library, the XML that variable.loadLibrary reads: a `variable` element with `varName` per variable, with the `trait` of its kind (`textcontent`, `visibility`, `fileref` for image, `graphdata` for graph; none for an unknown kind), and a `sampleDataSet` element with `dataSetName` per data set, holding an element named after each variable it has a value for: one `p` element per line of a text value, `true` or `false`, an image's path (a `file:///` URL for a path from a Unix root), or graph data as a `data` element. Refused without a variable, for a variable whose name isn't an XML name (letters, digits, `-`, `_` and `.`, starting with a letter or `_`; not asked of an unknown kind), for a name or value that holds a control character, for a name with white space at either end, for a name longer than 255 characters or used twice, for an image value that isn't a file's absolute path, and past variable.loadLibrary's caps (256 variables, 1,000 data sets, 8 MiB). Without path → {xml, variables, datasets}; with it → {path, variables, datasets}",
            has_doc,
            save_library
        ),
    ]
}
