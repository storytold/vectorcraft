use craft::text::ui::find::FindReplaceDialog;
use craft::ui::dialog::DialogHost;
use craft::ui::dialog::StackDialog;
use serde_json::{Value, json};
use vectorcraft_doc::{NodeId, NodeKind};

use crate::VectorcraftApp;
use crate::tests::panel_harness::Panel;

/// An app on a document holding point type `texts`, bottom first, with nothing selected → the
/// app and the type objects' ids.
fn app_with(texts: &[&str]) -> (VectorcraftApp, Vec<u64>) {
    let mut s = vectorcraft_engine::Session::new();
    s.execute("file.new", &json!({"width": 800, "height": 600})).unwrap();
    let ids = texts.iter().map(|t| s.execute("text.create", &json!({"x": 50, "y": 50, "text": t})).unwrap()["id"].as_u64().unwrap()).collect();
    s.execute("select.none", &json!({})).unwrap();
    (VectorcraftApp::new(s, crate::Services::default()), ids)
}

/// One frame of the window's dialogs and of their pump, as the shell runs them.
fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| host.run(ui));
    }
    crate::dialogs::host::pump(app, ui.ctx());
}

/// Choose the menu item of `command`, as a click on it does.
fn choose_command(p: &Panel, command: &str) {
    let (id, params) = crate::shortcut_editor::menu_target(command).expect("the menu item gives params");
    crate::menus::invoke(&mut p.app(), &id, params);
}

fn choose(p: &Panel) {
    choose_command(p, super::COMMAND);
}

/// Choose Edit › Find Next, as a click on the menu item does.
fn choose_find_next(p: &Panel) {
    let e = crate::menus::menu_entries(&p.app()).into_iter().find(|e| e.label == "Find Next").expect("in the Edit menu");
    assert_eq!((e.command.as_deref(), e.enabled), (Some(super::NEXT), true));
    crate::menus::invoke(&mut p.app(), super::NEXT, json!({"find": ""}));
}

fn with_dialog<R>(p: &Panel, f: impl FnOnce(&mut FindReplaceDialog) -> R) -> R {
    p.app().dialogs().expect("a window").with(|host| f(host.get_mut::<FindReplaceDialog>().expect("the dialog is open")))
}

fn is_open(p: &Panel) -> bool {
    p.app().dialogs().expect("a window").with(|host| host.get::<FindReplaceDialog>().is_some())
}

/// Set a field of the open dialog, as the user editing it does.
fn set(p: &Panel, k: &str, v: Value) {
    with_dialog(p, |d| d.set_json_field(p.ctx(), k, v).unwrap());
}

fn field(p: &Panel, k: &str) -> Value {
    with_dialog(p, |d| d.json_fields().unwrap_or(Value::Null)[k].clone())
}

fn message(p: &Panel) -> String {
    field(p, "message").as_str().unwrap_or_default().to_string()
}

/// The place the last search reached.
fn from(p: &Panel) -> Value {
    p.app().ui.last_find.as_ref().map(|l| l["from"].clone()).unwrap_or(Value::Null)
}

/// Run the dialogs' pump once, as the end of a frame does.
fn pump(p: &Panel) {
    crate::dialogs::host::pump(&mut p.app(), p.ctx());
}

/// The match Replace would change, as (object, start, end).
fn matched(p: &Panel) -> Option<(u64, u64, u64)> {
    let query = with_dialog(p, |d| super::form(d).query);
    let app = p.app();
    let last = app.ui.last_find.as_ref()?;
    let at = super::current_match(&app, last, &query)?;
    Some((at["id"].as_u64()?, at["start"].as_u64()?, at["end"].as_u64()?))
}

fn plain(p: &Panel, id: u64) -> String {
    match &p.app().session.active().unwrap().doc.node(NodeId(id)).unwrap().kind {
        NodeKind::Text(t) => t.plain_text(),
        _ => panic!("not type"),
    }
}

fn undo_steps(p: &Panel) -> usize {
    p.app().session.active().unwrap().history.undo.len()
}

fn selected(p: &Panel) -> Vec<u64> {
    p.app().session.active().unwrap().selection.objects.iter().map(|id| id.0).collect()
}

/// A control request answered at once → its result, or its error.
fn control(p: &Panel, method: &str, params: Value) -> Result<Value, String> {
    let (req, _) = craft::automation::ControlRequest::new(method, params);
    let craft::automation::Reply::Done(r) = crate::control::handle(&mut p.app(), p.ctx(), &req) else { panic!("{method} answered later") };
    match r.get("error") {
        Some(e) if !e.is_null() => Err(e.as_str().map_or_else(|| e.to_string(), str::to_string)),
        _ => Ok(r["result"].clone()),
    }
}

