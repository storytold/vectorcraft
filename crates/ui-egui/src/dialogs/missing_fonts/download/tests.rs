//! Downloads from the Missing Fonts dialog, over a stand-in for the font store: nothing here makes a request.

use std::sync::Arc;

use craft::font_store::Error;
use craft::ui::dialog::dialog_id;
use egui::accesskit::TreeUpdate;
use egui::{Event, Modifiers, PointerButton, Pos2, RawInput, Rect};
use vectorcraft_engine::Session;

use super::super::tests::{answer_cancel, answer_ok, app_for, family, fields, folder, is_open, open, pump, save_doc, set_field};
use super::*;
use crate::dialogs::confirm::{Message, tell_over};
use crate::font_downloads::{Store, tests::Fake};

/// An app whose downloads go to `store`.
fn app_with(root: &std::path::Path, store: &Arc<Fake>) -> VectorcraftApp {
    let mut app = app_for(root);
    app.font_downloads.set_store(store.clone());
    app
}

/// A new document with type in each of `fonts`, and its Missing Fonts dialog once the font list is read.
fn dialog_on(app: &mut VectorcraftApp, fonts: &[&str]) {
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    for (n, font) in fonts.iter().enumerate() {
        app.run("text.create", json!({"x": 10, "y": 40 * (n + 1), "text": "Type", "font": font})).unwrap();
    }
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    listed(app);
}

/// Frames until the open dialog looked its fonts up in the font list.
fn listed(app: &mut VectorcraftApp) {
    pump(app);
    app.font_downloads.join();
    pump(app);
}

/// Waits for the download running to end, then the frame's pump.
fn downloaded(app: &mut VectorcraftApp) {
    app.font_downloads.join();
    pump(app);
}

fn field(app: &VectorcraftApp, name: &str) -> Value {
    fields(app).expect("the dialog is open")[name].clone()
}

fn families(list: &Value) -> Vec<&str> {
    list.as_array().unwrap().iter().map(|f| f["family"].as_str().unwrap()).collect()
}

fn installed(store: &Fake) -> Vec<String> {
    store.installs().into_iter().map(|(family, _)| family).collect()
}

#[test]
fn the_dialog_lists_what_can_be_downloaded_and_requests_nothing() {
    let store = Fake::new(Access::NotChosen);
    let mut app = app_with(&folder("offers"), &store);
    dialog_on(&mut app, &["Fetchme Sans3", "No Such Font Family", "Zz Book"]);
    assert_eq!(
        field(&app, "downloadable"),
        json!([{
            "family": "Fetchme Sans3", "style": "Regular", "source": "Google Fonts", "addedSource": false, "license": "OFL-1.1", "size": 1000,
        }])
    );
    assert_eq!((field(&app, "downloadAccess"), field(&app, "downloadState")), (json!("notChosen"), json!("")));
    for wrong in [json!("all"), json!([]), json!([{"family": "No Such Font Family", "style": "Regular"}]), json!([{"family": "Fetchme Sans3"}])] {
        assert!(set_field(&app, "download", wrong.clone()).is_err(), "{wrong}");
    }
    assert!(set_field(&app, "stopDownload", json!(1)).is_err());
    assert!(set_field(&app, "downloadable", json!([])).is_err(), "read only");
    assert!(!answer_ok(&mut app), "nothing was asked");
    assert!(installed(&store).is_empty());
}

#[test]
fn an_agents_download_waits_for_the_person_to_allow_downloads() {
    let store = Fake::new(Access::NotChosen);
    let mut app = app_with(&folder("agent"), &store);
    dialog_on(&mut app, &["Fetchme Sans3", "No Such Font Family"]);
    set_field(&app, "download", json!(true)).unwrap();
    assert!(answer_ok(&mut app));
    assert!(app.ui.status.contains("Only you can turn on font downloads"), "{}", app.ui.status);
    assert_eq!(field(&app, "downloadError"), json!(font_downloads::ONLY_THE_PERSON), "the dialog stays open and says why");
    assert_eq!((store.access(), installed(&store)), (Access::NotChosen, vec![]));
}

#[test]
fn automation_confirms_report_that_only_the_person_can_allow_downloads() {
    let store = Fake::new(Access::NotChosen);
    let mut app = app_with(&folder("agent-confirm"), &store);
    dialog_on(&mut app, &["Zz Static"]);
    let ctx = app.ui_ctx.clone().unwrap();

    for (method, params) in [("ui.dialog.set", json!({"field": "download", "value": true, "action": "confirm"})), ("ui.dialog.confirm", json!({}))] {
        if method == "ui.dialog.confirm" {
            set_field(&app, "download", json!(true)).unwrap();
        }
        let (request, _reply) = craft::automation::ControlRequest::new(method, params);
        let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("{method} answered later") };
        assert_eq!(reply, json!({"ok": false, "error": font_downloads::ONLY_THE_PERSON}), "{method}");
        assert!(is_open::<MissingFontsDialog>(&app), "{method} leaves the dialog open");
        assert_eq!(field(&app, "download"), false, "{method}");
        assert_eq!(field(&app, "stopDownload"), false, "{method}");
        pump(&mut app);
        assert!(field(&app, "downloadError").is_null(), "{method} did not settle a download");
        assert_eq!((store.access(), installed(&store), app.font_downloads.progress()), (Access::NotChosen, vec![], None));
    }
}

