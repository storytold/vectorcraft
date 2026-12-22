//! Edit › Edit Custom Dictionary…: the custom dictionary's words in the framework's list manager, with
//! an Entry field and Add, Delete and Done, as the public
//! [Check and correct spelling](https://helpx.adobe.com/illustrator/desktop/design-with-text/edit-format-text/check-and-correct-spelling.html)
//! page describes it: enter a word and Add it, select a word and Delete it, or rename a word in
//! place. Nothing changes until Done, which deletes and adds the words that differ in one
//! `text.spelling.editDictionary`, all or none; Cancel leaves the dictionary as it was.
//!
//! The edited list lives in the window's temporary memory under [`state_id`] while the dialog is
//! open; [`pump`] applies the dialog's choices to it and shows it back.
//! Import and export of UTF-8 word lists are VectorCraft's requested extension
//! (#4936); the cited Illustrator help establishes only Add, Delete and Change.

use std::sync::Arc;

use craft::host::{PickRequest, Picked};
use craft::ui::dialog::{DialogId, dialog_id};
use craft::ui::patterns::form_dialogs::{ActionEnabled, HostedListManager, ListManagerAction, ListManagerChoice, ListManagerEntry, ListManagerWords};
use serde_json::{Value, json};
use vectorcraft_engine::cmd::spelling::custom_word;

use crate::VectorcraftApp;
use crate::file_asks::{self, Owner};

/// The command its menu item runs: with no params, it opens this dialog.
pub const COMMAND: &str = "text.spelling.dictionary";

/// The command Done runs: every delete and add, saved once.
const EDIT: &str = "text.spelling.editDictionary";

/// The kind of every entry: all words rename in place.
const WORD: u32 = 0;

/// The action ids of Done and Add.
const DONE: &str = "done";
const ADD: &str = "add";
const IMPORT: &str = "import";
const EXPORT: &str = "export";

/// The id `ListManagerAction::delete` gives its action.
const DELETE: &str = "delete";

/// The dialog's id on the host.
fn id() -> DialogId {
    dialog_id(COMMAND)
}

/// Where the edited list is kept while the dialog is open.
fn state_id() -> egui::Id {
    egui::Id::unique("custom-dictionary-words")
}

#[derive(Clone)]
struct Draft {
    original: Vec<String>,
    words: Vec<String>,
    opening: Arc<()>,
}

/// The custom dictionary's words.
fn dictionary(app: &mut VectorcraftApp) -> Result<Vec<String>, String> {
    let words = app.run(COMMAND, json!({})).map_err(|e| e.to_string())?;
    Ok(words.get("words").and_then(Value::as_array).map(|a| a.iter().filter_map(Value::as_str).map(String::from).collect()).unwrap_or_default())
}

fn entries(words: &[String]) -> Vec<ListManagerEntry> {
    words.iter().map(|w| ListManagerEntry::new(w, w).kind(WORD)).collect()
}

/// Open Edit Custom Dictionary on the custom dictionary's words.
pub fn open(app: &mut VectorcraftApp) -> Result<Value, String> {
    let mut words = dictionary(app)?;
    words.sort();
    words.dedup();
    let (Some(ctx), Some(dialogs)) = (app.ui_ctx.clone(), app.dialogs()) else { return Err("no window".into()) };
    let standard = app.host.words().set::<ListManagerWords>();
    let actions = vec![
        ListManagerAction::new(DONE, tl!("Done"), ActionEnabled::Always).keeps_open(),
        ListManagerAction::new(ADD, tl!("Add"), ActionEnabled::OnNewName).keeps_open(),
        ListManagerAction::delete(&standard),
        ListManagerAction::new(IMPORT, tl!("Import…"), ActionEnabled::Always).keeps_open(),
        ListManagerAction::new(EXPORT, tl!("Export…"), ActionEnabled::Always).keeps_open(),
    ];
    let dialog = HostedListManager::new(COMMAND, tl!("Edit Custom Dictionary"), tl!("Entry:"), actions).entries(entries(&words)).renames(WORD);
    dialogs.with(|host| host.open(dialog));
    ctx.data_mut(|data| data.insert_temp(state_id(), Draft { original: words.clone(), words, opening: Arc::new(()) }));
    Ok(Value::Null)
}