/// The open Find and Replace dialog's `action`, as `ui.inspect` lists it.
fn listed_action(p: &Panel) -> Value {
    let r = control(p, "ui.inspect", json!({})).unwrap();
    let open = r["dialogs"].as_array().cloned().unwrap_or_default();
    open.last().map(|d| d["fields"]["action"].clone()).unwrap_or(Value::Null)
}

fn set_action(p: &Panel, action: &str) {
    control(p, "ui.dialog.set", json!({"dialog": "top", "field": "action", "value": action})).unwrap();
}

/// `ui.inspect` lists the dialog's `action`, `find` until a set changes it. `ui.dialog.confirm`
/// presses the button it names, as a click does, keeps the dialog open and puts `action` back to
/// find. Replace and Replace & Find find a match when Find Next reached none; done closes it.
#[test]
fn confirm_presses_the_button_the_action_names() {
    let (app, ids) = app_with(&["cat cat cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    p.frame();
    assert_eq!(listed_action(&p), json!("find"));
    let fields = json!([{"field": "find", "value": "cat"}, {"field": "replace", "value": "dog"}]);
    control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields})).unwrap();
    let before = undo_steps(&p);
    control(&p, "ui.dialog.confirm", json!({})).unwrap();
    assert_eq!(matched(&p), Some((ids[0], 0, 3)), "find runs without an action set");
    assert!(message(&p).starts_with("1 / 3"), "{}", message(&p));

    set_action(&p, "replace");
    assert_eq!(listed_action(&p), json!("replace"));
    let shown = control(&p, "ui.dialog.confirm", json!({})).unwrap();
    assert_eq!(plain(&p, ids[0]), "dog cat cat", "replace changes the match found");
    assert_eq!((undo_steps(&p), listed_action(&p)), (before + 1, json!("find")));
    assert_eq!(shown["fields"]["action"], json!("find"));

    // Replace & Find with no match found finds one and changes nothing.
    set_action(&p, "replaceFind");
    control(&p, "ui.dialog.confirm", json!({})).unwrap();
    assert_eq!((plain(&p, ids[0]), matched(&p)), ("dog cat cat".to_string(), Some((ids[0], 4, 7))));
    set_action(&p, "replaceFind");
    control(&p, "ui.dialog.confirm", json!({})).unwrap();
    assert_eq!((plain(&p, ids[0]), matched(&p)), ("dog dog cat".to_string(), Some((ids[0], 8, 11))));

    // A set and confirm in one request replies `{dialog, result}`: the dialog as the set left it, and as the button left it.
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "field": "action", "value": "replaceAll", "action": "confirm"})).unwrap();
    assert_eq!((plain(&p, ids[0]), message(&p)), ("dog dog dog".to_string(), "Matches replaced: 1".to_string()));
    assert_eq!(undo_steps(&p), before + 3);
    assert_eq!((&r["dialog"]["fields"]["action"], &r["result"]["fields"]["action"]), (&json!("replaceAll"), &json!("find")), "{r}");
    assert_eq!(r["result"]["fields"]["message"], json!("Matches replaced: 1"), "{r}");

    // The same request closes the dialog with done.
    let done = json!([{"field": "action", "value": "done"}]);
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": done, "action": "confirm"})).unwrap();
    assert_eq!((&r["dialog"]["fields"]["action"], r.get("result")), (&json!("done"), Some(&Value::Null)), "{r}");
    assert!(!is_open(&p));
}

/// A set with `action: "cancel"` closes the dialog, presses no button and replies `{dialog, result}` with a null
/// `result`, whether or not it gives the `action` field.
#[test]
fn a_set_that_cancels_replies_with_the_dialog_it_set() {
    let find = json!({"field": "find", "value": "cat"});
    for fields in [json!([find]), json!([find, {"field": "action", "value": "replaceAll"}])] {
        let (app, ids) = app_with(&["cat"]);
        let mut p = Panel::new(app, draw);
        choose(&p);
        p.frame();
        let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields, "action": "cancel"})).unwrap();
        assert_eq!((&r["dialog"]["fields"]["find"], r.get("result")), (&json!("cat"), Some(&Value::Null)), "{fields}: {r}");
        assert_eq!((plain(&p, ids[0]), is_open(&p)), ("cat".to_string(), false), "{fields}");
    }
}

