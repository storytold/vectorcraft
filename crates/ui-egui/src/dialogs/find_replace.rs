//! Edit › Find and Replace…: the framework's Find and Replace dialog on the dialog host, with the
//! Find what and Replace with fields, Match Case, Find Whole Word, Search Backwards, Check Hidden
//! Layers and Check Locked Layers, and the Find Next, Replace, Replace & Find, Replace All and Close
//! buttons, as "Find and replace text" in the public
//! [reference](https://helpx.adobe.com/pdf/illustrator_reference.pdf) describes them. The dialog
//! stays open: Find Next goes to the next match (`edit.findNext`), Replace changes that match
//! (`edit.replaceMatch`), Replace & Find changes it and goes to the next, and Replace All changes
//! every match (`edit.findReplace`). Each Replace is one undo step, and so is Replace All.
//!
//! These rules are VectorCraft's own. A match is shown under the fields in its line of text with its
//! place among the matches, and its type object is selected, unless it is on a hidden or locked
//! layer. Replace and Replace & Find wait for a match that Find Next reached with the Find text and
//! the options as they are now. Edit › Find Next goes on from the last search while the dialog is
//! closed, and opens the dialog when there has been none.
//!
//! The walk lives in `UiState::last_find`: the Find text and the switches of the last request, its
//! `replace` text and `backwards`, the place it reached in `from` (`{id, start, end}`), the drawing's
//! UID and Revert counter in `doc`, and the match in `found` (`{index, count}`). Changing the
//! loaded drawing, Find text, or switches restarts the search. [`pump`] runs the requests each frame.
//! Automation presses the buttons through the dialog's `action` field and `ui.dialog.confirm`
//! ([`dialog_method`]).