/// A word the dictionary does not take: the list stays as it is.
fn refuse(app: &mut VectorcraftApp, name: &str) {
    app.status(format!("“{name}” is not a word the custom dictionary takes"));
}

/// Add, Delete or rename changes the dialog's list, kept sorted and without repeats.
fn apply(app: &mut VectorcraftApp, ctx: &egui::Context, choice: &ListManagerChoice) {
    if choice.action == DONE {
        return save(app, ctx);
    }
    let Some(mut draft) = ctx.data(|data| data.get_temp::<Draft>(state_id())) else { return };
    if choice.action == IMPORT {
        return import(app, ctx, draft.opening);
    }
    if choice.action == EXPORT {
        let result = crate::io::export::save_command_output_named_for(
            app,
            crate::io::save::WriteContext { owner: Owner::Free, over: Some(id()) },
            "text.spelling.exportDictionary",
            "Custom Dictionary.txt",
            json!({ "words": draft.words }),
            |_, _| Ok(Value::Null),
        );
        if let Err(error) = result {
            app.status(error);
        }
        return;
    }
    let words = &mut draft.words;
    match (choice.action.as_str(), choice.entry.as_deref()) {
        (ADD, _) => match custom_word(&choice.name) {
            Some(word) => words.push(word),
            None => return refuse(app, &choice.name),
        },
        (DELETE, Some(entry)) => words.retain(|w| w != entry),
        (_, Some(entry)) if choice.is_rename() => match custom_word(&choice.name) {
            Some(word) => {
                words.retain(|w| w != entry);
                words.push(word);
            }
            None => return refuse(app, &choice.name),
        },
        _ => return,
    }
    words.sort();
    words.dedup();
    if let Some(dialogs) = app.dialogs() {
        dialogs.with(|host| {
            if let Some(list) = host.get_dyn_mut(id()).and_then(|d| d.downcast_mut::<HostedListManager>()) {
                list.set_entries(entries(words));
            }
        });
    }
    ctx.data_mut(|data| data.insert_temp(state_id(), draft));
}

/// Merge a picked word list into this opening's draft. A late answer after Cancel
/// or reopening is ignored; the saved dictionary changes only when Done succeeds.
fn import(app: &mut VectorcraftApp, ctx: &egui::Context, opening: Arc<()>) {
    let request = PickRequest::open("customDictionary").filter(tl!("Text files"), &["txt"]);
    let guard_ctx = ctx.clone();
    let guard_opening = Arc::clone(&opening);
    let ctx = ctx.clone();
    file_asks::ask_while(
        app,
        request,
        Owner::Free,
        move |_| guard_ctx.data(|data| data.get_temp::<Draft>(state_id())).is_some_and(|draft| Arc::ptr_eq(&guard_opening, &draft.opening)),
        move |app, picked| {
            let mut params = match picked {
                Picked::Paths(paths) => {
                    let Some(path) = paths.first() else { return Ok(Value::Null) };
                    json!({ "path": path.to_string_lossy() })
                }
                Picked::Contents(files) => {
                    let Some((_, bytes)) = files.first() else { return Ok(Value::Null) };
                    if bytes.len() as u64 > vectorcraft_engine::cmd::spelling::MAX_DICTIONARY_FILE_BYTES {
                        return Err(tl!("The dictionary text is too large").to_string());
                    }
                    let text = std::str::from_utf8(bytes).map_err(|_| tl!("The dictionary must be UTF-8 text").to_string())?;
                    json!({ "data": text })
                }
                Picked::Failed(error) => return Err(error),
                _ => return Ok(Value::Null),
            };
            params["preview"] = json!(true);
            let imported = app.run("text.spelling.importDictionary", params)?;
            let Some(mut draft) = ctx.data(|data| data.get_temp::<Draft>(state_id())).filter(|draft| Arc::ptr_eq(&opening, &draft.opening)) else {
                return Ok(Value::Null);
            };
            if let Some(words) = imported["words"].as_array() {
                draft.words.extend(words.iter().filter_map(Value::as_str).map(String::from));
            }
            draft.words.sort();
            draft.words.dedup();
            // Validate the combined draft too: two individually valid imports may
            // exceed the edit/save limit. Leave the previous draft intact on error.
            app.run("text.spelling.exportDictionary", json!({ "words": draft.words }))?;
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| {
                    if let Some(list) = host.get_mut_by_id::<HostedListManager>(id()) {
                        list.set_entries(entries(&draft.words));
                    }
                });
            }
            ctx.data_mut(|data| data.insert_temp(state_id(), draft));
            Ok(Value::Null)
        },
    );
}