/// An `action` that names no button is refused when it is set, as are the fields set with it, and
/// `action` stays as it was. A set and confirm whose set is refused presses no button.
#[test]
fn an_action_that_names_no_button_is_refused() {
    let (app, ids) = app_with(&["cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    p.frame();
    let refusal = "`action` must be find, replace, replaceFind, replaceAll or done";
    for v in [json!("jump"), json!(3), json!(null), json!("Replace")] {
        let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "field": "action", "value": v}));
        assert_eq!(r, Err(refusal.to_string()), "{v}");
    }
    let fields = json!([{"field": "replace", "value": "dog"}, {"field": "action", "value": "skip"}]);
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields}));
    assert_eq!(r, Err(refusal.to_string()));
    assert_eq!((field(&p, "replace"), listed_action(&p)), (json!(""), json!("find")));
    // A field the dialog refuses leaves `action` as it was.
    let fields = json!([{"field": "matchCase", "value": "yes"}, {"field": "action", "value": "replaceAll"}]);
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields}));
    assert!(r.is_err(), "{r:?}");
    assert_eq!(listed_action(&p), json!("find"));
    // A request with a key the method does not take is refused.
    assert!(control(&p, "ui.dialog.confirm", json!({"dialog": "top", "action": "replace"})).is_err());
    // A set the host refuses presses nothing, even with `action: "confirm"`.
    let fields = json!([{"field": "find", "value": "cat"}, {"field": "replace", "value": "dog"}, {"field": "action", "value": "replaceAll"}]);
    control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields})).unwrap();
    for bad in [json!({"fields": {}}), json!({"value": 1}), json!({"field": "nope", "value": 1})] {
        let mut request = bad.clone();
        request["dialog"] = json!("top");
        request["action"] = json!("confirm");
        assert!(control(&p, "ui.dialog.set", request).is_err(), "{bad}");
        assert_eq!((plain(&p, ids[0]), listed_action(&p)), ("cat".to_string(), json!("replaceAll")), "{bad}");
    }
    assert!(is_open(&p));
}

/// With an empty Find text a confirm presses nothing, as the dialog's buttons run nothing: it is
/// refused, and the text, the undo steps, the message and `action` stay as they were. Done still
/// closes the dialog.
#[test]
fn a_confirm_with_no_find_text_presses_nothing() {
    let (app, ids) = app_with(&["cat cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    p.frame();
    control(&p, "ui.dialog.set", json!({"dialog": "top", "field": "replace", "value": "dog"})).unwrap();
    assert_eq!(field(&p, "find"), json!(""));
    let (before, said) = (undo_steps(&p), message(&p));
    for action in ["find", "replace", "replaceFind", "replaceAll"] {
        set_action(&p, action);
        let r = control(&p, "ui.dialog.confirm", json!({}));
        assert_eq!(r, Err("the Find text is empty".to_string()), "{action}");
        assert_eq!((plain(&p, ids[0]), undo_steps(&p), message(&p)), ("cat cat".to_string(), before, said.clone()), "{action}");
        assert_eq!(listed_action(&p), json!(action));
    }
    set_action(&p, "done");
    assert_eq!(control(&p, "ui.dialog.confirm", json!({})), Ok(Value::Null));
    assert!(!is_open(&p));
}

/// A confirm presses only a button the open tab shows enabled: on the Find tab the Replace buttons
/// and on the Go To tab Find Next are refused, naming the tab, and the text, the undo steps, the
/// message and `action` stay as they were. Find Next runs on the Find tab, and Done closes the
/// dialog from the Go To tab.
#[test]
fn a_confirm_presses_only_a_button_the_tab_shows() {
    let (app, ids) = app_with(&["cat cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    p.frame();
    let fields = json!([{"field": "find", "value": "cat"}, {"field": "replace", "value": "dog"}, {"field": "tab", "value": "find"}]);
    control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields})).unwrap();
    let (before, said) = (undo_steps(&p), message(&p));
    for action in ["replace", "replaceFind", "replaceAll"] {
        set_action(&p, action);
        let r = control(&p, "ui.dialog.confirm", json!({}));
        assert_eq!(r, Err(format!("the find tab has no button for `action` {action}")), "{action}");
        assert_eq!((plain(&p, ids[0]), undo_steps(&p), message(&p)), ("cat cat".to_string(), before, said.clone()), "{action}");
        assert_eq!(listed_action(&p), json!(action));
    }
    set_action(&p, "find");
    control(&p, "ui.dialog.confirm", json!({})).unwrap();
    assert_eq!(matched(&p), Some((ids[0], 0, 3)), "Find Next is on the Find tab");

    control(&p, "ui.dialog.set", json!({"dialog": "top", "field": "tab", "value": "goTo"})).unwrap();
    let (at, said) = (from(&p), message(&p));
    let r = control(&p, "ui.dialog.confirm", json!({}));
    assert_eq!(r, Err("the goTo tab has no button for `action` find".to_string()));
    assert_eq!((from(&p), message(&p), listed_action(&p)), (at, said, json!("find")));
    set_action(&p, "done");
    assert_eq!(control(&p, "ui.dialog.confirm", json!({})), Ok(Value::Null));
    assert!(!is_open(&p));
}

/// `fields` given with `field` or `value` is refused, as the host refuses it, even when the list
/// holds only `action`; nothing is set.
#[test]
fn fields_with_field_or_value_is_refused() {
    let (app, _) = app_with(&["cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    p.frame();
    let refusal = Err("`fields` takes the place of `field` and `value`".to_string());
    let only_action = json!([{"field": "action", "value": "replace"}]);
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "field": "find", "value": "cat", "fields": only_action}));
    assert_eq!(r, refusal);
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "value": "cat", "fields": only_action}));
    assert_eq!(r, refusal);
    assert_eq!((field(&p, "find"), listed_action(&p)), (json!(""), json!("find")));
}

