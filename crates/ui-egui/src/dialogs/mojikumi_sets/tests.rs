use MojikumiClass::{ClosingBracket, Comma, FullStop, Hiragana, Ideographic, Katakana, LineEnd, MiddleDot, OpeningBracket, WordSpace};
use craft::ui::contract::Role;
use egui::{Key, Modifiers, vec2};
use vectorcraft_doc::{NodeId, NodeKind};
use vectorcraft_engine::Session;

use super::*;
use crate::testing::panel_harness::Panel;
use crate::tests::picks::{poll, scripted};

/// An app with one document that has the custom set "Editorial", based on Line-end Punctuation Half Width.
fn app() -> VectorcraftApp {
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.run("file.new", json!({"width": 400, "height": 400})).unwrap();
    app.run(COMMAND, json!({"sets": [{"name": "Editorial", "base": "lineEndHalf"}]})).unwrap();
    app
}

/// Runs `f` on the open dialog.
fn dialog<R>(app: &VectorcraftApp, f: impl FnOnce(&mut MojikumiDialog) -> R) -> R {
    app.dialogs().unwrap().with(|host| f(host.get_mut::<MojikumiDialog>().expect("Mojikumi Settings open")))
}

fn is_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|host| host.get::<MojikumiDialog>().is_some())
}

/// OK as the button does it, then the frames that run the command and close an accepted OK.
fn ok(app: &mut VectorcraftApp) {
    crate::dialogs::tests::confirm(app);
}

fn doc_sets(app: &VectorcraftApp) -> Vec<MojikumiSet> {
    app.session.active().unwrap().doc.mojikumi_sets.to_vec()
}

fn steps(app: &VectorcraftApp) -> usize {
    app.session.active().unwrap().history.undo.len()
}

fn type_rule(dialog: &mut MojikumiDialog, rule: [f64; 4]) {
    dialog.rule = rule.map(Some);
    dialog.rule_edited();
}

fn row(before: MojikumiClass, after: MojikumiClass) -> Pairs {
    Pairs::new(Side::One(before), Side::One(after))
}

fn draw_dialog(app: &mut VectorcraftApp, ui: &mut Ui) {
    if let Some(host) = app.dialogs() {
        host.with(|host| host.run(ui));
    }
    crate::dialogs::host::pump(app, ui.ctx());
}

#[test]
fn type_menu_shows_mojikumi_settings_with_east_asian_options() {
    fn draw_menu(app: &mut VectorcraftApp, ui: &mut Ui) {
        crate::menus::model::refresh(app, ui.ctx());
        craft::menu::MenuBarUi::new(&app.menus.laid).show(ui);
    }

    for shown in [true, false] {
        let mut app = app();
        app.session.prefs.show_east_asian_options = shown;
        let mut menu = Panel::new(app, draw_menu);
        menu.room(vec2(900.0, 1000.0));
        menu.click("Type");
        assert_eq!(menu.shows_role(tl!("Mojikumi Settings…"), Role::MENU_ITEM), shown);
    }
}

/// Automation opens the dialogs of the Type menu that edit the document's own fonts and sets as their items do.
#[test]
fn automation_opens_the_dialogs_that_edit_the_documents_sets() {
    for (command, key) in [
        (COMMAND, COMMAND),
        (crate::dialogs::kinsoku_sets::COMMAND, crate::dialogs::kinsoku_sets::COMMAND),
        (crate::dialogs::composite_fonts::COMMAND, crate::dialogs::composite_fonts::KIND),
    ] {
        let mut app = app();
        app.run("ui.menuDialog", json!({"command": command})).unwrap();
        let opened = app.dialogs().unwrap().with(|host| host.open_dialogs()).pop().unwrap();
        assert_eq!(opened.key.as_deref(), Some(key));
    }
}

/// The Type menu's item opens the dialog. A renamed set with new spacing reaches the paragraph that uses it on OK, and
/// one Undo takes both back.
#[test]
fn ok_gives_paragraphs_the_edited_set_in_one_undo_step() {
    let mut app = app();
    let id = app.run("text.create", json!({"text": "本文", "x": 40, "y": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"id": id, "mojikumi": "Editorial"})).unwrap();
    let undo = steps(&app);
    let used = |app: &VectorcraftApp| {
        let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
        text.para.mojikumi_set.clone().unwrap()
    };
    crate::menus::invoke(&mut app, COMMAND, json!({}));
    dialog(&app, |dialog| {
        dialog.rename(0, "Book").unwrap();
        dialog.pick_row(row(ClosingBracket, LineEnd)).unwrap();
        type_rule(dialog, [15.2, 25.0, 40.0, 2.0]);
    });
    assert_eq!(used(&app).name, "Editorial", "nothing changes before OK");

    ok(&mut app);
    assert!(!is_open(&app));
    let updated = used(&app);
    assert_eq!(updated.name, "Book");
    assert_eq!(updated.spacing(ClosingBracket, LineEnd), MojikumiSpacing::new(152, 250, 400, 2));
    assert_eq!(steps(&app), undo + 1);
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(used(&app).name, "Editorial");
    assert_eq!(used(&app).spacing(ClosingBracket, LineEnd), None);
}