#[test]
fn automation_confirms_report_that_no_download_is_running() {
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("idle-stop"), &store);
    dialog_on(&mut app, &["Zz Static"]);
    let ctx = app.ui_ctx.clone().unwrap();

    for (method, params) in
        [("ui.dialog.set", json!({"field": "stopDownload", "value": true, "action": "confirm"})), ("ui.dialog.confirm", json!({}))]
    {
        if method == "ui.dialog.confirm" {
            set_field(&app, "stopDownload", json!(true)).unwrap();
        }
        let (request, _reply) = craft::automation::ControlRequest::new(method, params);
        let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("{method} answered later") };
        assert_eq!(reply, json!({"ok": false, "error": "No download is running"}), "{method}");
        assert!(is_open::<MissingFontsDialog>(&app), "{method} leaves the dialog open");
        assert_eq!(field(&app, "download"), false, "{method}");
        assert_eq!(field(&app, "stopDownload"), false, "{method}");
    }
}

#[test]
fn a_refused_batch_restores_the_unset_download_fields() {
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("download-batch"), &store);
    dialog_on(&mut app, &["Zz Static"]);
    let ctx = app.ui_ctx.clone().unwrap();

    for action in ["download", "stopDownload"] {
        let params = json!({"fields": [{"field": action, "value": true}, {"field": "chosen", "value": true}]});
        let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.set", params);
        let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("set answered later") };
        assert_eq!(reply["ok"], false, "{reply}");
        assert!(reply["error"].as_str().unwrap().contains("chosen"), "{reply}");
        assert_eq!(field(&app, "download"), false);
        assert_eq!(field(&app, "stopDownload"), false);
    }
}

/// The open dialog looks its fonts up again when the font list has another source, and says that the person added it.
#[test]
fn a_font_of_a_source_added_meanwhile_is_offered_with_that_source() {
    use crate::font_downloads::tests::{one_file_family, with_added};
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("added-source"), &store);
    dialog_on(&mut app, &["Studio Only"]);
    assert_eq!(field(&app, "downloadable"), json!([]));

    store.set_index(with_added(&[one_file_family("Studio Only", "studio", 40)]));
    app.font_downloads.list_changed();
    listed(&mut app);
    let offered = field(&app, "downloadable");
    assert_eq!((&offered[0]["source"], &offered[0]["addedSource"]), (&json!("Studio Fonts"), &json!(true)), "{offered}");

    // The list gives the font another file before the download that was asked for is confirmed.
    set_field(&app, "download", json!(true)).unwrap();
    store.set_index(with_added(&[one_file_family("Studio Only", "studio", 41)]));
    app.font_downloads.list_changed();
    listed(&mut app);
    answer_ok(&mut app);
    assert_eq!(field(&app, "downloadError"), font_downloads::OFFER_CHANGED);
    assert!(installed(&store).is_empty());

    let panel = crate::tests::panel_harness::Panel::showing(app, |_, ui| {
        for (source, added) in [("Studio Fonts", true), ("Google Fonts", false)] {
            let offer = Offer { source: source.into(), added, license: "OFL-1.1".into(), ..Offer::default() };
            Text::new(details(ui, &offer)).show(ui);
        }
    });
    let texts: Vec<String> = panel.texts().into_iter().map(|(text, _)| text).collect();
    let says = |source: &str| texts.iter().any(|text| text.starts_with(&format!("Can be downloaded from {source} (license")));
    assert!(says("Studio Fonts, a source you added") && says("Google Fonts"), "{texts:?}");
}

#[test]
fn a_failed_font_list_refresh_clears_offers_and_pending_downloads() {
    use crate::font_downloads::tests::test_index;
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("failed-font-list-refresh"), &store);
    dialog_on(&mut app, &["Zz Static"]);
    assert_eq!(families(&field(&app, "downloadable")), ["Zz Static"]);
    set_field(&app, "download", json!(true)).unwrap();

    store.fail_index("Can't read the font list");
    app.font_downloads.list_changed();
    listed(&mut app);
    assert_eq!(field(&app, "downloadable"), json!([]));
    assert_eq!(field(&app, "downloadError"), "Can't read the font list");
    assert_eq!(field(&app, "download"), false);
    assert!(set_field(&app, "download", json!(true)).is_err());

    store.set_index(test_index());
    app.font_downloads.list_changed();
    listed(&mut app);
    assert_eq!(families(&field(&app, "downloadable")), ["Zz Static"]);
    assert!(field(&app, "downloadError").is_null());
}