/// A set of other fields answers with `action` listed. A click on a button, like a confirm, puts
/// `action` back to find, and so does opening the dialog again. A `fields` list of more than 256
/// items is refused, `action` counted with the rest.
#[test]
fn action_is_listed_and_goes_back_to_find() {
    let (app, _) = app_with(&["cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    p.frame();
    set_action(&p, "replace");
    let shown = control(&p, "ui.dialog.set", json!({"dialog": "top", "field": "find", "value": "cat"})).unwrap();
    assert_eq!((shown["fields"]["find"].clone(), shown["fields"]["action"].clone()), (json!("cat"), json!("replace")));
    assert!(control(&p, "ui.dialog.set", json!({"dialog": "top"})).is_err(), "a set with nothing to set");

    let mut fields = vec![json!({"field": "find", "value": "cat"}); 256];
    fields.push(json!({"field": "action", "value": "replaceAll"}));
    let r = control(&p, "ui.dialog.set", json!({"dialog": "top", "fields": fields}));
    assert_eq!(r, Err("`fields` holds 257 items; at most 256".to_string()));
    assert_eq!(listed_action(&p), json!("replace"));

    p.click("Find Next");
    assert_eq!(listed_action(&p), json!("find"), "a click");

    set_action(&p, "replace");
    control(&p, "ui.dialog.cancel", json!({"dialog": "top"})).unwrap();
    assert!(!is_open(&p));
    choose(&p);
    p.frame();
    assert_eq!(listed_action(&p), json!("find"), "opening again");
}

#[test]
fn a_cached_match_cannot_replace_text_restored_by_revert() {
    let (mut app, ids) = app_with(&["Needle Needle"]);
    let id = ids[0];
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let dir = vectorcraft_testkit::TempDir::new("find-replace-reverted-match");
    app.run("file.saveAs", json!({"path": dir.join("text.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10})).unwrap();
    app.run("select.none", json!({})).unwrap();
    let st = app.session.active().unwrap();
    let version = (st.uid, st.reverts);
    let mut p = Panel::new(app, draw);
    choose(&p);
    set(&p, "find", json!("Needle"));
    set(&p, "replace", json!("Changed"));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((id, 0, 6)));

    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    {
        let app = p.app();
        let st = app.session.active().unwrap();
        assert_eq!(st.uid, version.0);
        assert_ne!(st.reverts, version.1);
    }
    let before = undo_steps(&p);
    let form = with_dialog(&p, |d| super::form(d));
    // A Replace action dispatched before the dialog has refreshed must still check the match.
    super::replace(&mut p.app(), &form, false).unwrap();
    assert_eq!(plain(&p, id), "Needle Needle");
    assert_eq!(undo_steps(&p), before);
    pump(&p);
    assert_eq!(matched(&p), None);
    assert!(message(&p).is_empty());

    p.click("Find Next");
    assert_eq!(matched(&p), Some((id, 0, 6)));
    p.click("Replace");
    assert_eq!(plain(&p, id), "Changed Needle");
}

/// The Edit menu's rows for Find and Replace, Check Spelling (in its Spelling submenu) and Edit Custom Dictionary
/// are enabled, and invoking each puts that dialog on the host.
#[test]
fn the_edit_menu_rows_open_their_dialogs() {
    type Shown = fn(&DialogHost) -> bool;
    let rows: [(&str, &[&str], &str, Shown); 3] = [
        ("Find and Replace…", &["Edit"], super::COMMAND, |h| h.get::<FindReplaceDialog>().is_some()),
        ("Check Spelling…", &["Edit", "Spelling"], crate::dialogs::check_spelling::COMMAND, |h| !h.open_dialogs().is_empty()),
        ("Edit Custom Dictionary…", &["Edit"], crate::dialogs::custom_dictionary::COMMAND, |h| {
            h.get::<craft::ui::patterns::form_dialogs::HostedListManager>().is_some()
        }),
    ];
    for (label, path, command, shown) in rows {
        let (app, _) = app_with(&["Hello zqvmisspelt world"]);
        let p = Panel::new(app, draw);
        let e = crate::menus::menu_entries(&p.app()).into_iter().find(|e| e.label == label).unwrap_or_else(|| panic!("{label} is in the Edit menu"));
        let shown_path: Vec<&str> = e.path.iter().map(String::as_str).collect();
        assert_eq!((shown_path.as_slice(), e.command.as_deref(), e.enabled), (path, Some(command), true), "{label}");
        // A click on the row: Check Spelling and Edit Custom Dictionary carry no params.
        let (id, params) = crate::menus::click_target(&e.label, command, &e.params);
        crate::menus::invoke(&mut p.app(), &id, params);
        assert!(p.app().dialogs().expect("a window").with(|host| shown(host)), "{label} opens its dialog");
    }
}

/// Find with other Find text starts again at the first match, the matches in the type object the
/// last Find selected included.
#[test]
fn find_with_other_text_starts_at_the_first_match() {
    let (app, ids) = app_with(&["dog", "cat dog"]);
    let (bottom, top) = (ids[0], ids[1]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    set(&p, "find", json!("cat"));
    p.click("Find Next");
    assert_eq!((matched(&p), selected(&p)), (Some((top, 0, 3)), vec![top]));
    set(&p, "find", json!("dog"));
    p.click("Find Next");
    assert_eq!((matched(&p), selected(&p)), (Some((top, 4, 7)), vec![top]));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((bottom, 0, 3)));
}

/// The dialog stays open from match to match: Find Next goes to the next match and selects its
/// object, Replace changes that match, Replace & Find changes it and goes on, Replace All changes
/// the rest, and Close closes. Each Replace is one undo step, and so is Replace All; finding and a
/// Replace All with nothing to replace record none.
#[test]
fn the_buttons_step_through_the_matches() {
    let (app, ids) = app_with(&["cat cat", "a cat"]);
    let (bottom, top) = (ids[0], ids[1]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    set(&p, "find", json!("cat"));
    set(&p, "replace", json!("dog"));
    let steps = undo_steps(&p);
    // Find Next: the first match, in the top object, shown with its place and its line of text.
    p.click("Find Next");
    assert_eq!((matched(&p), selected(&p), undo_steps(&p)), (Some((top, 2, 5)), vec![top], steps));
    let line = message(&p);
    assert!(line.starts_with("1 / 3") && line.contains("cat"), "{line}");
    // Replace: that match only, and the search stays where it was.
    p.click("Replace");
    assert_eq!((plain(&p, top), plain(&p, bottom), undo_steps(&p)), ("a dog".to_string(), "cat cat".to_string(), steps + 1));
    assert_eq!((matched(&p), from(&p)), (None, json!({"id": top, "start": 2, "end": 5})));
    // Find Next goes on from there, to the bottom object.
    p.click("Find Next");
    let count = p.app().ui.last_find.as_ref().map(|l| l["found"]["count"].clone());
    assert_eq!((matched(&p), selected(&p), count), (Some((bottom, 0, 3)), vec![bottom], Some(json!(2))));
    // Replace & Find: one undo step, and the next match is the one left.
    p.click("Replace & Find");
    assert_eq!((plain(&p, bottom), undo_steps(&p), matched(&p)), ("dog cat".to_string(), steps + 2, Some((bottom, 4, 7))));
    // Replace All: the rest as one undo step, with the count under the fields.
    p.click("Replace All");
    assert_eq!((plain(&p, bottom), undo_steps(&p), matched(&p)), ("dog dog".to_string(), steps + 3, None));
    assert_eq!(message(&p), "Matches replaced: 1");
    // Nothing left: no undo step, and the dialog says so, for Replace All and for Find Next.
    for button in ["Replace All", "Find Next"] {
        p.click(button);
        assert_eq!((undo_steps(&p), matched(&p)), (steps + 3, None), "{button}");
        assert_eq!(message(&p), "No matches found", "{button}");
    }
    assert!(is_open(&p), "the dialog stays open until Close");
    p.click("Close");
    assert!(!is_open(&p), "Close closes it");
    assert_eq!(undo_steps(&p), steps + 3);
}

/// Replace and Replace & Find wait for a match found with the Find text and the options as they
/// are: before the first Find, and after the Find text or an option changes, they change nothing.
/// With no Find text, nothing is found or replaced.
#[test]
fn replace_waits_for_a_match_of_the_text_as_it_is() {
    let (app, ids) = app_with(&["cat cart"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    let steps = undo_steps(&p);
    set(&p, "replace", json!("x"));
    for button in ["Find Next", "Replace", "Replace & Find", "Replace All"] {
        p.click(button);
        assert_eq!((plain(&p, ids[0]), undo_steps(&p), matched(&p)), ("cat cart".to_string(), steps, None), "{button} with no Find text");
    }
    set(&p, "find", json!("cat"));
    for button in ["Replace", "Replace & Find"] {
        p.click(button);
        assert_eq!((plain(&p, ids[0]), undo_steps(&p), matched(&p)), ("cat cart".to_string(), steps, None), "{button} before Find");
    }
    p.click("Find Next");
    assert_eq!(matched(&p), Some((ids[0], 0, 3)));
    assert!(p.enabled("Replace"));
    // The Find text changes: the match found is no longer the one to replace.
    set(&p, "find", json!("ca"));
    pump(&p);
    assert_eq!(matched(&p), None);
    // The buttons' state is what a frame drew.
    p.frame();
    assert!(!p.enabled("Replace"));
    for button in ["Replace", "Replace & Find"] {
        p.click(button);
        assert_eq!((plain(&p, ids[0]), undo_steps(&p)), ("cat cart".to_string(), steps), "{button} after the Find text changed");
    }
    // An option changes: the same.
    set(&p, "find", json!("cat"));
    assert_eq!(matched(&p), Some((ids[0], 0, 3)));
    set(&p, "matchCase", json!(true));
    assert_eq!(matched(&p), None);
    // Search Backwards is a direction, not what a match is.
    set(&p, "matchCase", json!(false));
    set(&p, "backwards", json!(true));
    assert_eq!(matched(&p), Some((ids[0], 0, 3)));
    pump(&p);
    p.click("Replace");
    assert_eq!((plain(&p, ids[0]), undo_steps(&p)), ("x cart".to_string(), steps + 1));
}

/// Edit › Find Next goes on from the dialog's last search while the dialog is closed, with its
/// options, and says when nothing matches. With no search yet, it opens the dialog, and the
/// dialog opens again on the last search.
#[test]
fn find_next_goes_on_from_the_last_search() {
    let (app, ids) = app_with(&["Cat", "cat", "cat"]);
    let mut p = Panel::new(app, draw);
    choose_find_next(&p);
    assert!(is_open(&p), "no search yet: the dialog opens");
    set(&p, "find", json!("cat"));
    set(&p, "replace", json!("dog"));
    set(&p, "matchCase", json!(true));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((ids[2], 0, 3)));
    p.click("Close");
    let steps = undo_steps(&p);
    // On from the match the dialog found; Match Case still leaves out "Cat".
    for want in [ids[1], ids[2], ids[1]] {
        choose_find_next(&p);
        assert_eq!((selected(&p), is_open(&p), undo_steps(&p)), (vec![want], false, steps));
    }
    // The dialog opens on the last search and the place it reached.
    choose(&p);
    assert_eq!((field(&p, "find"), field(&p, "replace"), field(&p, "matchCase")), (json!("cat"), json!("dog"), json!(true)));
    assert_eq!(from(&p), json!({"id": ids[1], "start": 0, "end": 3}));
    set(&p, "find", json!("zebra"));
    p.click("Find Next");
    assert_eq!(message(&p), "No matches found");
    p.click("Close");
    p.app().ui.status.clear();
    choose_find_next(&p);
    let status = p.app().ui.status.clone();
    assert_eq!((status.as_str(), selected(&p)), ("No matches found", vec![ids[1]]));
}

/// The place a search reached goes with the Find text and the switches it was reached with: a
/// search for other text starts again, in the dialog and when `ui.paramDialog` gives other text,
/// and the same search goes on from that place.
#[test]
fn a_changed_search_starts_again() {
    let (app, ids) = app_with(&["cat dog cat", "dog"]);
    let (bottom, top) = (ids[0], ids[1]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    set(&p, "find", json!("cat"));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((bottom, 0, 3)));
    set(&p, "find", json!("dog"));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((top, 0, 3)), "not the dog after the cat found");
    set(&p, "find", json!("cat"));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((bottom, 0, 3)));
    p.click("Close");
    crate::menus::invoke(&mut p.app(), "ui.paramDialog", json!({"command": super::COMMAND, "params": {"find": "dog"}}));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((top, 0, 3)));
    p.click("Close");
    choose(&p);
    assert_eq!(field(&p, "find"), json!("dog"));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((bottom, 4, 7)), "the same search goes on");
}

#[test]
fn the_match_line_follows_the_active_drawing_and_find_query() {
    let (app, _) = app_with(&["source cat match"]);
    let mut p = Panel::new(app, draw);
    p.app().run("file.new", json!({"width": 800, "height": 600})).unwrap();
    p.app().run("text.create", json!({"x": 50, "y": 50, "text": "destination dog match"})).unwrap();
    p.app().run("document.activate", json!({"index": 0})).unwrap();
    choose(&p);
    set(&p, "find", json!("cat"));
    p.click("Find Next");
    assert!(message(&p).contains("source cat match"));

    p.app().run("document.activate", json!({"index": 1})).unwrap();
    pump(&p);
    assert_eq!(matched(&p), None);
    assert_eq!(message(&p), "", "the line must not describe a match from another drawing");

    p.app().run("document.activate", json!({"index": 0})).unwrap();
    pump(&p);
    assert!(matched(&p).is_some());
    assert!(message(&p).contains("source cat match"));

    set(&p, "find", json!("dog"));
    pump(&p);
    assert_eq!(matched(&p), None);
    assert_eq!(message(&p), "", "the line must not describe a match for the previous query");
    p.click("Find Next");
    pump(&p);
    assert_eq!(message(&p), "No matches found", "refreshing the dialog leaves the search result visible");
}

/// The place a search reached belongs to its document: in another document, Edit › Find Next and
/// the dialog start at that document's first match, even where an object there has the same id.
/// The params of a `ui.paramDialog` call take the place of the last search's, a switch that is off
/// included, while the menu item's own params leave the last search as it was.
#[test]
fn a_search_place_stays_in_its_document_and_given_params_win() {
    let (app, ids) = app_with(&["cat cat"]);
    let mut p = Panel::new(app, draw);
    choose(&p);
    set(&p, "find", json!("cat"));
    set(&p, "matchCase", json!(true));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((ids[0], 0, 3)));
    p.click("Close");
    // A second document, whose type object has the id of the first one's.
    p.app().run("file.new", json!({"width": 800, "height": 600})).unwrap();
    let other = p.app().run("text.create", json!({"x": 50, "y": 50, "text": "cat cat"})).unwrap()["id"].as_u64().unwrap();
    p.app().run("select.none", json!({})).unwrap();
    assert_eq!(other, ids[0]);
    choose_find_next(&p);
    assert_eq!((selected(&p), from(&p)), (vec![other], json!({"id": other, "start": 0, "end": 3})));
    // The dialog opens on the last search; Find Next goes on in this document.
    choose(&p);
    assert_eq!(field(&p, "matchCase"), json!(true));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((other, 4, 7)));
    // Back in the first document, the dialog's place is not used: Replace changes nothing, and
    // Find Next starts at the first match.
    assert!(p.app().session.set_active(0));
    assert_eq!(matched(&p), None);
    set(&p, "replace", json!("dog"));
    p.click("Replace");
    assert_eq!((plain(&p, ids[0]), matched(&p)), ("cat cat".to_string(), None));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((ids[0], 0, 3)));
    p.click("Close");
    // Given params win over the last search; the menu item's own do not.
    crate::menus::invoke(&mut p.app(), "ui.paramDialog", json!({"command": super::COMMAND, "params": {"matchCase": false, "replace": "dog"}}));
    assert_eq!((field(&p, "find"), field(&p, "matchCase"), field(&p, "replace")), (json!("cat"), json!(false), json!("dog")));
    p.click("Close");
    let empty = json!({"find": "", "replace": "", "matchCase": false, "wholeWord": false});
    crate::menus::invoke(&mut p.app(), "ui.paramDialog", json!({"command": super::COMMAND, "params": empty}));
    assert_eq!((field(&p, "find"), field(&p, "matchCase")), (json!(""), json!(false)));
    p.click("Close");
    choose(&p);
    assert_eq!((field(&p, "find"), field(&p, "matchCase")), (json!("cat"), json!(true)));
}

