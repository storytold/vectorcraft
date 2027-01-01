use serde_json::json;
use vectorcraft_engine::Session;

use super::*;

fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app
}

fn doc_sets(app: &VectorcraftApp) -> Vec<KinsokuSet> {
    app.session.active().unwrap().doc.kinsoku_sets.to_vec()
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

/// Runs `f` on the open dialog.
fn dialog<R>(app: &VectorcraftApp, f: impl FnOnce(&mut KinsokuDialog) -> R) -> R {
    app.dialogs().unwrap().with(|h| f(h.get_mut::<KinsokuDialog>().expect("Kinsoku Shori Settings open")))
}

fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|h| h.get::<KinsokuDialog>().is_some())
}

/// Sets a field as automation does.
fn set(app: &VectorcraftApp, field: &str, value: Value) {
    dialog(app, |d| d.set_json_field(&crate::testing::ui_context(), field, value)).unwrap();
}

/// The picked set's name, as the dialog lists it.
fn picked(app: &VectorcraftApp) -> String {
    dialog(app, |d| d.json_fields().unwrap()["name"].as_str().unwrap().to_owned())
}

/// Deletes the set `name` in the open dialog.
fn delete(app: &VectorcraftApp, name: &str) {
    dialog(app, |d| {
        let i = d.list().iter().position(|s| name_of(s) == name).expect("the dialog lists the set");
        d.delete(i)
    })
    .unwrap();
}

/// OK as the button does it, then the frames whose pump runs the command and whose next pass closes an accepted OK. A
/// second OK in between would file the answer again, which a refused name's next OK then waits behind.
fn pump(app: &mut VectorcraftApp) {
    crate::dialogs::tests::confirm(app);
}

fn cancel(app: &VectorcraftApp) {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|h| h.cancel::<KinsokuDialog>(&ctx));
}

/// A refused batch keeps the note under the characters, which setting a field takes away.
#[test]
fn a_refused_batch_keeps_the_note() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |d| d.problem = Some("A note".into()));
    let before = dialog(&app, |d| d.json_fields());
    crate::dialogs::batch::refused_in::<KinsokuDialog>(&app, &[("code", json!("3042")), ("into", json!("nowhere"))]);
    assert_eq!(dialog(&app, |d| (d.problem.clone(), d.json_fields())), (Some("A note".into()), before));
}