use craft::text::find::FindOptions;
use craft::text::ui::find::{FindCheck, FindReplaceDialog, FindRequest, FindTab, ReplaceButtons};
use craft::ui::dialog::StackDialog;
use serde_json::{Map, Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::VectorcraftApp;

/// The command of its menu item, which Replace All runs.
pub const COMMAND: &str = "edit.findReplace";

/// The command Find runs, and Edit › Find Next.
pub const NEXT: &str = "edit.findNext";

/// The command Replace runs.
const REPLACE: &str = "edit.replaceMatch";

/// The switches that decide what a match is and which type is searched.
const SWITCHES: [&str; 4] = ["matchCase", "wholeWord", "hiddenLayers", "lockedLayers"];

/// The fields that [`open`] takes, as a params description.
pub(crate) const FIELDS: &str =
    "{find?: string, replace?: string, backwards?: bool, matchCase?: bool, wholeWord?: bool, hiddenLayers?: bool, lockedLayers?: bool}";

/// The characters of a match's line shown on either side of it.
const CONTEXT: usize = 24;

/// What the dialog asks for in one frame: the query (the Find text and the [`SWITCHES`]), the
/// Replace with text and the search direction.
struct Form {
    query: Value,
    replace: String,
    backwards: bool,
}

/// The params of the Edit menu's Find and Replace… item: a `find` of null, which gives the dialog
/// no field, so that it opens on the last search.
pub fn menu_params() -> Value {
    json!({"find": null})
}

/// The active drawing and its loaded generation.
fn active_drawing(app: &VectorcraftApp) -> Option<(u64, u64)> {
    app.session.active().map(|d| (d.uid, d.reverts))
}

fn saved_drawing(last: &Map<String, Value>) -> Option<(u64, u64)> {
    let [uid, reverts] = last.get("doc")?.as_array()?.as_slice() else { return None };
    Some((uid.as_u64()?, reverts.as_u64()?))
}

fn same_drawing(last: &Map<String, Value>, drawing: (u64, u64)) -> bool {
    saved_drawing(last) == Some(drawing)
}

/// The match found belongs to an open dialog: the last search keeps its place, not the match.
fn forget_found(app: &mut VectorcraftApp) {
    if let Some(last) = app.ui.last_find.as_mut().and_then(Value::as_object_mut) {
        last.remove("found");
    }
}

/// Open Find and Replace on the last search when there has been one, with the fields that
/// `params` gives in its place. A null value, such as the menu item's `find` ([`menu_params`]),
/// gives none. A field given a value of another type is an error, and the dialog does not open.
pub fn open(app: &mut VectorcraftApp, params: &Map<String, Value>) -> Result<Value, String> {
    let mut fields = Map::new();
    fields.insert("find".into(), json!(""));
    fields.insert("replace".into(), json!(""));
    for key in SWITCHES.into_iter().chain(["backwards"]) {
        fields.insert(key.into(), json!(false));
    }
    check_types(params, true)?;
    let last = app.ui.last_find.as_ref().and_then(Value::as_object).cloned().unwrap_or_default();
    for (k, v) in last.iter().chain(params) {
        // Only the dialog's own fields, each of its own type.
        if fields.get(k).is_some_and(|f| f.is_string() == v.is_string() && f.is_boolean() == v.is_boolean()) {
            fields.insert(k.clone(), v.clone());
        }
    }
    let text = |key: &str| fields.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let flag = |key: &str| fields.get(key).and_then(Value::as_bool).unwrap_or(false);
    // The framework's dialog is modeless; the document stays editable under it.
    let dialog = FindReplaceDialog::new(text("find"), FindTab::Replace)
        .word(false)
        .replace_with(text("replace"))
        .options(FindOptions { match_case: flag("matchCase"), whole_word: flag("wholeWord"), ..Default::default() })
        .checks(vec![
            FindCheck::new("backwards", tl!("Search Backwards"), flag("backwards")),
            FindCheck::new("hiddenLayers", tl!("Check Hidden Layers"), flag("hiddenLayers")),
            FindCheck::new("lockedLayers", tl!("Check Locked Layers"), flag("lockedLayers")),
        ])
        .replace_buttons(ReplaceButtons::Separate);
    let dialogs = app.dialogs().ok_or("no window")?;
    forget_found(app);
    app.ui.find_action = None;
    dialogs.with(|host| host.open(dialog));
    Ok(Value::Null)
}

/// The first of the dialog's fields in `fields` that holds a value of another type than its own,
/// as an error: `find` and `replace` are strings, and `backwards` and the [`SWITCHES`] are true or
/// false. A null value is no error when `null_gives_none` is true.
fn check_types(fields: &Map<String, Value>, null_gives_none: bool) -> Result<(), String> {
    for (k, v) in fields.iter().filter(|(_, v)| !(null_gives_none && v.is_null())) {
        if matches!(k.as_str(), "find" | "replace") && !v.is_string() {
            return Err(format!("`{k}` must be a string"));
        }
        if (k == "backwards" || SWITCHES.contains(&k.as_str())) && !v.is_boolean() {
            return Err(format!("`{k}` must be true or false"));
        }
    }
    Ok(())
}

/// Edit › Find Next with no text to find: the next match of the last search, from the place it
/// reached, with the options the dialog had. With no search yet, it opens the dialog.
pub fn find_next(app: &mut VectorcraftApp) -> Result<Value, String> {
    let Some(mut last) = app.ui.last_find.clone().filter(|l| l.get("find").and_then(Value::as_str).is_some_and(|f| !f.is_empty())) else {
        return open(app, &Map::new());
    };
    forget_found(app);
    let drawing = active_drawing(app);
    if let Some(o) = last.as_object_mut() {
        let saved = saved_drawing(o);
        o.remove("replace");
        o.remove("found");
        o.remove("doc");
        if saved != drawing || drawing.is_none() {
            let restored = saved.zip(drawing).is_some_and(|((old_uid, _), (uid, _))| old_uid == uid);
            if restored {
                // An explicit start ignores the whole text frame currently selected.
                o.insert("from".into(), Value::Null);
            } else {
                o.remove("from");
            }
        }
    }
    let r = app.run(NEXT, last)?;
    if r["id"].is_null() {
        app.status("No matches found");
        return Ok(r);
    }
    if let Some(l) = app.ui.last_find.as_mut() {
        l["from"] = json!({ "id": r["id"], "start": r["start"], "end": r["end"] });
        l["doc"] = json!(drawing);
    }
    Ok(r)
}

/// The Find text and the switches of [`SWITCHES`]: what a match is, as params, from the dialog's
/// fields or from the last search.
fn query_in(fields: &Map<String, Value>) -> Value {
    let mut q = json!({ "find": fields.get("find").and_then(Value::as_str).unwrap_or_default() });
    for key in SWITCHES {
        q[key] = json!(fields.get(key).and_then(Value::as_bool).unwrap_or(false));
    }
    q
}

/// What the open dialog asks for now.
fn form(d: &FindReplaceDialog) -> Form {
    let fields = d.json_fields().unwrap_or(Value::Null);
    let text = |key: &str| fields.get(key).and_then(Value::as_str).unwrap_or_default().to_string();
    let on = |key: &str| fields.get(key).and_then(Value::as_bool).unwrap_or(false);
    let check = |key: &str| d.checked(key).unwrap_or(false);
    let mut shown = Map::new();
    shown.insert("find".into(), json!(text("find")));
    for key in ["matchCase", "wholeWord"] {
        shown.insert(key.into(), json!(on(key)));
    }
    for key in ["hiddenLayers", "lockedLayers"] {
        shown.insert(key.into(), json!(check(key)));
    }
    Form { query: query_in(&shown), replace: text("replace"), backwards: check("backwards") }
}

/// The place the last search reached, `{id, start, end}`, while its document is the active one and
/// the Find text and the switches are `query`, those it was reached with.
fn place<'a>(app: &VectorcraftApp, last: &'a Value, query: &Value) -> Option<&'a Value> {
    let drawing = active_drawing(app)?;
    let last = last.as_object()?;
    let same = same_drawing(last, drawing) && query_in(last) == *query;
    same.then(|| last.get("from")).flatten().filter(|at| at.is_object())
}