#[test]
fn edit_find_next_starts_at_the_first_restored_match_with_that_frame_selected() {
    let (mut app, ids) = app_with(&["cat in the back", "cat cat in front"]);
    let first = ids[1];
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    let dir = vectorcraft_testkit::TempDir::new("menu-find-next-revert");
    app.run("file.saveAs", json!({"path": dir.join("text.vectorcraft")})).unwrap();
    app.run("shape.rectangle", json!({"x": 100, "y": 100, "width": 10, "height": 10})).unwrap();
    let mut p = Panel::new(app, draw);
    choose(&p);
    set(&p, "find", json!("cat"));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((first, 0, 3)));
    p.click("Find Next");
    assert_eq!(matched(&p), Some((first, 4, 7)));
    p.click("Close");

    p.app().run("file.revert", json!({"confirmed": true})).unwrap();
    p.app().run("select.set", json!({"ids": [first]})).unwrap();
    let before = undo_steps(&p);
    choose_find_next(&p);
    assert_eq!(from(&p), json!({"id": first, "start": 0, "end": 3}));
    assert_eq!(selected(&p), vec![first]);
    assert_eq!(undo_steps(&p), before);
}

/// `ui.findAndReplace` and `ui.paramDialog` with edit.findReplace open the dialog that `ui.inspect` lists with key null
/// and the fields the params text names, as both params texts say.
#[test]
fn params_texts_match_what_ui_inspect_lists() {
    let expected = ["find", "replace", "matchCase", "wholeWord", "backwards", "hiddenLayers", "lockedLayers", "action"];
    let doc = |command: &str| crate::menus::UI_COMMANDS.iter().find(|c| c.0 == command).expect("registered").3;
    for (command, params) in [("ui.findAndReplace", json!({})), ("ui.paramDialog", json!({"command": super::COMMAND, "params": {}}))] {
        let mut app = crate::testing::windowed(app_with(&["alpha"]).0);
        app.run(command, params).unwrap();
        let ctx = app.ui_ctx.clone().unwrap();
        let ui = crate::control::inspect(&app, &ctx);
        let entry = ui["dialogs"].as_array().and_then(|d| d.last()).cloned().expect("a dialog");
        assert_eq!(entry.get("key"), Some(&Value::Null), "{command}: {entry}");
        assert!(doc(command).contains("with key null"), "{command} opens a dialog with key null, which its params text does not say");
        let missing: Vec<&str> = expected.iter().copied().filter(|f| entry["fields"].get(*f).is_none()).collect();
        assert!(missing.is_empty(), "{command}: ui.inspect does not list {missing:?}");
    }
    let named = doc("ui.paramDialog");
    let unnamed: Vec<&str> = expected.iter().copied().filter(|f| !named.contains(*f)).collect();
    assert!(unnamed.is_empty(), "the params text of ui.paramDialog does not name {unnamed:?}");
}