/// Export… writes the picked set as the dialog shows it, and Import… adds it to the dialog under a free name. The
/// document has it once OK is clicked, in one undo step.
#[test]
fn a_set_goes_through_an_mjk_file_and_reaches_the_document_on_ok() {
    let dir = vectorcraft_testkit::TempDir::new("mojikumi-dialog-files");
    let file = dir.join("Editorial.mjk").to_string_lossy().into_owned();
    let mut app = app();
    let picker = scripted(&mut app);
    let mut panel = Panel::new(app, draw_dialog);
    panel.room(vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    let undo = steps(&panel.app());
    dialog(&panel.app(), |dialog| type_rule(dialog, [10.0, 20.0, 30.0, 1.0]));
    panel.frame();
    panel.click_role("Export…", Role::BUTTON);
    panel.frame();
    picker.answer_saved(&file, None);
    let ctx = panel.app().ui_ctx.clone().unwrap();
    poll(&mut panel.app(), &ctx);
    assert_eq!(panel.app().ui.status, "Exported Editorial.mjk");
    // The file service holds what it saved; Import… reads the file from disk.
    std::fs::write(&file, picker.file(&file).unwrap()).unwrap();

    // The set has changed since, so the one of the file is a second set, picked now.
    dialog(&panel.app(), |dialog| type_rule(dialog, [10.0, 20.0, 40.0, 1.0]));
    panel.frame();
    panel.click_role("Import…", Role::BUTTON);
    panel.frame();
    picker.answer(&[file.as_str()]);
    poll(&mut panel.app(), &ctx);
    dialog(&panel.app(), |dialog| {
        assert_eq!(dialog.drafts.iter().map(|draft| draft.set.name.as_str()).collect::<Vec<_>>(), ["Editorial", "Editorial 2"]);
        assert_eq!((dialog.selected, dialog.rule), (1, [10.0, 20.0, 30.0, 1.0].map(Some)));
    });
    let added = doc_sets(&panel.app()).len();
    assert_eq!((added, steps(&panel.app())), (1, undo));

    // Its unchanged file adds nothing more, also when it has the name of the copy.
    let copy = dialog(&panel.app(), |dialog| file_bytes(std::slice::from_ref(&dialog.drafts[1].set)).unwrap().0);
    panel.click_role("Import…", Role::BUTTON);
    panel.frame();
    picker.answer_contents(&[("copy.mjk", &copy)]);
    poll(&mut panel.app(), &ctx);
    dialog(&panel.app(), |dialog| assert_eq!((dialog.drafts.len(), dialog.selected), (2, 1)));

    ok(&mut panel.app());
    let sets = doc_sets(&panel.app());
    assert_eq!(sets.iter().map(|set| set.name.as_str()).collect::<Vec<_>>(), ["Editorial", "Editorial 2"]);
    assert_eq!(sets[1].spacing(ClosingBracket, LineEnd), MojikumiSpacing::new(100, 200, 300, 1));
    assert_eq!(steps(&panel.app()), undo + 1);
}

/// A file that can't be read, a canceled file dialog and a file picked for a dialog that closed change no set. The
/// dialog says why it did not take the file.
#[test]
fn a_refused_or_late_mjk_file_leaves_the_sets_alone() {
    let mut app = app();
    let picker = scripted(&mut app);
    let ctx = app.ui_ctx.clone().unwrap();
    let import = |app: &mut VectorcraftApp| {
        dialog(app, |dialog| dialog.file = Some(FileAsk::Import));
        pump(app, &ctx);
    };
    open(&mut app).unwrap();
    let before = dialog(&app, |dialog| dialog.drafts.clone());
    for (bytes, why) in [(b"{}".to_vec(), "not an .mjk file"), (vec![b' '; MAX_FILE_BYTES + 1], "larger than 4 MB")] {
        import(&mut app);
        picker.answer_contents(&[("sets.mjk", &bytes)]);
        poll(&mut app, &ctx);
        dialog(&app, |dialog| {
            assert!(dialog.problem.as_ref().is_some_and(|problem| problem.contains(why)), "{:?}", dialog.problem);
            assert_eq!(dialog.drafts, before);
        });
    }
    import(&mut app);
    picker.fail("sets.mjk is too large");
    poll(&mut app, &ctx);
    dialog(&app, |dialog| {
        assert_eq!(dialog.problem.as_deref(), Some("sets.mjk is too large"));
        assert_eq!(dialog.drafts, before);
    });
    import(&mut app);
    picker.cancel();
    poll(&mut app, &ctx);
    assert_eq!(dialog(&app, |dialog| dialog.drafts.clone()), before);

    import(&mut app);
    app.dialogs().unwrap().with(|host| host.cancel::<MojikumiDialog>(&ctx));
    open(&mut app).unwrap();
    let set = MojikumiSet::new("Late".into(), Mojikumi::YakumonoHankaku);
    picker.answer_contents(&[("late.mjk", &file_bytes(&[set]).unwrap().0)]);
    poll(&mut app, &ctx);
    assert_eq!(dialog(&app, |dialog| dialog.drafts.clone()), before);
}

/// File › Open adds the sets of an `.mjk` file to the document once, and says when there is nothing new or the file is
/// too large.
#[test]
fn opening_an_mjk_file_adds_its_sets_once() {
    let dir = vectorcraft_testkit::TempDir::new("mojikumi-open");
    let path = |name: &str| dir.join(name).to_string_lossy().into_owned();
    let (good, large) = (path("good.mjk"), path("large.mjk"));
    std::fs::write(&good, file_bytes(&[MojikumiSet::new("Book".into(), Mojikumi::None)]).unwrap().0).unwrap();
    std::fs::write(&large, vec![b' '; MAX_FILE_BYTES + 1]).unwrap();
    let mut app = app();
    for status in ["Imported Mojikumi sets: Book", "No new Mojikumi sets"] {
        crate::io::open_path(&mut app, &good).unwrap();
        assert_eq!((app.ui.status.as_str(), doc_sets(&app).len()), (status, 2));
    }
    assert!(crate::io::open_path(&mut app, &large).unwrap_err().contains("larger than 4 MB"));
    assert_eq!(doc_sets(&app).len(), 2);
}

#[test]
fn opening_oversized_mjk_bytes_leaves_the_sets_alone() {
    let mut app = app();
    let (before, undo) = (doc_sets(&app), steps(&app));
    let bytes = vec![b' '; MAX_FILE_BYTES + 1];
    let error = crate::io::open_bytes(&mut app, "large.mjk", &bytes, None).unwrap_err();
    assert_eq!(error, "the file is larger than 4 MB");
    assert_eq!((doc_sets(&app), steps(&app)), (before, undo));
}

/// A name of the document stays taken until OK, sets past the limit are refused as a whole, and spacing still being
/// typed is not dropped.
#[test]
fn loaded_sets_keep_to_the_names_and_the_limit_of_the_dialog() {
    let mut app = app();
    open(&mut app).unwrap();
    let named = |name: &str| MojikumiSet::new(name.into(), Mojikumi::YakumonoHankaku);
    dialog(&app, |dialog| {
        dialog.delete(0).unwrap();
        // The second time both sets are there, one of them with the number it got.
        for _ in 0..2 {
            dialog.load(&[named("Editorial"), named("Other")], &["Other: a note".to_owned()]).unwrap();
            assert_eq!(dialog.drafts.iter().map(|draft| draft.set.name.as_str()).collect::<Vec<_>>(), ["Editorial 2", "Other"]);
            assert_eq!((dialog.selected, dialog.note.as_deref()), (1, Some("Other: a note")));
        }
        let before = dialog.drafts.clone();
        let many: Vec<_> = (0..KINSOKU_SETS_MAX - 1).map(|i| named(&format!("Set {i}"))).collect();
        assert!(dialog.load(&many, &[]).is_err());
        dialog.rule = [None, Some(1.0), None, None];
        dialog.rule_edited();
        assert!(dialog.load(&[named("Third")], &[]).is_err());
        assert_eq!(dialog.drafts, before);
    });
}

/// OK without a change records no undo step.
#[test]
fn ok_without_a_change_records_nothing() {
    let mut app = app();
    let undo = steps(&app);
    open(&mut app).unwrap();
    ok(&mut app);
    assert!(!is_open(&app));
    assert_eq!(steps(&app), undo);
}

/// A row starts from the preset's spacing, gives each of its pairs what is typed, is blank once its pairs differ, and
/// goes back to the preset.
#[test]
fn a_row_edits_its_pairs_together() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        let after_comma = Pairs::new(Side::One(Comma), Side::Text);
        dialog.drafts[0].set.base = Mojikumi::BetaGumi;
        dialog.pick_row(after_comma).unwrap();
        let preset = Mojikumi::BetaGumi.pair_spacing(Comma, Hiragana).unwrap();
        assert_eq!(dialog.rule, values(preset).map(Some));

        type_rule(dialog, [10.0, 20.0, 30.0, 1.0]);
        let typed = MojikumiSpacing::new(100, 200, 300, 1);
        assert_eq!([Hiragana, Katakana, Ideographic].map(|after| dialog.drafts[0].set.spacing(Comma, after)), [typed; 3]);
        assert_eq!(dialog.drafts[0].set.spacing(Comma, OpeningBracket), None, "a pair of another row");
        assert_eq!(after_comma.spacing(&dialog.drafts[0].set), typed);

        dialog.drafts[0].set.set_spacing(Comma, Katakana, preset);
        dialog.load_rule();
        assert_eq!(dialog.rule, [None; 4], "the pairs differ");

        dialog.use_preset();
        assert_eq!(dialog.drafts[0].set.pairs().count(), 0);
        assert_eq!(dialog.rule, values(preset).map(Some));
    });
}