/// The match Replace changes, as `{id, start, end}`: the one Find reached, in the active document,
/// while the Find text and the switches are as they were when it was found.
fn current_match<'a>(app: &VectorcraftApp, last: &'a Value, query: &Value) -> Option<&'a Value> {
    last.get("found")?;
    place(app, last, query)
}

/// The place the last search reached under the form's query, to keep when a request moves none.
fn kept_place(app: &VectorcraftApp, form: &Form) -> Option<Value> {
    app.ui.last_find.as_ref().and_then(|last| place(app, last, &form.query)).cloned()
}

/// Keep what a request searched for, the place it reached and the match it found, for Edit › Find
/// Next and for the next time the dialog opens.
fn remember(app: &mut VectorcraftApp, form: &Form, at: Option<Value>, found: Option<Value>) {
    let mut last = form.query.clone();
    last["replace"] = json!(form.replace);
    last["backwards"] = json!(form.backwards);
    if let Some(at) = at {
        last["from"] = at;
        last["doc"] = json!(active_drawing(app));
    }
    if let Some(found) = found {
        last["found"] = found;
    }
    app.ui.last_find = Some(last);
}

/// The note in the current language.
fn said(note: &str) -> String {
    crate::i18n::message(crate::i18n::current(), note).to_string()
}

/// Find: the next match after the place the search reached, kept as that place and as the match
/// Replace changes → the match line, or "No matches found".
fn find(app: &mut VectorcraftApp, form: &Form) -> Result<String, String> {
    let mut p = form.query.clone();
    p["backwards"] = json!(form.backwards);
    // With no place, the search starts at the first match, not after the selected type object.
    p["from"] = kept_place(app, form).unwrap_or(Value::Null);
    let r = app.run(NEXT, p)?;
    if r["id"].is_null() {
        app.status("No matches found");
        let at = kept_place(app, form);
        remember(app, form, at, None);
        return Ok(said("No matches found"));
    }
    let at = json!({ "id": r["id"], "start": r["start"], "end": r["end"] });
    let found = json!({ "index": r["index"], "count": r["count"] });
    let line = shown_match(app, &at, &found).unwrap_or_default();
    remember(app, form, Some(at), Some(found));
    Ok(line)
}

/// Replace: the match Find reached becomes the Replace with text, and the search goes on from it
/// when `find_next`. With no such match, nothing changes.
fn replace(app: &mut VectorcraftApp, form: &Form, find_next: bool) -> Result<String, String> {
    let Some(at) = app.ui.last_find.as_ref().and_then(|last| current_match(app, last, &form.query)).cloned() else {
        return Ok(String::new());
    };
    let mut p = form.query.clone();
    for key in ["hiddenLayers", "lockedLayers"] {
        if let Some(o) = p.as_object_mut() {
            o.remove(key);
        }
    }
    p["replace"] = json!(form.replace);
    for key in ["id", "start", "end"] {
        p[key] = at[key].clone();
    }
    let r = app.run(REPLACE, p)?;
    remember(app, form, Some(json!({ "id": r["id"], "start": r["start"], "end": r["end"] })), None);
    if find_next { find(app, form) } else { Ok(String::new()) }
}