/// While a dialog over Find and Replace closes with the app's accepted answer at the next pass, a confirm, a cancel and
/// a set with an `action` answer are refused: the dialog over it keeps that answer, and Find and Replace stays open
/// with its `action` as it was. A set without an `action` still sets the field. None of them runs a search. Each
/// request goes to a dialog of its own.
#[test]
fn an_accepted_dialog_over_it_holds_back_its_answers() {
    use craft::ui::dialog::HeldOk;
    use craft::ui::patterns::form_dialogs::{DialogFields, HostedParamDialog, ParamDialog};

    let mut wrong = Vec::new();
    for (method, params, answers) in [
        ("ui.dialog.cancel", json!({"dialog": "top"}), true),
        ("ui.dialog.confirm", json!({"dialog": "top"}), true),
        ("ui.dialog.set", json!({"dialog": "top", "field": "action", "value": "done", "action": "cancel"}), true),
        ("ui.dialog.set", json!({"dialog": "top", "field": "action", "value": "done", "action": "confirm"}), true),
        ("ui.dialog.set", json!({"dialog": "top", "field": "find", "value": "dog"}), false),
    ] {
        let (app, _) = app_with(&["cat"]);
        let mut p = Panel::new(app, draw);
        choose(&p);
        p.frame();
        set(&p, "find", json!("cat"));
        let parent = with_dialog(&p, |d| d.id());
        let over = HostedParamDialog::new(p.ctx(), "over", DialogFields::new(), |_| ParamDialog::new("over", "Over", vec![]));
        let options = crate::dialogs::host::HeldOptions { parent: Some(parent), cancel: None };
        let over = crate::dialogs::host::open_held_with(&mut *p.app(), over, |_, _| Ok(()), options).expect("the dialog over it opens");
        let dialogs = p.app().dialogs().expect("a window");
        assert!(!dialogs.with(|h| h.confirm_by_id(p.ctx(), over)), "OK waits for the app's answer");
        for _ in 0..2 {
            pump(&p);
        }
        assert_eq!(dialogs.with(|h| h.held_state(over)), Some(HeldOk::Accepted), "the app accepted the OK");

        let searched = p.app().ui.last_find.clone();
        let r = control(&p, method, params.clone());
        let kept = dialogs.with(|h| h.held_state(over)) == Some(HeldOk::Accepted);
        let refused = r.as_ref().is_err_and(|e| e.contains("accepted answer"));
        let as_expected = if answers { refused && listed_action(&p) == json!("find") } else { r.is_ok() && field(&p, "find") == json!("dog") };
        if !as_expected || !kept || !is_open(&p) || p.app().ui.last_find != searched {
            wrong.push(format!("{method} {params}: {r:?}, the dialog over it keeps its answer: {kept}"));
        }
    }
    assert!(wrong.is_empty(), "not as expected while a dialog over it closes: {wrong:#?}");
}