/// Fields typed back to the values they started from leave the set as it was, so its pairs still follow the preset.
#[test]
fn an_edit_that_is_taken_back_adds_no_rule() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        dialog.drafts[0].set.base = Mojikumi::BetaGumi;
        dialog.pick_row(Pairs::new(Side::One(Comma), Side::Text)).unwrap();
        let before = (dialog.rule, dialog.drafts.clone());
        let start = dialog.rule.map(Option::unwrap);
        type_rule(dialog, [start[0], start[1], start[2] + 10.0, start[3]]);
        assert_ne!(dialog.drafts, before.1);
        type_rule(dialog, [start[0], start[2] + 10.0, start[2], start[3]]);
        assert_eq!(dialog.drafts, before.1, "a desired space above the maximum is not taken");
        type_rule(dialog, start);
        assert_eq!((dialog.rule, dialog.drafts.clone()), before);
        assert!(dialog.settle().is_ok());
    });
}

#[test]
fn changing_preset_keeps_pending_input_and_uses_the_new_baseline() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        let pair = row(Comma, OpeningBracket);
        dialog.set_preset(Mojikumi::BetaGumi);
        dialog.pick_row(pair).unwrap();
        let original = dialog.rule.map(Option::unwrap);
        let pending = [original[0], original[2] + 10.0, original[2], original[3]];
        type_rule(dialog, pending);
        dialog.set_preset(Mojikumi::TsumeGumi);
        assert_eq!(dialog.rule, pending.map(Some));
        assert!(dialog.settle().is_err());

        type_rule(dialog, original);
        assert_eq!(dialog.set().unwrap().spacing(Comma, OpeningBracket), Mojikumi::BetaGumi.pair_spacing(Comma, OpeningBracket));
    });
}