#[test]
fn confirming_a_download_after_its_only_source_is_removed_reports_the_refusal() {
    use crate::font_downloads::tests::{one_file_family, test_index, with_added};
    let store = Fake::new(Access::On);
    store.set_index(with_added(&[one_file_family("Studio Only", "studio", 40)]));
    let mut app = app_with(&folder("removed-source"), &store);
    dialog_on(&mut app, &["Studio Only"]);
    set_field(&app, "download", json!(true)).unwrap();

    store.set_index(test_index());
    app.font_downloads.list_changed();
    listed(&mut app);
    assert_eq!(field(&app, "downloadable"), json!([]));

    assert!(answer_ok(&mut app));
    downloaded(&mut app);
    assert_eq!(field(&app, "downloadError"), "Studio Only Regular can't be downloaded");
    assert_eq!((store.access(), installed(&store)), (Access::On, vec![]));
}

#[test]
fn a_download_request_names_the_style_even_when_it_is_empty() {
    let offer = Offer { source: "Google Fonts".into(), license: "OFL-1.1".into(), ..Offer::default() };
    let font = Font { family: "Zz Static".into(), style: String::new() };
    let mut part = Part { offers: vec![(font.clone(), offer.clone())], ..Part::default() };
    let refused = part.set("download", &json!([{"family": "Zz Static", "weight": "Bold"}])).unwrap();
    assert!(refused.is_err(), "`style` is missing");
    assert!(part.wanted.is_empty());
    part.set("download", &json!([{"family": "Zz Static", "style": ""}])).unwrap().unwrap();
    assert_eq!(part.wanted, [(font, offer)]);
}

#[test]
fn the_last_download_action_set_is_the_one_confirmed() {
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("last-download-action"), &store);
    dialog_on(&mut app, &["Zz Static"]);

    let fonts = json!([{"family": "Zz Static", "style": "Regular"}]);
    for request in [json!(true), fonts.clone()] {
        set_field(&app, "stopDownload", json!(true)).unwrap();
        assert_eq!(field(&app, "download"), false);
        set_field(&app, "download", request).unwrap();
        assert_eq!(field(&app, "stopDownload"), false);
        assert_eq!(field(&app, "download"), fonts);
    }
    assert!(answer_ok(&mut app));
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Zz Static"]);
}

#[test]
fn a_folder_that_waits_for_its_search_is_kept_through_a_download() {
    let root = folder("download-before-search");
    let store = Fake::new(Access::On);
    let mut app = app_with(&root, &store);
    dialog_on(&mut app, &["Zz Static"]);

    let search = root.to_string_lossy().into_owned();
    set_field(&app, "searchFolder", json!(search)).unwrap();
    set_field(&app, "download", json!(true)).unwrap();
    assert!(answer_ok(&mut app));
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Zz Static"]);
    assert_eq!(field(&app, "searchFolder"), search);
}

#[test]
fn downloads_turned_off_stay_off_until_the_person_turns_them_on() {
    let store = Fake::new(Access::Off);
    let mut app = app_with(&folder("off"), &store);
    dialog_on(&mut app, &["Fetchme Sans3", "No Such Font Family"]);
    assert_eq!(field(&app, "downloadAccess"), "off");
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    assert_eq!(field(&app, "downloadError"), json!(font_downloads::TURNED_OFF));
    let mut state = app.dialogs().unwrap().with(|h| h.get::<MissingFontsDialog>().unwrap().state.clone());
    assert!(settle(&mut app, &mut state, Ask::TurnOn(Caller::Agent)).is_err());
    assert_eq!(store.access(), Access::Off, "an agent leaves them off");
    assert_eq!(settle(&mut app, &mut state, Ask::TurnOn(Caller::User)), Ok(true));
    assert_eq!((store.access(), state.download.access, state.download.refusal), (Access::On, Some(Access::On), None));
    assert!(installed(&store).is_empty(), "allowing downloads downloads nothing");
}

#[test]
fn turning_downloads_on_in_the_dialog_updates_the_listed_retype_fonts() {
    let store = Fake::new(Access::Off);
    let mut app = crate::panels::retype::similar::tests::listed(&store, &[("Zz Static", "Bold")]);
    dialog_on(&mut app, &["Zz Static"]);
    let before = app.run("retype.list", json!({})).unwrap();
    assert_eq!(before["similar"]["fonts"][0]["family"], "Zz Static");
    assert_eq!(before["similar"]["downloadAccess"], "off");

    let mut state = app.dialogs().unwrap().with(|h| h.get::<MissingFontsDialog>().unwrap().state.clone());
    assert_eq!(settle(&mut app, &mut state, Ask::TurnOn(Caller::User)), Ok(true));
    let after = app.run("retype.list", json!({})).unwrap();
    assert_eq!(after["similar"]["downloadAccess"], "on");
    assert_eq!(after["similar"]["fonts"], before["similar"]["fonts"]);
}