/// Replace All: every match becomes the Replace with text → how many.
fn replace_all(app: &mut VectorcraftApp, form: &Form) -> Result<String, String> {
    let mut p = form.query.clone();
    p["replace"] = json!(form.replace);
    let r = app.run(COMMAND, p)?;
    // The matches that changed: those that already read as the Replace with text do not count.
    let note = match (r["count"].as_u64().unwrap_or(0), r["replaced"].as_u64().unwrap_or(0)) {
        (0, _) => "No matches found".to_string(),
        (_, n) => format!("Matches replaced: {n}"),
    };
    app.status(note.clone());
    let at = kept_place(app, form);
    remember(app, form, at, None);
    Ok(said(&note))
}

/// The match Find reached as it reads in its text: its place among the matches, then the text
/// before it on its line, the match and the text after it, each at most [`CONTEXT`] characters.
fn shown_match(app: &VectorcraftApp, at: &Value, found: &Value) -> Option<String> {
    let whole = |v: &Value| v.as_u64().and_then(|n| usize::try_from(n).ok());
    let (id, start, end) = (at["id"].as_u64()?, whole(&at["start"])?, whole(&at["end"])?);
    let NodeKind::Text(t) = &app.session.active()?.doc.node(NodeId(id))?.kind else { return None };
    let text = t.plain_text();
    let (before, hit, after) = (text.get(..start)?, text.get(start..end)?, text.get(end..)?);
    let before = before.rsplit(['\n', '\r']).next().unwrap_or_default();
    let after = after.split(['\n', '\r']).next().unwrap_or_default();
    let skip = before.chars().count().saturating_sub(CONTEXT);
    let lead = if skip > 0 { "…" } else { "" };
    let tail = if after.chars().count() > CONTEXT { "…" } else { "" };
    let before: String = before.chars().skip(skip).collect();
    let after: String = after.chars().take(CONTEXT).collect();
    Some(format!("{} / {}   {lead}{before}{hit}{after}{tail}", found["index"], found["count"]))
}

/// Refreshes the match line when a drawing or query change makes its match ineligible or current again.
fn refresh_match(app: &mut VectorcraftApp, query: &Value) -> (bool, Option<String>) {
    let Some(last) = app.ui.last_find.as_ref() else { return (false, None) };
    let Some(found) = last.get("found") else { return (false, None) };
    let at = place(app, last, query);
    let matched = at.is_some();
    if found["visible"].as_bool().unwrap_or(true) == matched {
        return (matched, None);
    }
    let message = at.and_then(|at| shown_match(app, at, found)).unwrap_or_default();
    if let Some(found) = app.ui.last_find.as_mut().and_then(|last| last.get_mut("found")) {
        found["visible"] = json!(matched);
    }
    (matched, Some(message))
}

/// Runs the request the dialog made this frame, then tells the dialog its message and whether a
/// match is current. The match is evaluated in every pump, so a changed Find text or switch
/// disables Replace and Replace & Find at once; a pass that has no request only refreshes it.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    // `app.run` must not run inside the host's lock, so the request is taken first.
    let Some((request, form)) = dialogs.with(|host| host.get_mut::<FindReplaceDialog>().map(|d| (d.take_request(), form(d)))) else { return };
    let message = request.and_then(|request| {
        let ran = match request {
            FindRequest::FindNext { .. } => find(app, &form),
            FindRequest::Replace { find_next, .. } => replace(app, &form, find_next),
            FindRequest::ReplaceAll { .. } => replace_all(app, &form),
            _ => return None,
        };
        // A click presses a button as `ui.dialog.confirm` does: `action` goes back to find.
        app.ui.find_action = None;
        Some(ran.unwrap_or_else(|e| said(&e)))
    });
    report(app, &form, message);
}

/// Tells the open dialog `message`, or the refreshed match line when there is none, and whether a
/// match is current.
fn report(app: &mut VectorcraftApp, form: &Form, message: Option<String>) {
    let (matched, match_message) = refresh_match(app, &form.query);
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        if let Some(d) = host.get_mut::<FindReplaceDialog>() {
            if let Some(message) = message.or(match_message) {
                d.set_message(message);
            }
            d.set_matched(matched);
        }
    });
}

/// The values the `action` field takes: the button `ui.dialog.confirm` presses.
const ACTIONS: [&str; 5] = ["find", "replace", "replaceFind", "replaceAll", "done"];