#[test]
fn fractional_priority_rounds_without_overriding_inherited_spacing() {
    let mut panel = Panel::new(app(), draw_dialog);
    panel.room(vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    dialog(&panel.app(), |dialog| {
        dialog.set_preset(Mojikumi::BetaGumi);
        dialog.pick_row(row(Comma, OpeningBracket)).unwrap();
    });
    panel.frame();
    panel.click_role("Priority", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("3.1");
    panel.key(Key::Tab, Modifiers::NONE);
    dialog(&panel.app(), |dialog| {
        assert_eq!(dialog.rule[3], Some(3.0));
        assert_eq!(dialog.set().unwrap().spacing(Comma, OpeningBracket), None);
    });
}

/// The middle dot's row stands for the pairs before and after it, and not for two dots in a row.
#[test]
fn a_two_way_row_edits_both_orders() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        dialog.pick_row(Pairs::both(Side::Other, Side::One(MiddleDot))).unwrap();
        type_rule(dialog, [0.0, 10.0, 20.0, 1.0]);
        let set = &dialog.drafts[0].set;
        assert!(set.spacing(Hiragana, MiddleDot).is_some());
        assert_eq!(set.spacing(MiddleDot, Hiragana), set.spacing(Hiragana, MiddleDot));
        assert_eq!(set.spacing(MiddleDot, MiddleDot), None);
    });
}

/// A rule for a pair no row stands for has a row of its own, which stays to take another rule once that one is gone.
#[test]
fn a_rule_outside_the_table_gets_its_own_row() {
    let mut app = app();
    app.run(
        COMMAND,
        json!({"sets": [{"name": "Editorial", "base": "none", "rules": {"hiragana": {"wordSpace": {"minimum": 0, "desired": 50, "maximum": 100, "priority": 1}}}}]}),
    )
    .unwrap();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        let own = row(Hiragana, WordSpace);
        assert_eq!(dialog.rows.iter().filter(|row| **row == own).count(), 1);
        dialog.pick_row(own).unwrap();
        assert_eq!(dialog.rule, [0.0, 5.0, 10.0, 1.0].map(Some));
        dialog.use_preset();
        assert_eq!(dialog.drafts[0].set.spacing(Hiragana, WordSpace), None);
        assert!(dialog.rows.contains(&own));
        type_rule(dialog, [0.0, 10.0, 20.0, 1.0]);
        assert_eq!(dialog.drafts[0].set.spacing(Hiragana, WordSpace), MojikumiSpacing::new(0, 100, 200, 1));
    });
}