#[test]
fn the_dialog_refreshes_download_access_when_the_window_regains_focus() {
    let store = Fake::new(Access::Off);
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.font_downloads.set_store(store.clone());
    dialog_on(&mut app, &["Zz Static"]);
    settled(&mut app);
    assert_eq!(field(&app, "downloadAccess"), "off");

    frame_with_focus(&mut app, vec![], false);
    store.set_access(Access::On);
    frame_with_focus(&mut app, vec![], false);
    assert_eq!(field(&app, "downloadAccess"), "off");

    frame(&mut app, vec![]);
    assert_eq!(field(&app, "downloadAccess"), "on");
}

/// The document of the dialog and the one that waits both use the font: it is laid out in both, with no undo step and
/// no change to save, and the second one no longer asks.
#[test]
fn a_downloaded_font_reaches_every_document_and_changes_none() {
    let root = folder("two-documents");
    let store = Fake::new(Access::On);
    let mut app = app_with(&root, &store);
    let (a, b) = (root.join("a.vectorcraft"), root.join("b.vectorcraft"));
    save_doc(&mut app, &a, "Arrival Sans3", false);
    save_doc(&mut app, &b, "Arrival Sans3", false);
    open(&mut app, &a);
    listed(&mut app);
    open(&mut app, &b);
    assert_eq!(app.ui.pending_fonts.len(), 1, "the second document waits");
    let measured = |app: &VectorcraftApp| app.session.documents().iter().map(|d| d.doc.type_measured.get()).collect::<Vec<u64>>();
    let before = measured(&app);
    set_field(&app, "download", json!([{"family": "Arrival Sans3", "style": "Regular"}])).unwrap();
    assert!(answer_ok(&mut app));
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Arrival Sans3"]);
    assert_eq!(app.ui.status, "1 font was downloaded");
    pump(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app), "no font is missing in either document");
    assert!(app.ui.pending_fonts.is_empty() && app.ui.pending_font_answer.is_none());
    let after = measured(&app);
    assert_eq!(after.len(), 2);
    assert!(before.iter().zip(&after).all(|(before, after)| before != after), "both are laid out again: {before:?}, {after:?}");
    assert_eq!(app.session.documents().iter().map(|d| (d.is_dirty(), d.history.undo.len())).collect::<Vec<_>>(), [(false, 0), (false, 0)]);
}

#[test]
fn download_announcements_leave_percentages_out_of_the_live_region() {
    use std::{cell::Cell, rc::Rc};

    use craft::ui::contract::Role;

    crate::i18n::set_current(crate::i18n::Lang::EN);
    let app = app_for(&folder("download-progress"));
    let progress = Rc::new(Cell::new(Progress { id: 1, done: 0, total: 100, stopping: false }));
    let shown = progress.clone();
    let mut panel = crate::tests::panel_harness::Panel::showing(app, move |_, ui| {
        running(ui, shown.get());
    });
    assert!(panel.shows_role("Font download", Role::PROGRESS_INDICATOR));
    assert!(panel.is_live("Downloading…"));
    progress.set(Progress { done: 50, ..progress.get() });
    panel.frame();
    assert!(panel.is_live("Downloading…"));
    assert!(panel.shows("50%"));
    assert!(!panel.is_live("50%"));
    progress.set(Progress { stopping: true, ..progress.get() });
    panel.frame();
    assert!(panel.is_live("Stopping…"));
}

#[test]
fn a_font_that_fails_stays_listed_with_the_reason() {
    let store = Fake::new(Access::On);
    store.fail("Refused Sans3", Error::Download { what: "font.ttf".into(), reasons: vec!["no route to host".into()] });
    let mut app = app_with(&folder("partial"), &store);
    dialog_on(&mut app, &["Partial Sans3", "Refused Sans3"]);
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    downloaded(&mut app);
    assert_eq!(family(&app).as_deref(), Some("Refused Sans3"));
    assert_eq!(families(&field(&app, "fonts")), ["Refused Sans3"]);
    let errors = field(&app, "downloadErrors");
    assert_eq!(families(&errors), ["Refused Sans3"]);
    assert!(errors[0]["error"].as_str().unwrap().contains("internet connection"), "{errors}");
    assert!(app.ui.status.starts_with("1 font was downloaded; 1 couldn't be downloaded: Refused Sans3 Regular"), "{}", app.ui.status);
    // It can be tried again.
    pump(&mut app);
    assert_eq!(families(&field(&app, "downloadable")), ["Refused Sans3"]);
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    downloaded(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app), "every font is available");
    assert_eq!(installed(&store), ["Partial Sans3", "Refused Sans3"]);
}