/// The `action` field a `ui.dialog.set` gives, as `field` and `value` or as an item of `fields`, taken
/// out of `params`: `Ok(None)` when it gives none, an error when it is not one of [`ACTIONS`].
fn take_action(params: &mut Value) -> Result<Option<String>, String> {
    let Some(o) = params.as_object_mut() else { return Ok(None) };
    // The host's setter refuses the same mix.
    if o.contains_key("fields") && (o.contains_key("field") || o.contains_key("value")) {
        return Err("`fields` takes the place of `field` and `value`".into());
    }
    let mut given = None;
    if o.get("field").and_then(Value::as_str) == Some("action") {
        o.remove("field");
        given = Some(o.remove("value").unwrap_or(Value::Null));
    }
    let mut only_action = false;
    if let Some(list) = o.get_mut("fields").and_then(Value::as_array_mut) {
        // The framework's limit counts `action` with the other items.
        let most = craft::automation::dialogs::MAX_DIALOG_FIELDS;
        if list.len() > most {
            return Err(format!("`fields` holds {} items; at most {most}", list.len()));
        }
        let is_action = |item: &Value| item.get("field").and_then(Value::as_str) == Some("action");
        if let Some(last) = list.iter().rev().find(|item| is_action(item)) {
            given = Some(last.get("value").cloned().unwrap_or(Value::Null));
        }
        let before = list.len();
        list.retain(|item| !is_action(item));
        only_action = list.is_empty() && before > 0;
    }
    // A list that held only `action` sets nothing else.
    if only_action {
        o.remove("fields");
    }
    match given {
        None => Ok(None),
        Some(Value::String(a)) if ACTIONS.contains(&a.as_str()) => Ok(Some(a)),
        Some(_) => Err("`action` must be find, replace, replaceFind, replaceAll or done".into()),
    }
}

/// The open dialog as `ui.inspect` lists it, `{id, parent, key, fields}` with its `action`, or null.
fn listed(app: &VectorcraftApp) -> Value {
    let Some(dialogs) = app.dialogs() else { return Value::Null };
    let mut open = dialogs.with(|host| craft::automation::dialogs::inspect(host));
    show_action(app, &mut open);
    let id = dialogs.with(|host| host.get::<FindReplaceDialog>().map(|d| d.id().value().to_string()));
    open.as_array().and_then(|open| open.iter().find(|d| id.as_deref().is_some_and(|id| d["id"] == id)).cloned()).unwrap_or(Value::Null)
}

/// Adds the `action` field to the open Find and Replace dialog in `ui.inspect`'s `dialogs`.
pub(crate) fn show_action(app: &VectorcraftApp, dialogs: &mut Value) {
    let Some(id) = app.dialogs().and_then(|d| d.with(|host| host.get::<FindReplaceDialog>().map(|d| d.id().value().to_string()))) else { return };
    let action = app.ui.find_action.clone().unwrap_or_else(|| "find".into());
    let shown = dialogs.as_array_mut().and_then(|open| open.iter_mut().find(|d| d["id"] == id.as_str()));
    if let Some(fields) = shown.and_then(|d| d.get_mut("fields")).and_then(Value::as_object_mut) {
        fields.insert("action".into(), json!(action));
    }
}