/// A desired space outside its range, and a blank field, are not taken: the row stays picked and OK keeps the dialog
/// open, with the document as it was. Use Preset Spacing drops what was typed.
#[test]
fn an_incomplete_or_inverted_rule_is_not_taken() {
    let mut app = app();
    let before = doc_sets(&app);
    open(&mut app).unwrap();
    for rule in [[50.0, 10.0, 75.0, 1.0].map(Some), [Some(10.0), None, Some(75.0), Some(1.0)]] {
        dialog(&app, |dialog| {
            let picked = dialog.row;
            dialog.rule = rule;
            dialog.rule_edited();
            assert!(dialog.pick_row(row(FullStop, LineEnd)).is_err());
            assert!(dialog.duplicate().is_err());
            assert_eq!((dialog.row, dialog.rule, dialog.drafts.len()), (picked, rule, 1));
        });
        ok(&mut app);
        assert!(is_open(&app));
        assert!(dialog(&app, |dialog| dialog.problem.is_some()));
        assert_eq!(doc_sets(&app), before);
    }
    dialog(&app, MojikumiDialog::use_preset);
    ok(&mut app);
    assert!(!is_open(&app));
    assert_eq!(doc_sets(&app), before);
}

/// OK replaces neither sets that changed while the dialog was open nor those of a document that was reverted since,
/// also from another tab.
#[test]
fn ok_refuses_a_document_that_changed_under_the_dialog() {
    let mut changed = app();
    open(&mut changed).unwrap();
    dialog(&changed, |dialog| dialog.rename(0, "Draft").unwrap());
    changed.run(COMMAND, json!({"sets": [{"name": "Editorial", "base": "yakumonoHankaku"}]})).unwrap();
    let undo = steps(&changed);
    ok(&mut changed);
    assert!(dialog(&changed, |dialog| dialog.problem.is_some()));
    assert_eq!(doc_sets(&changed), [MojikumiSet::new("Editorial".into(), Mojikumi::YakumonoHankaku)]);
    assert_eq!(steps(&changed), undo);

    let mut reverted = app();
    let source = reverted.session.active().unwrap().uid;
    open(&mut reverted).unwrap();
    dialog(&reverted, |dialog| dialog.rename(0, "Draft").unwrap());
    reverted.session.active_mut().unwrap().reverts += 1;
    reverted.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    let front = reverted.session.active().unwrap().uid;
    ok(&mut reverted);
    assert!(dialog(&reverted, |dialog| dialog.problem.is_some()));
    assert_eq!(reverted.session.active().unwrap().uid, front, "no other tab comes forward");
    let original = reverted.session.documents().iter().find(|doc| doc.uid == source).unwrap();
    assert_eq!(original.doc.mojikumi_sets[0].name, "Editorial");
}

#[test]
fn ok_applies_to_the_document_that_opened_the_dialog_from_another_tab() {
    let mut app = app();
    let source = app.session.active().unwrap().uid;
    open(&mut app).unwrap();
    dialog(&app, |dialog| dialog.rename(0, "Book").unwrap());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    app.run(COMMAND, json!({"sets": [{"name": "Editorial", "base": "lineEndHalf"}]})).unwrap();
    let other = app.session.active().unwrap().uid;
    let (before, undo) = (doc_sets(&app), steps(&app));
    assert_ne!(source, other);

    ok(&mut app);
    assert!(!is_open(&app));
    let documents = app.session.documents();
    let source = documents.iter().find(|doc| doc.uid == source).unwrap();
    let other = documents.iter().find(|doc| doc.uid == other).unwrap();
    assert_eq!(source.doc.mojikumi_sets[0].name, "Book");
    assert_eq!(other.doc.mojikumi_sets.as_slice(), before.as_slice());
    assert_eq!(other.history.undo.len(), undo);
}

#[test]
fn ok_closes_the_dialog_after_its_document_closes() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| dialog.rename(0, "Book").unwrap());
    app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
    assert!(app.session.close_document(0));
    assert!(is_open(&app));
    let before = (doc_sets(&app), steps(&app));

    ok(&mut app);
    assert!(!is_open(&app));
    assert_eq!(app.ui.status, "that document is no longer open");
    assert_eq!((doc_sets(&app), steps(&app)), before);
}