/// The font list gives the font another file while the first one downloads, or after that failed.
#[test]
fn a_failed_download_leaves_no_error_at_an_offer_that_replaced_its_own() {
    use crate::font_downloads::tests::{one_file_family, with_craft_fonts};
    for replaced_while_running in [true, false] {
        let store = Fake::new(Access::On);
        let change = |app: &mut VectorcraftApp, file| {
            store.set_index(with_craft_fonts(&[one_file_family("Craft Only", "craft", file)]));
            app.font_downloads.list_changed();
        };
        store.set_index(with_craft_fonts(&[one_file_family("Craft Only", "craft", 40)]));
        store.fail("Craft Only", Error::Download { what: "font.ttf".into(), reasons: vec!["no route to host".into()] });
        let gate = store.gated();
        let mut app = app_with(&folder("replaced-offer"), &store);
        dialog_on(&mut app, &["Craft Only"]);
        set_field(&app, "download", json!(true)).unwrap();
        answer_ok(&mut app);
        gate.wait_for_an_install();
        if replaced_while_running {
            change(&mut app, 41);
            pump(&mut app);
            app.font_downloads.join_list();
            pump(&mut app);
        }
        gate.go_on();
        downloaded(&mut app);
        assert!(app.ui.status.contains("Craft Only Regular"), "the status bar says which download failed: {}", app.ui.status);
        if !replaced_while_running {
            change(&mut app, 40);
            listed(&mut app);
            assert_eq!(families(&field(&app, "downloadErrors")), ["Craft Only"], "the same file is still offered");
            change(&mut app, 41);
            listed(&mut app);
        }
        assert_eq!(field(&app, "downloadErrors"), json!([]), "replaced while running: {replaced_while_running}");
        assert_eq!(families(&field(&app, "downloadable")), ["Craft Only"]);
    }
}

/// A running script holds the documents, so they take up the downloaded font once it ended.
#[test]
fn a_download_that_ends_during_a_script_waits_for_it() {
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("during-script"), &store);
    dialog_on(&mut app, &["Scripts Sans3"]);
    app.session.script_frames = true;
    app.run("script.run", json!({"source": "$.writeln('running')", "name": "during-download.js"})).unwrap();
    assert!(app.session.script_running());

    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Scripts Sans3"]);
    assert_eq!(family(&app).as_deref(), Some("Scripts Sans3"), "the dialog still lists the font");

    assert!(app.session.script_abandon());
    assert!(!app.session.script_running());
    pump(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app), "every font is available");
}

/// The filter applies its result under Missing Fonts once the message above it closes. Then the document takes
/// up the downloaded font.
#[test]
fn a_download_that_ends_during_a_filter_waits_for_its_result() {
    if !crate::testing::in_own_process("dialogs::missing_fonts::download::tests::a_download_that_ends_during_a_filter_waits_for_its_result") {
        return;
    }

    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("during-filter"), &store);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "Scripts Sans3"})).unwrap();
    let steps = |app: &VectorcraftApp| app.session.active().unwrap().history.undo.len();
    let before = steps(&app);
    let jobs = crate::tests::plugin_runs::start_held_filter(&mut app);
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    listed(&mut app);

    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Scripts Sans3"]);
    assert_eq!(family(&app).as_deref(), Some("Scripts Sans3"), "the dialog still lists the font");
    assert!(app.font_downloads.progress().is_some(), "the ended download is kept");

    tell_over(&mut app, dialog_id(super::super::KIND), "Wait for this message", "");
    jobs.run_all();
    crate::plugin_runs::poll(&mut app);
    assert!(crate::plugin_runs::any_running(&app), "the message above Missing Fonts holds the filter");
    assert_eq!(steps(&app), before);
    let ctx = app.ui_ctx.clone().unwrap();
    assert!(app.dialogs().unwrap().with(|host| host.confirm::<Message>(&ctx)));

    crate::plugin_runs::poll(&mut app);
    assert!(!crate::plugin_runs::any_pending(&app), "the open dialog does not hold the filter");
    assert_eq!(steps(&app), before + 1, "the filter's result is applied: {}", app.ui.status);
    pump(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app), "every font is available");
    assert_eq!(steps(&app), before + 1, "the new layout is not an edit");
}

#[test]
fn a_failed_download_is_reported_while_a_filter_runs() {
    if !crate::testing::in_own_process("dialogs::missing_fonts::download::tests::a_failed_download_is_reported_while_a_filter_runs") {
        return;
    }

    let store = Fake::new(Access::On);
    store.fail("Refused Sans3", Error::Download { what: "font.ttf".into(), reasons: vec!["no route to host".into()] });
    let mut app = app_with(&folder("failed-during-filter"), &store);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "Refused Sans3"})).unwrap();
    let before = app.session.active().unwrap().history.undo.len();
    let jobs = crate::tests::plugin_runs::start_held_filter(&mut app);
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    listed(&mut app);
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    app.font_downloads.join();

    jobs.run_all();
    crate::plugin_runs::poll(&mut app);
    assert!(crate::plugin_runs::any_running(&app), "the failed download does not let the filter apply under the dialog");
    pump(&mut app);
    let errors = field(&app, "downloadErrors");
    assert_eq!(families(&errors), ["Refused Sans3"]);
    assert!(errors[0]["error"].as_str().unwrap().contains("internet connection"), "{errors}");
    assert!(app.font_downloads.progress().is_none());

    answer_cancel(&mut app);
    crate::plugin_runs::poll(&mut app);
    assert!(!crate::plugin_runs::any_pending(&app));
    assert_eq!(app.session.active().unwrap().history.undo.len(), before + 1, "the filter's result is applied after Close");
}