/// `ui.dialog.set` and `ui.dialog.confirm` (`method`) on the open Find and Replace dialog, when
/// `params.dialog` names it: a set takes the `action` field and answers with the dialog as
/// `ui.inspect` lists it, `action` included, and `ui.dialog.confirm`, or a set with
/// `action: "confirm"`, presses the button it names (`find` when none is set) and leaves `action` at
/// `find` again. A set with an `action` that answers replies `{dialog, result}`: the dialog as the
/// set left it, and the reply to the confirm or cancel. Every other request is the host's, as is a
/// set with `action: "cancel"` that gives no `action` field: `None`.
pub(crate) fn dialog_method(app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: &Value) -> Option<Result<Value, String>> {
    if !matches!(method, "ui.dialog.set" | "ui.dialog.confirm") {
        return None;
    }
    let dialogs = app.dialogs()?;
    let ours = dialogs.with(|host| {
        let id = host.get::<FindReplaceDialog>().map(StackDialog::id);
        id.is_some() && craft::automation::dialogs::dialog_id(host, params).ok() == id
    });
    if !ours {
        return None;
    }
    let keys: &[&str] = if method == "ui.dialog.set" { &["dialog", "field", "value", "fields", "action"] } else { &["dialog"] };
    let mut params = params.clone();
    let answer = if method == "ui.dialog.set" { params.as_object_mut().and_then(|o| o.remove("action")) } else { Some(json!("confirm")) };
    let given = if method == "ui.dialog.set" {
        match take_action(&mut params) {
            Ok(given) => given,
            Err(e) => return Some(Err(e)),
        }
    } else {
        None
    };
    let confirm = match answer.as_ref().map(Value::as_str) {
        None => false,
        Some(Some("confirm")) => true,
        // Cancel closes it as the host closes any dialog.
        Some(Some("cancel")) if given.is_none() => return None,
        Some(Some("cancel")) => false,
        Some(_) => return Some(Err("`action` must be confirm or cancel".into())),
    };
    if let Err(e) = craft::automation::protocol::Params(&params).only(None, keys) {
        return Some(Err(e));
    }
    // The other fields are set first, all or none, as the host sets and checks them. A set that
    // gives no `action` and does not confirm goes to the host's setter whole, which refuses one
    // with nothing to set.
    let sets = ["field", "value", "fields"].iter().any(|k| params.get(k).is_some()) || (given.is_none() && !confirm);
    if sets && let Some(Err(e)) = dialogs.with(|host| craft::automation::dialogs::dialog_method(host, ctx, "ui.dialog.set", &params)) {
        return Some(Err(e));
    }
    if let Some(given) = given {
        app.ui.find_action = Some(given);
    }
    if method == "ui.dialog.confirm" {
        return Some(press(app, ctx));
    }
    let dialog = listed(app);
    let result = match answer {
        None => return Some(Ok(dialog)),
        Some(_) if confirm => press(app, ctx),
        Some(_) => {
            dialogs.with(|host| host.cancel::<FindReplaceDialog>(ctx));
            Ok(Value::Null)
        }
    };
    Some(result.map(|result| json!({ "dialog": dialog, "result": result })))
}

/// Whether the dialog's `tab` (its `tab` field: `find`, `replace` or `goTo`) shows the button
/// `action` presses, enabled. Every tab shows Done. The Find tab shows Find Next, and the Replace tab
/// shows Find Next, Replace, Replace & Find and Replace All. The Go To tab shows no Find Next: its
/// first button is Go To, which stays disabled while the dialog has no go-to kinds.
fn shown_on(tab: &str, action: &str) -> bool {
    match action {
        "done" => true,
        "find" => matches!(tab, "find" | "replace"),
        _ => tab == "replace",
    }
}

/// Presses the button the `action` field names, as a click on it does, and leaves `action` at
/// `find`. Replace and Replace & Find find a match when Find Next has reached none with the Find
/// text and the switches as they are now. Done closes the dialog → the dialog as listed, or null
/// once closed; a refusal is the dialog's message and the error. A button the open tab does not
/// show ([`shown_on`]) and, with an empty Find text, every button but Done run nothing, as a click
/// cannot press them: the press is an error that leaves the document, the message and `action` as
/// they were.
fn press(app: &mut VectorcraftApp, ctx: &egui::Context) -> Result<Value, String> {
    let action = app.ui.find_action.clone().unwrap_or_else(|| "find".into());
    let dialogs = app.dialogs().ok_or("no window")?;
    let (form, tab) = dialogs
        .with(|host| host.get::<FindReplaceDialog>().map(|d| (form(d), d.json_fields().and_then(|f| f["tab"].as_str().map(str::to_string)))))
        .ok_or("no hosted dialog is open")?;
    let tab = tab.unwrap_or_default();
    if !shown_on(&tab, &action) {
        return Err(format!("the {tab} tab has no button for `action` {action}"));
    }
    if action == "done" {
        app.ui.find_action = None;
        dialogs.with(|host| host.cancel::<FindReplaceDialog>(ctx));
        return Ok(Value::Null);
    }
    if form.query["find"].as_str().is_none_or(str::is_empty) {
        return Err("the Find text is empty".into());
    }
    app.ui.find_action = None;
    let found = app.ui.last_find.as_ref().is_some_and(|last| current_match(app, last, &form.query).is_some());
    let ran = match action.as_str() {
        "replace" | "replaceFind" if found => replace(app, &form, action == "replaceFind"),
        "replaceAll" => replace_all(app, &form),
        _ => find(app, &form),
    };
    let message = match &ran {
        Ok(m) => Some(m.clone()),
        Err(e) => Some(said(e)),
    };
    report(app, &form, message);
    ran.map(|_| listed(app))
}

#[cfg(test)]
mod tests;