#[test]
fn ok_refuses_a_set_with_an_unknown_source() {
    let mut app = app();
    let before = (doc_sets(&app), steps(&app));
    open(&mut app).unwrap();
    let ctx = crate::testing::ui_context();
    dialog(&app, |dialog| {
        dialog.set_json_field(&ctx, "sets", json!([{"name": "Book", "base": "none", "from": "Missing"}])).unwrap();
    });

    ok(&mut app);
    assert!(is_open(&app));
    assert!(dialog(&app, |dialog| dialog.problem.as_deref().unwrap().contains("`from` must name an existing Mojikumi set")));
    assert_eq!((doc_sets(&app), steps(&app)), before);
}

/// A set given with its own name as an unknown `from` is refused on OK, and the list given again without `from` is taken.
#[test]
fn a_list_corrected_after_an_unknown_source_is_taken() {
    let mut app = app();
    let before = doc_sets(&app);
    open(&mut app).unwrap();
    let ctx = crate::testing::ui_context();
    dialog(&app, |dialog| {
        dialog.set_json_field(&ctx, "sets", json!([{"name": "Book", "base": "none", "from": "Book"}])).unwrap();
    });
    ok(&mut app);
    assert!(is_open(&app));
    assert_eq!(doc_sets(&app), before);

    dialog(&app, |dialog| {
        dialog.set_json_field(&ctx, "sets", json!([{"name": "Book", "base": "none"}])).unwrap();
        assert_eq!(dialog.drafts[0].from, None);
    });
    ok(&mut app);
    assert!(!is_open(&app));
    assert_eq!(doc_sets(&app), [MojikumiSet::new("Book".into(), Mojikumi::None)]);
}

#[test]
fn new_and_duplicate_preserve_the_list_and_selection_at_the_set_limit() {
    let mut app = app();
    let sets: Vec<_> = (0..KINSOKU_SETS_MAX).map(|i| json!({"name": format!("Set {i}"), "base": "none"})).collect();
    app.run(COMMAND, json!({"sets": sets})).unwrap();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        dialog.pick(1).unwrap();
        let before = dialog.drafts.clone();
        assert!(dialog.create("Extra").is_err());
        assert_eq!((&dialog.drafts, dialog.selected), (&before, 1));
        assert!(dialog.duplicate().is_err());
        assert_eq!((&dialog.drafts, dialog.selected), (&before, 1));
    });
}

#[test]
fn cancel_keeps_the_document_sets_and_undo_history() {
    let mut app = app();
    let before = (doc_sets(&app), steps(&app));
    open(&mut app).unwrap();
    dialog(&app, |dialog| dialog.rename(0, "Book").unwrap());

    assert!(crate::dialogs::tests::cancel(&mut app));
    assert!(!is_open(&app));
    assert_eq!((doc_sets(&app), steps(&app)), before);
}

/// New bases a set on a preset or on a set of the dialog, which Based On follows through a rename and leaves when the
/// set is deleted.
#[test]
fn new_starts_from_the_based_on_choice() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        type_rule(dialog, [10.0, 20.0, 30.0, 1.0]);
        let rule = dialog.drafts[0].set.spacing(ClosingBracket, LineEnd);
        assert!(rule.is_some());
        dialog.base = Base::Preset(Mojikumi::TsumeGumi);
        dialog.create("Tight").unwrap();
        assert_eq!(dialog.set(), Some(&MojikumiSet::new("Tight".into(), Mojikumi::TsumeGumi)));

        dialog.base = Base::Own(dialog.keys.key("Editorial").unwrap());
        dialog.rename(0, "Book").unwrap();
        assert_eq!(dialog.base_text(), "Book");
        dialog.create("Copy").unwrap();
        assert_eq!(dialog.set().unwrap().spacing(ClosingBracket, LineEnd), rule);
        assert_eq!(dialog.set().unwrap().base, Mojikumi::LineEndHalf);

        dialog.delete(0).unwrap();
        assert_eq!(dialog.base, Base::Preset(Mojikumi::None));
        assert_eq!(dialog.set().unwrap().name, "Copy", "the picked set stays picked");
    });
    ok(&mut app);
    assert_eq!(doc_sets(&app).iter().map(|set| set.name.clone()).collect::<Vec<_>>(), ["Tight", "Copy"]);
}