#[test]
fn a_download_that_ends_during_a_font_menu_preview_waits_for_it() {
    use craft::behavior::Preview;

    if !crate::testing::in_own_process("dialogs::missing_fonts::download::tests::a_download_that_ends_during_a_font_menu_preview_waits_for_it") {
        return;
    }

    let store = Fake::new(Access::On);
    let gate = store.gated();
    let mut app = app_with(&folder("during-preview"), &store);
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    let text = app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "Scripts Sans3"})).unwrap();
    app.run("select.set", json!({"ids": [text["id"]]})).unwrap();
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    listed(&mut app);
    set_field(&app, "download", json!(true)).unwrap();
    assert!(answer_ok(&mut app));
    gate.wait_for_an_install();
    let picker = egui::Id::unique("download-preview");
    crate::font_menu::apply_preview(&mut app, picker, Preview::Shows("Source Serif 4".into()), None);
    assert!(crate::font_menu::owns_preview(&app));

    gate.go_on();
    downloaded(&mut app);
    assert!(crate::font_menu::owns_preview(&app));
    assert!(app.font_downloads.progress().is_some(), "the ended download is kept");
    assert_eq!(family(&app).as_deref(), Some("Scripts Sans3"));

    crate::font_menu::apply_preview(&mut app, picker, Preview::Ended, None);
    pump(&mut app);
    assert!(app.font_downloads.progress().is_none());
    assert!(!is_open::<MissingFontsDialog>(&app), "every font is available");
}

/// Without fonts that wait for it, a filter's result waits until the dialog closes.
#[test]
fn a_filter_that_ends_under_the_dialog_waits_for_it() {
    if !crate::testing::in_own_process("dialogs::missing_fonts::download::tests::a_filter_that_ends_under_the_dialog_waits_for_it") {
        return;
    }

    let mut app = app_with(&folder("filter-alone"), &Fake::new(Access::On));
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "Filters Alone"})).unwrap();
    let jobs = crate::tests::plugin_runs::start_held_filter(&mut app);
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    listed(&mut app);

    jobs.run_all();
    crate::plugin_runs::poll(&mut app);
    assert!(crate::plugin_runs::any_running(&app), "the result waits");
    answer_cancel(&mut app);
    crate::plugin_runs::poll(&mut app);
    assert!(!crate::plugin_runs::any_pending(&app));
}

/// A file that installs but doesn't have the style the document names is not reported as a success.
#[test]
fn a_font_still_missing_after_its_download_says_so() {
    let store = Fake::new(Access::On);
    let mut app = app_with(&folder("still-missing"), &store);
    dialog_on(&mut app, &["Zz Static"]);
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Zz Static"]);
    assert_eq!(field(&app, "downloadErrors")[0]["error"], STYLE_NOT_FOUND);
    assert!(app.ui.status.contains(STYLE_NOT_FOUND), "{}", app.ui.status);
}

/// The status bar's line for a style that the Retype panel did not get is in English, whatever language the interface has.
#[test]
fn a_style_that_a_download_did_not_bring_is_named_in_english() {
    let said = crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || status(1, &[], false, None, true));
    assert_eq!(said, Some(vec![STYLE_NOT_FOUND.to_string()]));
}

/// A warning of the rescan and a style that is still missing are kept in English, and the status bar translates each one.
#[test]
fn a_rescan_warning_and_a_missing_style_are_each_translated() {
    let ru = crate::i18n::tests::lang("ru");
    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    let russian = [warning, STYLE_NOT_FOUND].map(|text| crate::i18n::message(ru, text));
    assert_ne!(russian, [warning, STYLE_NOT_FOUND]);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let sentences = crate::i18n::in_language(ru, || status(1, &[], false, Some(warning), true)).unwrap();
    app.status_with_sentences(sentences);
    assert_eq!(app.ui.status, format!("{warning} {STYLE_NOT_FOUND}"));
    assert_eq!(crate::i18n::in_language(ru, || crate::chrome::status_message(&app)), russian.join(" "));
}