#[test]
fn canceled_keyboard_choices_do_not_change_unicode_add_or_the_next_new_set() {
    use crate::tests::panel_harness::Panel;
    use craft::ui::contract::Role;

    fn draw(app: &mut VectorcraftApp, ui: &mut Ui) {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        crate::dialogs::host::pump(app, ui.ctx());
    }

    fn code(panel: &mut Panel, text: &str) {
        panel.click_role("Unicode", Role::TEXT_INPUT);
        panel.key(egui::Key::A, egui::Modifiers::COMMAND);
        panel.type_text(text);
        panel.key(egui::Key::Tab, egui::Modifiers::NONE);
        panel.click_role("Add", Role::BUTTON);
    }

    for cancel in [true, false] {
        let mut app = app();
        app.run(COMMAND, json!({"sets": [{"name": "Draft", "cannotStart": "", "cannotEnd": ""}]})).unwrap();
        let original = app.session.active().unwrap().doc.clone();
        let undo = steps(&app);
        let mut panel = Panel::new(app, draw);
        panel.room(egui::vec2(900.0, 1000.0));
        open(&mut panel.app()).unwrap();
        panel.frame();
        panel.click_role("Add to", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(dialog(&panel.app(), |dialog| dialog.into.clone()), "cannotStart");
        code(&mut panel, "U+3001");
        assert_eq!(dialog(&panel.app(), |dialog| (dialog.cats[0].clone(), dialog.cats[1].clone())), ("、".into(), "".into()));
        // A deliberate accepted category change directs the next Add to Cannot End Line.
        panel.click_role("Add to", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        code(&mut panel, "U+3002");
        assert_eq!(dialog(&panel.app(), |dialog| (dialog.cats[0].clone(), dialog.cats[1].clone())), ("、".into(), "。".into()));

        panel.click_role("Based on:", Role::COMBO_BOX);
        panel.key(egui::Key::ArrowDown, egui::Modifiers::NONE);
        panel.key(egui::Key::Escape, egui::Modifiers::NONE);
        assert_eq!(dialog(&panel.app(), |dialog| dialog.base.clone()), "hard");
        panel.click("New…");
        panel.key(egui::Key::Enter, egui::Modifiers::NONE);
        assert_eq!(picked(&panel.app()), "Kinsoku Set 1");
        assert_eq!(dialog(&panel.app(), |dialog| dialog.cats[0].clone()), category_text(&built_in("hard").unwrap(), "cannotStart"));
        assert_eq!(panel.app().session.active().unwrap().doc, original, "editing the dialog changes no document yet");
        panel.click(if cancel { "Cancel" } else { "OK" });
        assert!(!is_open(&panel.app()));
        if cancel {
            assert_eq!(panel.app().session.active().unwrap().doc, original);
            assert_eq!(steps(&panel.app()), undo);
        } else {
            let sets = doc_sets(&panel.app());
            assert_eq!((sets[0].name.as_str(), &sets[0].cannot_start, &sets[0].cannot_end), ("Draft", &vec!['、'], &vec!['。']));
            assert_eq!(sets.len(), 2);
            assert_eq!(steps(&panel.app()), undo + 1);
            panel.app().run("edit.undo", json!({})).unwrap();
            assert_eq!(panel.app().session.active().unwrap().doc, original);
        }
    }
}

/// The menu of a set in the open Kinsoku Set list renames and deletes that set. The set picked stays picked, a name
/// another set has is refused with its reason, and OK sets the sets left as one undo step.
#[test]
fn the_open_set_list_renames_and_deletes_sets() {
    use crate::tests::panel_harness::Panel;

    const LIST: &str = "Kinsoku Set";
    let mut app = app();
    let sets: Vec<Value> = ["Alpha", "Beta", "Gamma"].iter().map(|name| json!({"name": name, "cannotStart": "", "cannotEnd": ""})).collect();
    app.run(COMMAND, json!({"sets": sets})).unwrap();
    let undo = steps(&app);
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    dialog(&panel.app(), |d| d.pick(2));
    let listed = |panel: &Panel| dialog(&panel.app(), |d| listed_sets(&d.sets).map(|s| name_of(s).to_owned()).collect::<Vec<_>>());

    panel.rename_preset_row(LIST, "Alpha", "Proofs");
    assert_eq!((listed(&panel).join(", "), picked(&panel.app())), ("Proofs, Beta, Gamma".into(), "Gamma".into()));
    panel.rename_preset_row(LIST, "Proofs", "beta");
    assert_eq!(listed(&panel), ["Proofs", "Beta", "Gamma"], "Beta has the name");
    assert_eq!(dialog(&panel.app(), |d| d.problem.clone()).as_deref(), Some(PresetWords::default().name_taken.as_str()));
    // Another case of a set's own name is no clash.
    panel.rename_preset_row(LIST, "Beta", "BETA");
    assert_eq!(listed(&panel), ["Proofs", "BETA", "Gamma"]);
    assert_eq!(dialog(&panel.app(), |d| d.problem.clone()), None);
    panel.delete_preset_row(LIST, "Proofs");
    assert_eq!((listed(&panel).join(", "), picked(&panel.app())), ("BETA, Gamma".into(), "Gamma".into()));
    assert_eq!(doc_sets(&panel.app()).len(), 3, "the document waits for OK");
    // OK files its answer, which the next frame's pump runs.
    let ctx = panel.app().ui_ctx.clone().unwrap();
    panel.app().dialogs().unwrap().with(|h| h.confirm::<KinsokuDialog>(&ctx));
    panel.frame();
    assert_eq!(doc_sets(&panel.app()).iter().map(|s| s.name.clone()).collect::<Vec<_>>(), ["BETA", "Gamma"]);
    assert_eq!(steps(&panel.app()), undo + 1);
}

/// The name prompt renames the set it was opened for after the open list renames that set and gives its old name to
/// another one, and no set once the list deletes it.
#[test]
fn the_set_name_prompt_keeps_its_set_while_the_open_list_renames() {
    use crate::tests::panel_harness::Panel;

    const LIST: &str = "Kinsoku Set";
    let mut app = app();
    let sets: Vec<Value> = ["Alpha", "Beta"].iter().map(|name| json!({"name": name, "cannotStart": "", "cannotEnd": ""})).collect();
    app.run(COMMAND, json!({"sets": sets})).unwrap();
    let mut panel = Panel::new(app, crate::tests::picks::dialogs);
    panel.room(egui::vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    let listed = |panel: &Panel| {
        dialog(&panel.app(), |d| (listed_sets(&d.sets).map(|s| name_of(s).to_owned()).collect::<Vec<_>>().join(", "), d.problem.clone()))
    };
    panel.prompt_preset_name(LIST);
    panel.rename_preset_row(LIST, "Alpha", "Proofs");
    panel.rename_preset_row(LIST, "Beta", "Alpha");
    panel.close_preset_list("Alpha");
    panel.type_into("Name", "Kept");
    assert_eq!(listed(&panel), ("Kept, Alpha".into(), None), "the set first named Alpha");

    panel.prompt_preset_name(LIST);
    panel.delete_preset_row(LIST, "Kept");
    panel.rename_preset_row(LIST, "Alpha", "Kept");
    panel.close_preset_list("Kept");
    panel.type_into("Name", "Lost");
    assert_eq!(listed(&panel), ("Kept".into(), Some("no such Kinsoku set".into())), "the set of the prompt is gone");
}

/// While two sets have one name, which the `name` field takes and OK refuses, each row of the Kinsoku Set list still
/// stands for its own set.
#[test]
fn a_row_of_the_set_list_stands_for_its_set_while_two_sets_have_one_name() {
    let mut app = app();
    let sets: Vec<Value> = [("Alpha", "、"), ("Beta", "。")].iter().map(|(name, start)| json!({"name": name, "cannotStart": start})).collect();
    app.run(COMMAND, json!({"sets": sets})).unwrap();
    open(&mut app).unwrap();
    let second = dialog(&app, |d| {
        d.list_keys();
        d.keys.keys().nth(1).unwrap()
    });
    set(&app, "selected", json!(1));
    set(&app, "name", json!("Alpha"));
    dialog(&app, |d| {
        let i = d.set_at(second)?;
        d.delete(i)
    })
    .unwrap();
    assert_eq!(dialog(&app, |d| (d.list().len(), d.cats[0].clone())), (1, "、".into()), "the first set stays");
}

/// Of two sets with one name, the one left after the first is deleted keeps its own key, so a prompt opened for it still
/// finds it, and a prompt opened for the deleted one is refused.
#[test]
fn a_set_keeps_its_key_when_another_of_the_same_name_is_deleted() {
    let mut app = app();
    let sets: Vec<Value> = [("Alpha", "、"), ("Beta", "。")].iter().map(|(name, start)| json!({"name": name, "cannotStart": start})).collect();
    app.run(COMMAND, json!({"sets": sets})).unwrap();
    open(&mut app).unwrap();
    set(&app, "selected", json!(1));
    set(&app, "name", json!("Alpha"));
    dialog(&app, |d| {
        let [first, second] = d.keys.keys().collect::<Vec<_>>()[..] else { panic!("a key each") };
        d.delete(0).unwrap();
        assert_eq!(d.set_at(second), Ok(0), "the second set is left");
        assert_eq!(d.set_at(first), Err("no such Kinsoku set".into()), "the first set is gone");
        assert_eq!(d.cats[0], "。");
    });
}

#[test]
fn empty_kinsoku_list_shows_none_in_the_preset_picker() {
    let mut fixture = craft::ui::testing::Fixture::new(|ui| crate::dialogs::host::window_dialogs(ui.ctx()).with(|host| host.run(ui)));
    fixture.room(egui::vec2(800.0, 600.0));
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.ui_ctx = Some(fixture.ctx().clone());
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    open(&mut app).unwrap();
    fixture.settle();

    let picker = fixture.by_label("Kinsoku Set").expect("Kinsoku Set picker");
    assert_eq!(fixture.tree().value_of(picker.node), Some("None"));
    assert!(picked(&app).is_empty(), "the caption does not select a set");
}

/// Type › Kinsoku Shori Settings… opens on the document's sets; New adds one based on Hard, its
/// categories edited in their fields and Add putting in a character by its code point; nothing
/// changes until OK, which sets them as one undo step; Cancel leaves them.
#[test]
fn kinsoku_sets_change_on_ok_as_one_undo_step() {
    let mut app = app();
    crate::menus::invoke(&mut app, COMMAND, json!({}));
    assert!(is_open(&app));
    dialog(&app, |d| d.create("Kinsoku Set 1")).unwrap();
    assert_eq!(picked(&app), "Kinsoku Set 1");
    assert!(dialog(&app, |d| d.cats[0].contains('ー')), "based on Hard");
    set(&app, "name", json!("UI Tight"));
    set(&app, "cannotEnd", json!("「 （"));
    set(&app, "inseparable", json!("あい  ——"));
    set(&app, "code", json!("U+FF5D"));
    set(&app, "into", json!("cannotEnd"));
    dialog(&app, |d| d.add_code()).unwrap();
    assert_eq!(dialog(&app, |d| d.cats[1].clone()), "「 （｝");
    assert!(doc_sets(&app).is_empty());
    let before = steps(&app);
    pump(&mut app);
    assert!(!is_open(&app));
    let sets = doc_sets(&app);
    assert_eq!(sets.len(), 1);
    assert_eq!((sets[0].name.as_str(), sets[0].cannot_end.clone()), ("UI Tight", vec!['「', '（', '｝']));
    assert_eq!(sets[0].inseparable, ["——", "あい"]);
    assert_eq!(steps(&app), before + 1);
    // OK with nothing changed adds no step; Cancel leaves the sets.
    open(&mut app).unwrap();
    pump(&mut app);
    assert_eq!(steps(&app), before + 1);
    open(&mut app).unwrap();
    delete(&app, "UI Tight");
    cancel(&app);
    assert_eq!(doc_sets(&app).len(), 1);
    // Renamed in the dialog, the set keeps its paragraphs; Delete and OK takes it out.
    let id = app.run("text.create", json!({"x": 10, "y": 50, "text": "あいう"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("text.setFormat", json!({"kinsoku": "UI Tight"})).unwrap();
    open(&mut app).unwrap();
    set(&app, "name", json!("UI Strict"));
    pump(&mut app);
    let para = |app: &VectorcraftApp| match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.para_at(0).clone(),
        _ => panic!("not text"),
    };
    assert_eq!(para(&app).kinsoku_name(), "UI Strict");
    open(&mut app).unwrap();
    delete(&app, "UI Strict");
    assert_eq!(picked(&app), "");
    pump(&mut app);
    assert!(doc_sets(&app).is_empty());
    assert_eq!(para(&app).kinsoku_name(), "Hard");
}

/// New is based on the choice in Based on, the dialog's own sets included, and takes the next free
/// name; a name two sets share, a built-in name or one left empty is refused in the name prompt, and
/// one that reaches OK keeps the dialog open and changes nothing.
#[test]
fn shared_reserved_or_empty_names_keep_the_dialog_open() {
    let mut app = app();
    open(&mut app).unwrap();
    set(&app, "base", json!("none"));
    dialog(&app, |d| d.create("Kinsoku Set 1")).unwrap();
    assert_eq!(dialog(&app, |d| d.cats[0].clone()), "");
    set(&app, "cannotStart", json!("ゝ"));
    set(&app, "base", json!("Kinsoku Set 1"));
    let next = dialog(&app, |d| new_name(&d.list(), &d.opened));
    dialog(&app, |d| d.create(&next)).unwrap();
    assert_eq!((picked(&app), dialog(&app, |d| d.cats[0].clone())), ("Kinsoku Set 2".to_string(), "ゝ".to_string()));
    for bad in ["kinsoku set 1", "  ", "Soft"] {
        assert!(dialog(&app, |d| name_problem(&d.list(), bad)).is_some(), "{bad:?}");
        set(&app, "name", json!(bad));
        pump(&mut app);
        assert!(is_open(&app), "{bad:?}");
        assert!(doc_sets(&app).is_empty());
    }
    set(&app, "name", json!("UI Loose"));
    pump(&mut app);
    assert!(!is_open(&app));
    assert_eq!(doc_sets(&app).iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["Kinsoku Set 1", "UI Loose"]);
}

/// Based on follows a set of the dialog through a rename, so New starts from that set's
/// characters as edited, not from the document's copy under its old name.
#[test]
fn based_on_follows_a_renamed_set() {
    let mut app = app();
    app.run("type.kinsokuSets.set", json!({"sets": [{"name": "Doc Set", "cannotStart": "ゝ"}]})).unwrap();
    open(&mut app).unwrap();
    set(&app, "base", json!("Doc Set"));
    set(&app, "cannotStart", json!("ゞ"));
    set(&app, "name", json!("Renamed"));
    assert_eq!(dialog(&app, |d| d.base.clone()), "Renamed");
    dialog(&app, |d| d.create("Kinsoku Set 1")).unwrap();
    assert_eq!((picked(&app), dialog(&app, |d| d.cats[0].clone())), ("Kinsoku Set 1".to_string(), "ゞ".to_string()));
}

/// Delete then New does not give the new set the deleted set's name, so on OK the deleted set's
/// paragraphs take Hard rather than the new set's characters.
#[test]
fn new_after_delete_does_not_take_the_deleted_name() {
    let mut app = app();
    app.run("type.kinsokuSets.set", json!({"sets": [{"name": "Kinsoku Set 1", "cannotStart": "ゝ"}]})).unwrap();
    let id = app.run("text.create", json!({"x": 10, "y": 50, "text": "あいう"})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run("text.setFormat", json!({"kinsoku": "Kinsoku Set 1"})).unwrap();
    open(&mut app).unwrap();
    delete(&app, "Kinsoku Set 1");
    set(&app, "base", json!("none"));
    let next = dialog(&app, |d| new_name(&d.list(), &d.opened));
    assert_eq!(next, "Kinsoku Set 2");
    dialog(&app, |d| d.create(&next)).unwrap();
    pump(&mut app);
    assert_eq!(doc_sets(&app).iter().map(|k| k.name.as_str()).collect::<Vec<_>>(), ["Kinsoku Set 2"]);
    let para = match &app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().kind {
        vectorcraft_doc::NodeKind::Text(t) => t.para_at(0).clone(),
        _ => panic!("not text"),
    };
    assert_eq!(para.kinsoku_name(), "Hard");
}

/// OK sets the sets of the document the dialog opened on, also when another document became the
/// active one while it was open; with that document closed, OK closes the dialog and changes no
/// document's sets.
#[test]
fn ok_sets_the_document_the_dialog_opened_on() {
    let mut app = app();
    let first = app.session.active().unwrap().uid;
    app.run("type.kinsokuSets.set", json!({ "sets": [{"name": "First", "cannotStart": "ゝ"}] })).unwrap();
    open(&mut app).unwrap();
    assert!(dialog(&app, |d| d.set_json_field(&crate::testing::ui_context(), "__doc", json!(1))).is_err(), "automation cannot change the document");
    set(&app, "name", json!("Soft"));
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let other = app.session.active().unwrap().uid;
    assert_ne!(other, first);
    // A name OK refuses keeps the dialog open on its document, now the active one.
    pump(&mut app);
    assert!(is_open(&app));
    assert_eq!(app.session.active().unwrap().uid, first);
    assert_eq!(doc_sets(&app)[0].name, "First");
    app.run("document.activate", json!({ "index": app.session.documents().iter().position(|d| d.uid == other).unwrap() })).unwrap();
    set(&app, "name", json!("Kinsoku Set 1"));
    pump(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.session.active().unwrap().uid, first);
    assert_eq!(doc_sets(&app)[0].name, "Kinsoku Set 1");
    let second = app.session.documents().iter().find(|d| d.uid != first).unwrap();
    assert!(second.doc.kinsoku_sets.is_empty(), "the other document keeps its sets");

    // New skips the names of the dialog's document's sets, not of the active document's.
    open(&mut app).unwrap();
    delete(&app, "Kinsoku Set 1");
    app.run("document.activate", json!({ "index": app.session.documents().iter().position(|d| d.uid == other).unwrap() })).unwrap();
    let next = dialog(&app, |d| new_name(&d.list(), &d.opened));
    assert_eq!(next, "Kinsoku Set 2");
    dialog(&app, |d| d.create(&next)).unwrap();
    let i = app.session.documents().iter().position(|d| d.uid == first).unwrap();
    app.session.execute("file.close", &json!({ "index": i })).unwrap();
    pump(&mut app);
    assert!(!is_open(&app));
    assert!(app.session.documents().iter().all(|d| d.doc.kinsoku_sets.is_empty()));
}

#[test]
fn old_ok_keeps_restored_kinsoku_rules_and_the_current_tab() {
    let mut app = app();
    app.run("type.kinsokuSets.set", json!({"sets": [{"name": "Custom", "cannotStart": "ゝ"}]})).unwrap();
    let file = std::env::temp_dir().join(format!("vectorcraft-kinsoku-revert-{}.vectorcraft", std::process::id()));
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|err| err.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|err| err.to_string())));
    app.run("file.saveAs", json!({"path": file.to_string_lossy()})).unwrap();
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);

    app.run("type.kinsokuSets.set", json!({"sets": [{"name": "Custom", "cannotStart": "ゞ"}]})).unwrap();
    open(&mut app).unwrap();
    set(&app, "cannotStart", json!("ー"));
    app.run("file.revert", json!({"confirmed": true})).unwrap();
    let _ = std::fs::remove_file(file);
    let st = app.session.active().unwrap();
    assert_eq!((st.uid, st.reverts), (uid, reverts + 1));
    assert_eq!(doc_sets(&app)[0].cannot_start, ['ゝ']);
    let undo = steps(&app);
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let other = app.session.active().unwrap().uid;
    assert_ne!(uid, other);

    pump(&mut app);
    let restored = app.session.documents().iter().find(|st| st.uid == uid).unwrap();
    assert_eq!(restored.doc.kinsoku_sets[0].cannot_start, ['ゝ'], "an old OK must keep the saved line-breaking rule");
    assert_eq!(restored.history.undo.len(), undo);
    assert_eq!(app.session.active().unwrap().uid, other, "a stale OK does not activate the original tab");
    assert!(is_open(&app));
    dialog(&app, |d| assert_eq!(d.problem.as_deref(), Some("The document was reverted. Reopen this dialog to continue.")));
    cancel(&app);

    assert!(app.session.set_active(0));
    open(&mut app).unwrap();
    set(&app, "cannotStart", json!("ー"));
    pump(&mut app);
    assert!(!is_open(&app));
    assert_eq!(doc_sets(&app)[0].cannot_start, ['ー'], "a fresh draft can edit the restored rule");
}

/// OK keeps a set the document gained while the dialog was open, after the dialog's sets, and a
/// set deleted in the dialog stays deleted. A `sets` field that is not a list of sets keeps the
/// dialog open and leaves the document's sets as they are, and New refuses to start from it.
#[test]
fn ok_keeps_sets_added_while_open_and_refuses_malformed_sets() {
    let mut app = app();
    app.run("type.kinsokuSets.set", json!({ "sets": [{"name": "First", "cannotStart": "ゝ"}] })).unwrap();
    open(&mut app).unwrap();
    let both = json!([{"name": "First", "cannotStart": "ゝ"}, {"name": "Later", "cannotStart": "ー"}]);
    app.run("type.kinsokuSets.set", json!({ "sets": both })).unwrap();
    set(&app, "cannotStart", json!("ゞ"));
    pump(&mut app);
    let sets = doc_sets(&app);
    let named = sets.iter().map(|k| (k.name.as_str(), k.cannot_start.clone())).collect::<Vec<_>>();
    assert_eq!(named, [("First", vec!['ゞ']), ("Later", vec!['ー'])]);
    open(&mut app).unwrap();
    delete(&app, "First");
    pump(&mut app);
    let names = |app: &VectorcraftApp| doc_sets(app).iter().map(|k| k.name.clone()).collect::<Vec<_>>();
    assert_eq!(names(&app), ["Later"]);
    for bad in [Value::Null, json!({}), json!("Later"), json!([1]), json!([{"name": "Later", "cannotStart": "ー"}, 1])] {
        open(&mut app).unwrap();
        set(&app, "sets", bad.clone());
        assert!(dialog(&app, |d| d.create("New one")).is_err(), "{bad}");
        assert_eq!(dialog(&app, |d| d.sets.clone()), bad, "New keeps {bad} as it is");
        pump(&mut app);
        assert!(is_open(&app), "{bad}");
        assert_eq!(names(&app), ["Later"], "{bad}");
    }
}

/// OK does not write over a set that was changed, renamed, moved or deleted in the document while the dialog was open,
/// also from another tab. Once the document has its sets back, the same draft is accepted.
#[test]
fn ok_refuses_sets_the_document_changed_while_the_dialog_was_open() {
    let first = json!({"name": "First", "cannotStart": "ゝ"});
    let second = json!({"name": "Second", "cannotStart": "ー"});
    for (change, sets) in [
        ("changed", json!([{"name": "First", "cannotStart": "ゞ"}, second])),
        ("renamed", json!([{"name": "Third", "from": "First", "cannotStart": "ゝ"}, second])),
        ("moved", json!([second, first])),
        ("deleted", json!([second])),
    ] {
        let mut app = app();
        app.run(COMMAND, json!({ "sets": [first, second] })).unwrap();
        let opened = doc_sets(&app);
        let uid = app.session.active().unwrap().uid;
        open(&mut app).unwrap();
        set(&app, "cannotStart", json!("々"));
        app.run(COMMAND, json!({ "sets": sets })).unwrap();
        let (outside, undo) = (doc_sets(&app), steps(&app));
        assert_ne!(outside, opened, "{change}");
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        let front = app.session.active().unwrap().uid;
        pump(&mut app);
        assert!(is_open(&app), "{change}");
        dialog(&app, |d| assert_eq!(d.problem.as_deref(), Some(SETS_CHANGED), "{change}"));
        assert_eq!(app.session.active().unwrap().uid, front, "{change}: no other tab comes forward");
        let index = app.session.documents().iter().position(|st| st.uid == uid).unwrap();
        app.run("document.activate", json!({ "index": index })).unwrap();
        assert_eq!((doc_sets(&app), steps(&app)), (outside, undo), "{change}");

        app.run("edit.undo", json!({})).unwrap();
        assert_eq!(doc_sets(&app), opened, "{change}");
        pump(&mut app);
        assert!(!is_open(&app), "{change}");
        let sets = doc_sets(&app);
        let named = sets.iter().map(|k| (k.name.as_str(), k.cannot_start.clone())).collect::<Vec<_>>();
        assert_eq!(named, [("First", vec!['々']), ("Second", vec!['ー'])], "{change}");
    }
}

/// Add takes a code point as U+XXXX, u+xxxx or bare hexadecimal, and never a control or space
/// character or a value that is no character.
#[test]
fn add_reads_unicode_code_points() {
    assert_eq!(code_char("U+3001"), Some('、'));
    assert_eq!(code_char(" u+ff5d "), Some('｝'));
    assert_eq!(code_char("300c"), Some('「'));
    for bad in ["", "U+", "U+0007", "U+0020", "U+D800", "U+110000", "zz"] {
        assert_eq!(code_char(bad), None, "{bad:?}");
    }
}