/// A document can have a set of its own under a preset's name. Automation reads and sets Based On to either of the two.
#[test]
fn based_on_tells_a_set_from_the_preset_of_its_name() {
    let mut app = app();
    let own = MojikumiSet::new("betaGumi".into(), Mojikumi::YakumonoHankaku);
    std::sync::Arc::make_mut(&mut app.session.doc_mut().unwrap().doc).mojikumi_sets.push(own);
    open(&mut app).unwrap();
    let ctx = crate::testing::ui_context();
    dialog(&app, |dialog| {
        dialog.set_json_field(&ctx, "base", json!("betaGumi")).unwrap();
        assert_eq!(dialog.base, Base::Preset(Mojikumi::BetaGumi));
        let own = Base::Own(dialog.keys.key("betaGumi").unwrap());
        dialog.base = own;
        let read = dialog.json_fields().unwrap()["base"].clone();
        dialog.base = Base::Preset(Mojikumi::None);
        dialog.set_json_field(&ctx, "base", read).unwrap();
        assert_eq!(dialog.base, own);
    });
}

/// A name of another set or of a preset is refused, and so is the name of a set of the document, renamed or deleted
/// here, for a new one: the paragraphs that use that set would take the new one.
#[test]
fn a_new_set_cannot_take_a_name_in_use() {
    let mut app = app();
    open(&mut app).unwrap();
    dialog(&app, |dialog| {
        let problem = |dialog: &MojikumiDialog, name: &str| name_problem(dialog.drafts.iter(), &dialog.opened, name);
        assert!(matches!(problem(dialog, " EDITORIAL "), Some(PresetError::NameTaken)));
        assert!(matches!(problem(dialog, "BetaGumi"), Some(PresetError::NameTaken)));
        assert!(matches!(problem(dialog, "  "), Some(PresetError::InvalidName)));
        assert!(problem(dialog, "Book").is_none());

        dialog.rename(0, "Book").unwrap();
        assert!(dialog.create("editorial").is_err());
        dialog.create("Tight").unwrap();
        assert!(dialog.rename(1, "Editorial").is_err());
        dialog.rename(0, "Editorial").unwrap();
        assert_eq!(dialog.drafts.iter().map(|draft| draft.set.name.as_str()).collect::<Vec<_>>(), ["Editorial", "Tight"]);
        dialog.delete(0).unwrap();
        assert!(dialog.create("Editorial").is_err());
    });
}

/// Automation reads the dialog's fields, sets them, and gets a refused batch back whole.
#[test]
fn automation_sets_the_fields_or_none_of_them() {
    let mut app = app();
    open(&mut app).unwrap();
    let ctx = crate::testing::ui_context();
    let sets = json!([
        {"name": "Editorial", "from": "Editorial", "base": "lineEndHalf"},
        {"name": "Tight", "base": "tsumeGumi", "rules": {"comma": {"lineEnd": {"minimum": 0, "desired": 50, "maximum": 100, "priority": 2}}}}
    ]);
    dialog(&app, |dialog| {
        for (field, value) in [("sets", sets.clone()), ("selected", json!(1)), ("name", json!("Tighter")), ("base", json!("Editorial"))] {
            dialog.set_json_field(&ctx, field, value).unwrap();
        }
    });
    // What the last import or export left out stays shown too.
    let shown = |app: &VectorcraftApp| dialog(app, |dialog| dialog.note.clone());
    dialog(&app, |dialog| dialog.note = Some("Tighter: a note".into()));
    let fields = dialog(&app, |dialog| dialog.json_fields().unwrap());
    assert_eq!((&fields["selected"], &fields["name"], &fields["base"]), (&json!(1), &json!("Tighter"), &json!("Editorial")));
    assert_eq!(fields["sets"][0], sets[0]);
    assert_eq!(fields["sets"][1]["rules"], sets[1]["rules"]);

    for refused in [
        ("sets", json!([{"name": "Odd", "base": "none", "spacing": 5}])),
        ("sets", json!("Tight")),
        ("sets", (0..=KINSOKU_SETS_MAX).map(|i| json!({"name": format!("Set {i}"), "base": "none"})).collect()),
        ("selected", json!(2)),
        ("base", json!("no such set")),
        ("nothing", json!(1)),
    ] {
        crate::dialogs::batch::refused_in::<MojikumiDialog>(&app, &[("name", json!("Other")), ("base", json!("tsumeGumi")), refused]);
        assert_eq!(dialog(&app, |dialog| dialog.json_fields().unwrap()), fields);
        assert_eq!(shown(&app).as_deref(), Some("Tighter: a note"));
    }
    ok(&mut app);
    assert_eq!(doc_sets(&app)[1].spacing(Comma, LineEnd), MojikumiSpacing::new(0, 50, 100, 2));
}

/// `sets` without `from` still stands for the document's sets by name, so a rename keeps the paragraphs that use one.
#[test]
fn a_set_given_without_its_source_keeps_its_users_through_a_rename() {
    let mut app = app();
    let id = app.run("text.create", json!({"text": "本文", "x": 40, "y": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"id": id, "mojikumi": "Editorial"})).unwrap();
    open(&mut app).unwrap();
    let ctx = crate::testing::ui_context();
    dialog(&app, |dialog| {
        dialog.set_json_field(&ctx, "sets", json!([{"name": "Editorial", "base": "none"}])).unwrap();
        dialog.set_json_field(&ctx, "name", json!("Book")).unwrap();
    });
    ok(&mut app);
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
    assert_eq!(text.para.mojikumi_set.as_deref(), Some(&MojikumiSet::new("Book".into(), Mojikumi::None)));
}