/// Use for This Document closes the dialog, so it waits until the download ended.
#[test]
fn using_the_fonts_next_to_the_document_does_not_stop_a_download() {
    let store = Fake::new(Access::On);
    let gate = store.gated();
    let root = folder("download-beside");
    let mut app = app_with(&root, &store);
    std::fs::create_dir_all(root.join("Fonts")).unwrap();
    let path = root.join("doc.vectorcraft");
    save_doc(&mut app, &path, "Zz Static", false);
    open(&mut app, &path);
    listed(&mut app);
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    gate.wait_for_an_install();
    pump(&mut app);

    let ctx = app.ui_ctx.clone().unwrap();
    let params = json!({"field": "useForDocument", "value": true, "action": "confirm"});
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.set", params);
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert!(reply["error"].as_str().unwrap().contains("a font download is running"), "{reply}");
    assert!(!answer_ok(&mut app), "OK has no answer either");
    assert!(is_open::<MissingFontsDialog>(&app) && !app.font_downloads.progress().unwrap().stopping);
    gate.go_on();
    downloaded(&mut app);
}

#[test]
fn stopping_or_closing_ends_the_download_after_the_current_font() {
    for close in [false, true] {
        let store = Fake::new(Access::On);
        let gate = store.gated();
        let mut app = app_with(&folder("stop-download"), &store);
        dialog_on(&mut app, &["Zz Static", "Zz Variable"]);
        set_field(&app, "download", json!(true)).unwrap();
        answer_ok(&mut app);
        gate.wait_for_an_install();
        pump(&mut app);
        assert_eq!(field(&app, "downloadState"), "downloading");
        assert_eq!(field(&app, "downloadProgress"), json!({"done": 500, "total": 2000}));
        if close {
            answer_cancel(&mut app);
        } else {
            set_field(&app, "stopDownload", json!(true)).unwrap();
            assert!(answer_ok(&mut app));
            assert_eq!(field(&app, "downloadState"), "stopping");
        }
        assert!(app.font_downloads.progress().unwrap().stopping, "close: {close}");
        // An idle window looks at the download again until it ended, to apply the fonts it installed.
        let ctx = app.ui_ctx.clone().unwrap();
        for _ in 0..10 {
            if !ctx.has_requested_repaint() {
                break;
            }
            ctx.run_ui(RawInput::default(), |_| {}).textures_delta.clear();
        }
        assert!(!ctx.has_requested_repaint(), "the window is idle");
        pump(&mut app);
        assert!(ctx.has_requested_repaint(), "close: {close}");
        gate.go_on();
        downloaded(&mut app);
        assert_eq!(installed(&store), ["Zz Static"], "close: {close}");
        assert!(app.ui.status.starts_with("The download was stopped after"), "{}", app.ui.status);
        assert_eq!(is_open::<MissingFontsDialog>(&app), !close);
    }
}

/// While the download of a closed dialog stops, the next document's dialog can't start one; it can once that ended.
#[test]
fn the_next_dialog_waits_for_a_download_that_is_stopping() {
    let store = Fake::new(Access::On);
    let gate = store.gated();
    let mut app = app_with(&folder("next-dialog"), &store);
    dialog_on(&mut app, &["Zz Static"]);
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    gate.wait_for_an_install();
    answer_cancel(&mut app);
    dialog_on_without_waiting(&mut app, "Halfway Sans3");
    let busy = |app: &VectorcraftApp| app.dialogs().unwrap().with(|h| h.get::<MissingFontsDialog>().unwrap().state.download.busy);
    assert!(busy(&app));
    assert!(field(&app, "downloadProgress").is_null(), "the download is not this dialog's");
    gate.go_on();
    downloaded(&mut app);
    listed(&mut app);
    assert!(!busy(&app));
    set_field(&app, "download", json!(true)).unwrap();
    answer_ok(&mut app);
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Zz Static", "Halfway Sans3"]);
}

#[test]
fn the_next_dialog_closes_when_the_stopping_download_supplies_its_font() {
    let store = Fake::new(Access::On);
    let gate = store.gated();
    let mut app = app_with(&folder("closing-dialog"), &store);
    dialog_on(&mut app, &["Closing Sans3"]);
    set_field(&app, "download", json!(true)).unwrap();
    assert!(answer_ok(&mut app));
    gate.wait_for_an_install();
    answer_cancel(&mut app);
    assert!(!is_open::<MissingFontsDialog>(&app));
    dialog_on_without_waiting(&mut app, "Closing Sans3");
    assert_eq!(families(&field(&app, "fonts")), ["Closing Sans3"]);
    gate.go_on();
    downloaded(&mut app);
    assert_eq!(installed(&store), ["Closing Sans3"]);
    assert!(!is_open::<MissingFontsDialog>(&app));
}

/// [`dialog_on`] while a download holds a thread that ends later.
fn dialog_on_without_waiting(app: &mut VectorcraftApp, font: &str) {
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": font})).unwrap();
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    pump(app);
}