/// Done: deletes the words no longer in the list and adds the new ones in one
/// `text.spelling.editDictionary`, saved once. When it can't be saved, none of it is kept: the
/// dialog stays open with the error, its list as edited, and Cancel leaves the dictionary as it was.
fn save(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(Draft { original, words, .. }) = ctx.data(|data| data.get_temp::<Draft>(state_id())) else { return };
    let remove: Vec<&String> = original.iter().filter(|w| words.binary_search(w).is_err()).collect();
    let add: Vec<&String> = words.iter().filter(|w| original.binary_search(w).is_err()).collect();
    match app.run(EDIT, json!({ "remove": remove, "add": add })) {
        Ok(_) => {
            if let Some(dialogs) = app.dialogs() {
                dialogs.with(|host| host.cancel_by_id(ctx, id()));
            }
        }
        Err(e) => app.status(e.to_string()),
    }
}

/// Runs the choice the dialog was answered with since the last frame; every action keeps it
/// open, so its close is a Cancel, which drops the edited list.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    // `app.run` must not run inside the host's lock, so the choice is taken first.
    if let Some(choice) = dialogs.with(|host| host.get_mut_by_id::<HostedListManager>(id()).and_then(HostedListManager::take_choice)) {
        apply(app, ctx, &choice);
    }
    if dialogs.with(|host| host.take_by_id::<HostedListManager>(id()).is_some() && host.get_by_id::<HostedListManager>(id()).is_none()) {
        ctx.data_mut(|data| data.remove::<Draft>(state_id()));
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use craft::host::{Picked, ScriptedFiles};
    use serde_json::json;

    use crate::VectorcraftApp;
    use crate::tests::panel_harness::Panel;
    use craft::ui::patterns::form_dialogs::HostedListManager;

    // The custom dictionary is the whole process's: each test here uses words no other test does.
    const A: &str = "zqvdicta";
    const B: &str = "zqvdictb";
    const C: &str = "zqvdictc";

    fn app() -> VectorcraftApp {
        VectorcraftApp::new(vectorcraft_engine::Session::new(), crate::Services::default())
    }

    fn has(app: &mut VectorcraftApp, w: &str) -> bool {
        app.run("text.spelling.dictionary", json!({})).unwrap()["words"].as_array().unwrap().contains(&json!(w))
    }

    fn forget(app: &mut VectorcraftApp, words: &[&str]) {
        for w in words {
            let _ = app.run("text.spelling.removeWord", json!({ "word": w }));
        }
    }

    /// One frame of the window's dialogs and of their pump, as the shell runs them.
    fn draw(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        crate::dialogs::host::pump(app, ui.ctx());
    }

    /// Types `text` in the Entry field without Enter, which runs the first action, Done.
    fn enter(p: &mut Panel, text: &str) {
        p.click("Entry:");
        p.key(egui::Key::A, egui::Modifiers::COMMAND);
        p.type_text(text);
    }

    fn is_open(app: &VectorcraftApp) -> bool {
        app.dialogs().expect("a window").with(|host| host.get_by_id::<HostedListManager>(super::id()).is_some())
    }

    /// The dialog's list, of `mine` (other tests may have their words in the dictionary meanwhile).
    fn words(app: &VectorcraftApp, mine: &[&str]) -> Vec<String> {
        let ctx = app.ui_ctx.clone().expect("a window");
        let all = ctx.data(|data| data.get_temp::<super::Draft>(super::state_id())).map(|draft| draft.words).unwrap_or_default();
        all.into_iter().filter(|w| mine.contains(&w.as_str())).collect()
    }

    #[test]
    fn an_imported_word_list_stays_a_draft_until_done() {
        let _dictionary = crate::testing::custom_dictionary();
        let word = "zqvdictimport";
        let mut app = app();
        forget(&mut app, &[word]);
        let mut panel = Panel::new(app, draw);
        let files = Arc::new(ScriptedFiles::held().in_browser());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        panel.click("Import…");
        files.answer(Picked::Contents(vec![("words.txt".into(), format!("{word}\n").into_bytes())]));
        crate::file_asks::poll(&mut panel.app());
        assert_eq!(words(&panel.app(), &[word]), [word]);
        assert!(!has(&mut panel.app(), word), "import is not accepted yet");
        panel.click("Cancel");
        assert!(!has(&mut panel.app(), word), "Cancel discards imported entries");
        super::open(&mut panel.app()).unwrap();
        panel.click("Import…");
        files.answer(Picked::Contents(vec![("words.txt".into(), format!("{word}\n").into_bytes())]));
        crate::file_asks::poll(&mut panel.app());
        panel.click("Done");
        assert!(has(&mut panel.app(), word), "Done commits the imported entries");
        forget(&mut panel.app(), &[word]);
    }

    #[test]
    fn rejected_dictionary_imports_preserve_the_unsaved_draft() {
        let _dictionary = crate::testing::custom_dictionary();
        let mut app = app();
        let word = "zqvdictkeptdraft";
        forget(&mut app, &[word]);
        let mut panel = Panel::new(app, draw);
        let files = Arc::new(ScriptedFiles::held().in_browser());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        enter(&mut panel, word);
        panel.click("Add");
        let oversized = vec![b' '; usize::try_from(vectorcraft_engine::cmd::spelling::MAX_DICTIONARY_FILE_BYTES).unwrap() + 1];
        for bytes in [vec![0xff], b"zqvvalidimport\nnot one word\n".to_vec(), oversized] {
            panel.click("Import…");
            files.answer(Picked::Contents(vec![("words.txt".into(), bytes)]));
            crate::file_asks::poll(&mut panel.app());
            assert_eq!(words(&panel.app(), &[word, "zqvvalidimport"]), [word], "a rejected file leaves the whole draft intact");
            assert!(!has(&mut panel.app(), word), "a failed import cannot accept prior unsaved edits");
        }
        panel.click("Cancel");
        assert!(!has(&mut panel.app(), word), "Cancel still discards the original draft");
    }

    #[test]
    fn a_dictionary_import_checks_the_combined_draft_limit() {
        let _dictionary = crate::testing::custom_dictionary();
        let mut panel = Panel::new(app(), draw);
        let files = Arc::new(ScriptedFiles::held().in_browser());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        let ctx = panel.app().ui_ctx.clone().unwrap();
        let original = ctx.data(|data| data.get_temp::<super::Draft>(super::state_id())).unwrap().words;
        let mut full = original.clone();
        let mut source = String::new();
        for i in 0..10_000 {
            let word = format!("zqvcombined{i:05}");
            if full.len() < 10_000 && !full.contains(&word) {
                source.push_str(&word);
                source.push('\n');
                full.push(word);
            }
        }
        full.sort();
        panel.click("Import…");
        files.answer(Picked::Contents(vec![("words.txt".into(), source.into_bytes())]));
        crate::file_asks::poll(&mut panel.app());
        let draft = || ctx.data(|data| data.get_temp::<super::Draft>(super::state_id())).unwrap().words;
        assert_eq!(draft(), full, "a combined draft at the word limit is accepted in full");
        panel.click("Import…");
        files.answer(Picked::Contents(vec![("words.txt".into(), b"zqvcombinedextra\n".to_vec())]));
        crate::file_asks::poll(&mut panel.app());
        assert_eq!(draft(), full, "an individually valid import cannot overflow the combined draft");
        panel.click("Import…");
        files.answer(Picked::Contents(vec![("words.txt".into(), format!("{}\n", full[0]).into_bytes())]));
        crate::file_asks::poll(&mut panel.app());
        assert_eq!(draft(), full, "a duplicate import remains valid at capacity");
        panel.click("Cancel");
        assert_eq!(super::dictionary(&mut panel.app()).unwrap(), original, "Cancel discards even a full imported draft");
    }

    #[test]
    fn a_late_dictionary_import_does_not_change_a_reopened_editor() {
        let _dictionary = crate::testing::custom_dictionary();
        let word = "zqvdictlateimport";
        let mut app = app();
        forget(&mut app, &[word]);
        let mut panel = Panel::new(app, draw);
        let files = Arc::new(ScriptedFiles::held().in_browser());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        panel.click("Import…");
        let ctx = panel.app().ui_ctx.clone().unwrap();
        panel.app().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, super::id()));
        super::pump(&mut panel.app(), &ctx);
        super::open(&mut panel.app()).unwrap();
        files.answer(Picked::Contents(vec![("words.txt".into(), format!("{word}\n").into_bytes())]));
        crate::file_asks::poll(&mut panel.app());
        assert!(words(&panel.app(), &[word]).is_empty(), "a reply belongs to the opening that requested it");
        assert!(!has(&mut panel.app(), word));
    }

    #[test]
    fn a_dictionary_export_survives_the_active_drawing_being_closed() {
        use craft::host::{Files, PickKind};
        use std::sync::Mutex;

        let _dictionary = crate::testing::custom_dictionary();
        let word = "zqvdictexportafterclose";
        let mut app = app();
        forget(&mut app, &[word]);
        app.run("file.new", json!({ "width": 100, "height": 100 })).unwrap();
        let written = Arc::new(Mutex::new(Vec::<(String, Vec<u8>)>::new()));
        let output = written.clone();
        app.services.write = Some(Box::new(move |path, bytes| {
            output.lock().unwrap().push((path.to_owned(), bytes.to_vec()));
            Ok(())
        }));
        let mut panel = Panel::new(app, draw);
        let files = Arc::new(ScriptedFiles::held());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        enter(&mut panel, word);
        panel.click("Add");
        assert_eq!(words(&panel.app(), &[word]), [word]);
        panel.click("Export…");
        assert_eq!(files.pending_pick().unwrap().request.kind, PickKind::Save);

        panel.app().session.execute("file.close", &json!({ "index": 0 })).unwrap();
        assert!(panel.app().session.active().is_none());
        files.answer(Picked::Saved { path: "dictionary-output.txt".into(), file_type: None });
        crate::file_asks::poll(&mut panel.app());

        let written = written.lock().unwrap();
        assert_eq!(written.len(), 1, "the dictionary export is independent of the closed drawing");
        assert_eq!(written[0].0, "dictionary-output.txt");
        let text = std::str::from_utf8(&written[0].1).unwrap();
        assert!(text.lines().any(|line| line == word), "the exported file keeps the unsaved dictionary entry");
        assert!(!has(&mut panel.app(), word), "exporting the draft does not accept its edits");
    }

    #[test]
    fn a_dictionary_export_error_appears_above_the_open_draft() {
        let _dictionary = crate::testing::custom_dictionary();
        let mut app = app();
        app.services.write = Some(Box::new(|_, _| Err("dictionary write refused".into())));
        let mut panel = Panel::new(app, draw);
        let files = Arc::new(ScriptedFiles::held());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        panel.click("Export…");
        files.answer(Picked::Saved { path: "dictionary-output.txt".into(), file_type: None });
        crate::file_asks::poll(&mut panel.app());
        assert!(is_open(&panel.app()), "a failed export preserves the draft");
        assert!(
            !panel.app().dialogs().unwrap().with(|host| host.stack().is_top(super::id())),
            "the write error must be visible before the dictionary closes"
        );
        panel.click("Close");
        assert!(panel.app().dialogs().unwrap().with(|host| host.stack().is_top(super::id())), "closing the error returns to the draft");
    }

    #[test]
    fn a_late_dictionary_export_error_waits_for_an_unrelated_dialog() {
        let _dictionary = crate::testing::custom_dictionary();
        let mut app = app();
        app.services.write = Some(Box::new(|_, _| Err("dictionary write refused".into())));
        let mut panel = Panel::new(app, draw);
        let files = Arc::new(ScriptedFiles::held());
        crate::tests_picks::install_files(&mut panel.app(), files.clone());
        super::open(&mut panel.app()).unwrap();
        panel.click("Export…");
        let ctx = panel.app().ui_ctx.clone().unwrap();
        panel.app().dialogs().unwrap().with(|host| host.cancel_by_id(&ctx, super::id()));
        super::pump(&mut panel.app(), &ctx);
        crate::dialogs::confirm::tell(&mut panel.app(), "Another message", "Finish this first");
        let other = panel.app().dialogs().unwrap().with(|host| host.stack().top().unwrap());
        files.answer(Picked::Saved { path: "dictionary-output.txt".into(), file_type: None });
        crate::file_asks::poll(&mut panel.app());
        assert!(panel.app().dialogs().unwrap().with(|host| host.stack().is_top(other)), "a closed parent uses the ordinary message queue");
        panel.click("Close");
        assert!(panel.app().told.0.iter().any(|(_, detail)| detail.contains("dictionary write refused")), "the late error is retained");
        panel.click("Close");
        assert!(panel.app().dialogs().unwrap().with(|host| host.is_empty()), "the queued error closes normally");
    }

    /// Add and Delete change only the dialog's list; Cancel leaves the dictionary as it was; Done
    /// applies the list once.
    #[test]
    fn add_and_delete_apply_on_done() {
        let _dictionary = crate::testing::custom_dictionary();
        let mut app = app();
        forget(&mut app, &[A, B, C]);
        app.run("text.spelling.addWord", json!({ "word": A })).unwrap();
        let mut p = Panel::new(app, draw);
        super::open(&mut p.app()).unwrap();
        // Add: the Entry field's word (kept in lower case) joins the list.
        enter(&mut p, " ZqvDictB ");
        p.click("Add");
        assert_eq!(words(&p.app(), &[A, B, C]), [A, B]);
        assert!(!has(&mut p.app(), B), "not until Done");
        // Delete the word picked.
        p.click(A);
        p.click("Delete");
        assert_eq!(words(&p.app(), &[A, B, C]), [B]);
        // Cancel: the dictionary is as it was.
        p.click("Cancel");
        assert!(!is_open(&p.app()));
        {
            let mut app = p.app();
            assert!(has(&mut app, A) && !has(&mut app, B));
        }
        // Again, then Done.
        super::open(&mut p.app()).unwrap();
        p.click(A);
        p.click("Delete");
        enter(&mut p, B);
        p.click("Add");
        enter(&mut p, C);
        p.click("Add");
        p.click("Done");
        assert!(!is_open(&p.app()), "Done closes it");
        let mut app = p.app();
        assert!(!has(&mut app, A) && has(&mut app, B) && has(&mut app, C));
        forget(&mut app, &[A, B, C]);
    }

    #[test]
    fn done_preserves_dictionary_changes_made_after_opening() {
        let _dictionary = crate::testing::custom_dictionary();
        const KEPT: &str = "zqvdictoutsideadd";
        const REMOVED: &str = "zqvdictoutsideremove";
        let mut app = app();
        forget(&mut app, &[A, B, KEPT, REMOVED]);
        for word in [A, REMOVED] {
            app.run("text.spelling.addWord", json!({"word": word})).unwrap();
        }
        let mut p = Panel::new(app, draw);
        super::open(&mut p.app()).unwrap();
        p.app().run("text.spelling.addWord", json!({"word": KEPT})).unwrap();
        p.app().run("text.spelling.removeWord", json!({"word": REMOVED})).unwrap();
        p.click(A);
        p.click("Delete");
        enter(&mut p, B);
        p.click("Add");
        p.click("Done");
        let mut app = p.app();
        let final_words = [A, B, KEPT, REMOVED].map(|word| has(&mut app, word));
        forget(&mut app, &[A, B, KEPT, REMOVED]);
        assert_eq!(final_words, [false, true, true, false]);
    }

    /// Done that can't be saved keeps none of the edits: the dialog stays open and Cancel leaves the
    /// dictionary as it was.
    #[test]
    fn a_done_that_cant_be_saved_changes_nothing() {
        let _dictionary = crate::testing::custom_dictionary();
        const P: &str = "zqvdictp";
        const Q: &str = "zqvdictq";
        let mut app = app();
        forget(&mut app, &[P, Q]);
        app.run("text.spelling.addWord", json!({ "word": P })).unwrap();
        let folder = vectorcraft_testkit::temp_dir("custom-dictionary-done").join("Custom Dictionary.txt");
        std::fs::create_dir_all(&folder).unwrap();
        let mut failing = self::app();
        failing.session.attach_custom_dictionary(folder);
        let mut p = Panel::new(failing, draw);
        super::open(&mut p.app()).unwrap();
        p.click(P);
        p.click("Delete");
        enter(&mut p, Q);
        p.click("Add");
        assert_eq!(words(&p.app(), &[P, Q]), [Q]);
        p.click("Done");
        assert!(is_open(&p.app()), "the dialog stays open with the error");
        assert!(has(&mut app, P) && !has(&mut app, Q), "neither the delete nor the add is kept");
        p.click("Cancel");
        assert!(has(&mut app, P) && !has(&mut app, Q));
        forget(&mut app, &[P, Q]);
    }
}