/// `sets` refuses a new set under the name of a set of the document that the dialog deleted or renamed, as New does, and
/// changes nothing. With `from`, the set stands for the document's one again.
#[test]
fn sets_cannot_give_a_new_set_the_name_of_a_deleted_or_renamed_one() {
    let mut app = app();
    let id = app.run("text.create", json!({"text": "本文", "x": 40, "y": 50})).unwrap()["id"].as_u64().unwrap();
    app.run("text.setFormat", json!({"id": id, "mojikumi": "Editorial"})).unwrap();
    open(&mut app).unwrap();
    let ctx = crate::testing::ui_context();
    let reused = json!([{"name": " EDITORIAL ", "base": "none"}]);
    let renamed = json!([{"name": "Book", "from": "Editorial", "base": "lineEndHalf"}]);
    let both = json!([{"name": "Editorial", "base": "none"}, {"name": "Book", "from": "Editorial", "base": "lineEndHalf"}]);
    let restored = json!([{"name": "Editorial", "from": "Editorial", "base": "tsumeGumi"}]);
    dialog(&app, |dialog| {
        assert!(dialog.set_json_field(&ctx, "sets", both).is_err());
        for before in [renamed, json!([])] {
            dialog.set_json_field(&ctx, "sets", before).unwrap();
            let fields = dialog.json_fields();
            let refusal = dialog.set_json_field(&ctx, "sets", reused.clone()).unwrap_err();
            assert_eq!(refusal, dialog.free_name("Editorial").unwrap_err());
            assert_eq!(dialog.json_fields(), fields);
        }
        dialog.set_json_field(&ctx, "sets", restored).unwrap();
    });
    ok(&mut app);
    let NodeKind::Text(text) = &app.session.active().unwrap().doc.node(NodeId(id)).unwrap().kind else { panic!("not text") };
    assert_eq!(text.para.mojikumi_set.as_deref(), Some(&MojikumiSet::new("Editorial".into(), Mojikumi::TsumeGumi)));
}

/// Duplicate Set, then the fields of the first row by keyboard: OK adds the copy with the typed spacing, and the set it was
/// copied from keeps its own.
#[test]
fn typed_spacing_in_a_duplicate_leaves_the_original_alone() {
    let mut panel = Panel::new(app(), draw_dialog);
    panel.room(vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    panel.frame();
    panel.click_role("Duplicate Set", Role::BUTTON);
    for (label, value) in [("Minimum", "12.5"), ("Desired", "25"), ("Maximum", "37.5"), ("Priority", "3")] {
        panel.click_role(label, Role::SPIN_BUTTON);
        panel.key(Key::A, Modifiers::COMMAND);
        panel.type_text(value);
        panel.key(Key::Tab, Modifiers::NONE);
    }
    panel.click_role("OK", Role::BUTTON);
    panel.frame();
    let app = panel.app();
    assert!(!is_open(&app));
    let sets = doc_sets(&app);
    assert_eq!(sets.len(), 2);
    assert_eq!(sets[0].pairs().count(), 0);
    assert_eq!(sets[1].spacing(ClosingBracket, LineEnd), MojikumiSpacing::new(125, 250, 375, 3));
}

/// Shift-clicking another row commits an expression to the row being edited.
#[test]
fn shift_clicking_a_row_commits_the_previous_rows_draft() {
    let mut panel = Panel::new(app(), draw_dialog);
    panel.room(vec2(900.0, 1000.0));
    open(&mut panel.app()).unwrap();
    dialog(&panel.app(), |dialog| type_rule(dialog, [10.0, 20.0, 30.0, 1.0]));
    panel.frame();
    panel.click_role("Desired", Role::SPIN_BUTTON);
    panel.key(Key::A, Modifiers::COMMAND);
    panel.type_text("10+5");
    dialog(&panel.app(), |dialog| assert_eq!(dialog.rule[1], Some(20.0)));

    let next = row(Comma, LineEnd);
    panel.click_role_with(&next.label(), Role::CELL, Modifiers::SHIFT);
    dialog(&panel.app(), |dialog| {
        assert_eq!(dialog.row, next);
        let set = dialog.set().unwrap();
        assert_eq!(set.spacing(ClosingBracket, LineEnd), MojikumiSpacing::new(100, 150, 300, 1));
        assert_eq!(set.spacing(Comma, LineEnd), None);
    });
}