/// The files a search found for a font go once the font is available; the others stay chosen.
#[test]
fn files_found_for_a_downloaded_font_are_no_longer_chosen() {
    let row = |family: &str, file: &str| json!({"family": family, "style": "Regular", "files": [file]});
    let (a, b) = (json!({"family": "A Sans", "style": "Regular"}), json!({"family": "B Sans", "style": "Regular"}));
    let mut state = State::new(1, vec![a, b.clone()], String::new(), false);
    state.found = vec![row("A Sans", "/f/a.otf"), row("B Sans", "/f/b.otf")];
    state.chosen = vec![json!("/f/a.otf"), json!("/f/b.otf")];
    set_fonts(&mut state, vec![b.clone()]);
    // The search that still runs reports the file again.
    super::super::update(&mut state, &json!({"state": "searching", "fonts": [row("A Sans", "/f/a.otf"), row("B Sans", "/f/b.otf")]}));
    assert_eq!((state.fonts, state.chosen, state.found), (vec![b], vec![json!("/f/b.otf")], vec![row("B Sans", "/f/b.otf")]));
}

/// A file found for a font that is available now stays chosen while another missing font lists it.
#[test]
fn a_file_two_fonts_share_stays_chosen_until_both_are_available() {
    let font = |style: &str| json!({"family": "A Sans", "style": style});
    let row = |style: &str| json!({"family": "A Sans", "style": style, "files": ["/f/a.ttc"]});
    let mut state = State::new(1, vec![font("Regular"), font("Bold")], String::new(), false);
    state.found = vec![row("Regular"), row("Bold")];
    state.chosen = vec![json!("/f/a.ttc")];
    set_fonts(&mut state, vec![font("Bold")]);
    assert_eq!((&state.chosen, &state.found), (&vec![json!("/f/a.ttc")], &vec![row("Bold")]));
    set_fonts(&mut state, vec![]);
    assert_eq!((state.chosen.len(), state.found.len()), (0, 0));
}

/// One frame of the whole app → its accessibility tree.
fn frame(app: &mut VectorcraftApp, events: Vec<Event>) -> TreeUpdate {
    frame_with_focus(app, events, true)
}

fn frame_with_focus(app: &mut VectorcraftApp, events: Vec<Event>, focused: bool) -> TreeUpdate {
    let ctx = app.ui_ctx.clone().expect("a window context");
    let time = ctx.input(|i| i.time) + 0.1;
    let raw = RawInput {
        events,
        time: Some(time),
        screen_rect: Some(Rect::from_min_size(Pos2::ZERO, egui::vec2(1400.0, 900.0))),
        focused,
        ..Default::default()
    };
    crate::testing::app_frame(app, &ctx, raw).platform_output.accesskit_update.expect("an accessibility tree")
}

/// Frames until the dialog's layout holds still, with the font list read.
fn settled(app: &mut VectorcraftApp) -> TreeUpdate {
    for _ in 0..5 {
        frame(app, vec![]);
        app.font_downloads.join();
    }
    frame(app, vec![])
}

/// An injected click on Download, as the control channel sends one, is an agent's; the person's own click allows
/// downloads and downloads the font.
#[test]
fn only_the_persons_click_on_download_allows_downloads() {
    let store = Fake::new(Access::NotChosen);
    let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
    app.font_downloads.set_store(store.clone());
    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    app.run("text.create", json!({"x": 10, "y": 40, "text": "Type", "font": "Zz Static"})).unwrap();
    app.run("ui.missingFontsDialog", json!({})).unwrap();
    let name = "Download Zz Static Regular";
    let tree = settled(&mut app);
    let labels: Vec<&str> = tree.nodes.iter().filter_map(|(_, n)| n.label()).collect();
    assert!(labels.iter().any(|l| l.contains("Google Fonts") && l.contains("Apache-2.0")), "the source and the license: {labels:?}");

    let ctx = app.ui_ctx.clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.click", json!({"control": {"name": name}}));
    let _ = crate::control::handle(&mut app, &ctx, &request);
    let tree = settled(&mut app);
    assert_eq!(field(&app, "downloadError"), json!(font_downloads::ONLY_THE_PERSON));
    assert_eq!((store.access(), installed(&store)), (Access::NotChosen, vec![]));

    let bounds = tree.nodes.iter().find(|(_, n)| n.label() == Some(name)).and_then(|(_, n)| n.bounds()).expect("the Download button");
    let at = Pos2::new((bounds.x0 + bounds.x1) as f32 * 0.5, (bounds.y0 + bounds.y1) as f32 * 0.5);
    frame(&mut app, vec![Event::PointerMoved(at)]);
    for pressed in [true, false] {
        frame(&mut app, vec![Event::PointerButton { pos: at, button: PointerButton::Primary, pressed, modifiers: Modifiers::NONE }]);
    }
    settled(&mut app);
    assert_eq!((store.access(), installed(&store)), (Access::On, vec!["Zz Static".to_string()]));
}
