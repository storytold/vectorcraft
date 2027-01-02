use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use craft::host::Jobs;
use craft::ui::dialog::{DialogHost, dialog_id};
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::findfiles::{Rules, real_path};
use vectorcraft_engine::file_access::{AutomationRoots, confine};
use vectorcraft_text::FontDb;

use super::*;
use crate::dialogs::missing_fonts::KIND;
use crate::tests_folder::Folder;

include!("../../../tests/support/dialogs/missing_fonts/beside/tests.rs");

#[test]
fn use_for_this_document_uses_the_fonts_beside_it_until_it_closes() {
    let (root, mut app, doc) = opened("all", &["Besideall One"], &["Besideall One"], false);
    let f = fields(&app).expect("the font is missing");
    assert_eq!((&f["canUseForDocument"], f.get("useForDocument")), (&json!(true), None), "{f}");
    assert!(ask(&app, json!("yes")).is_err());
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(app.document_fonts.is_empty(), "read");
    assert_eq!(missing(&mut app), json!(0), "{}", app.ui.status);
    assert!(app.ui.status.contains("1 font next to the document is used"), "{}", app.ui.status);
    assert!(fields(&app).is_none(), "nothing is missing: the dialog stays closed");
    assert!(!app.session.active().unwrap().is_dirty());
    assert_eq!(std::fs::read_dir(root.join("Fonts")).unwrap().count(), 1, "nothing is copied");

    app.run("file.close", json!({})).unwrap();
    open(&mut app, &doc);
    assert!(fields(&app).is_some(), "the font was released with the document");
}

#[test]
fn confirming_document_fonts_outside_the_read_roots_is_refused() {
    let (root, mut app, _) = opened("denied", &["Besideblock A"], &["Besideblock A"], false);
    let allowed = root.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    confine(Some(&roots), || ask(&app, json!(true))).unwrap();

    let ctx = app.ui_ctx.clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({}));
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert_eq!(reply["ok"], false, "{reply}");
    assert!(reply["error"].as_str().unwrap().contains("readable Fonts folder"), "{reply}");
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert_eq!(missing(&mut app), json!(1));

    let mut panel = crate::tests::panel_harness::Panel::new(app, |app, ui| {
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|host| host.run(ui));
        }
        crate::dialogs::host::pump(app, ui.ctx());
    });
    panel.app().run("ui.missingFontsDialog", json!({})).unwrap();
    confine(Some(&roots), || {
        ask(&panel.app(), json!(true)).unwrap();
        ask(&panel.app(), json!(false)).unwrap();
    });
    assert!(fields(&panel.app()).unwrap().get("useForDocument").is_none());
    panel.click("Use for This Document");
    assert_eq!(missing(&mut panel.app()), json!(0));
}

#[test]
fn a_refused_batch_keeps_the_requests_as_they_were() {
    let (root, app, _) = opened("batch", &["Besidebatch A"], &["Besidebatch A"], false);
    let ctx = app.ui_ctx.clone().unwrap();
    let refused = |field: &str, value: Value| {
        let fields = [(field.to_string(), value), ("chosen".to_string(), json!(true))];
        host(&app, |h| h.set_json_fields(&ctx, dialog_id(KIND), &fields)).unwrap_err()
    };
    let before = fields(&app).unwrap();
    for (field, value) in [("useForDocument", json!(true)), ("searchFolder", json!(root.to_string_lossy())), ("discard", json!(true))] {
        assert!(refused(field, value).contains("chosen"));
        assert_eq!(fields(&app).unwrap(), before, "{field}");
    }

    // An earlier request keeps the scope of the caller that made it.
    let allowed = root.join("allowed");
    std::fs::create_dir(&allowed).unwrap();
    let roots = AutomationRoots::new(&[&allowed], &[]).unwrap().unwrap();
    confine(Some(&roots), || ask(&app, json!(true))).unwrap();
    refused("discard", json!(true));
    let scope = host(&app, |h| h.get::<super::super::MissingFontsDialog>().unwrap().state.beside.asked.clone()).unwrap();
    assert!(scope.run(|| vectorcraft_engine::file_access::check_read(&root.join("Fonts").to_string_lossy())).is_err());
}

/// A font that isn't there is asked about again, without the button: the folder was looked in.
#[test]
fn the_dialog_comes_back_for_the_fonts_that_are_not_beside_the_document() {
    let (root, mut app, _) = opened("some", &["Besidesome On", "Besidesome Tw"], &["Besidesome On"], false);
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(app.document_fonts.is_empty(), "read");
    let f = fields(&app).expect("one font is still missing");
    assert_eq!((f["fonts"].as_array().unwrap().len(), &f["fonts"][0]["family"]), (1, &json!("Besidesome Tw")), "{f}");
    assert_eq!(f["canUseForDocument"], json!(false));
    assert!(ask(&app, json!(true)).is_err_and(|e| e.contains("wasn't looked in")));
    assert_eq!(app.run("text.documentFonts", json!({})).unwrap()["looked"], json!(true));

    let ctx = app.ui_ctx.clone().unwrap();
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    pump(&mut app);
    let other = root.join("other");
    std::fs::create_dir_all(other.join("Fonts")).unwrap();
    app.run("document.save", json!({"path": other.join("doc.vectorcraft")})).unwrap();

    crate::dialogs::missing_fonts::open_command(&mut app, None).unwrap();
    let f = fields(&app).expect("one font is still missing after Save As");
    assert_eq!(f["canUseForDocument"], json!(true));
    assert!(ask(&app, json!(true)).is_ok());
    assert_eq!(app.run("text.documentFonts", json!({})).unwrap()["looked"], json!(false));
}

#[test]
fn a_search_that_ran_out_of_time_can_be_asked_for_again() {
    use std::time::Duration;
    use vectorcraft_engine::cmd::documentfonts::{SearchClock, set_search_clock};

    let family = "Besidelate AA";
    let (_root, mut app, _) = opened("late", &[family], &[family], false);
    set_search_clock(SearchClock::Fixed(Duration::MAX));
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert_eq!(missing(&mut app), json!(1));
    assert_eq!(fields(&app).expect("the dialog comes back")["canUseForDocument"], json!(true));

    set_search_clock(SearchClock::Fixed(Duration::ZERO));
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert_eq!(missing(&mut app), json!(0));
}

#[test]
fn a_new_missing_font_offers_to_search_the_same_folder_again() {
    let (before, after) = ("Besideagain A", "Besideagain B");
    let (_root, mut app, _) = opened("again", &[before], &[after], true);
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], false);

    let ctx = app.ui_ctx.clone().unwrap();
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    pump(&mut app);
    app.run("text.create", json!({"x": 10, "y": 80, "text": "More type", "font": after})).unwrap();
    crate::dialogs::missing_fonts::open_command(&mut app, None).unwrap();

    assert_eq!(app.run("text.documentFonts", json!({})).unwrap()["looked"], true);
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], true);
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert_eq!(missing(&mut app), json!(1));
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], false);
}

#[test]
fn using_the_fonts_next_to_the_document_waits_for_the_folder_search() {
    let (_root, mut app, _) = opened("search-beside", &["Besidesrch AA"], &[], false);
    assert_eq!(fields(&app).unwrap()["canUseForDocument"], true);
    host(&app, |h| {
        let dialog = h.get_mut::<super::super::MissingFontsDialog>().unwrap();
        dialog.state.status.insert("state".into(), json!("searching"));
    });
    ask(&app, json!(true)).unwrap();

    let ctx = app.ui_ctx.clone().unwrap();
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({}));
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert!(reply["error"].as_str().unwrap().contains("a font folder search is running"), "{reply}");
    assert!(!host(&app, |h| h.confirm_by_id(&ctx, dialog_id(KIND))));
    assert_eq!(fields(&app).unwrap()["state"], "searching");
}

#[test]
fn a_font_change_restarts_the_pending_read() {
    let (before, after) = ("Besideedit AA", "Besideedit BB");
    let (_root, mut app, _) = opened("edit", &[before], &[before, after], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let st = app.session.active().unwrap();
    let uid = st.uid;
    let mut id = None;
    st.doc.walk(|n| {
        if matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)) {
            id = Some(n.id.0);
        }
    });
    start(&mut app, uid).unwrap();
    app.run("text.setStyle", json!({"id": id.unwrap(), "font": after})).unwrap();

    held.run_one();
    assert!(finish(&mut app).is_empty());
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    assert!(!FontDb::global().has_family(before));
    held.run_one();
    assert_eq!(finish(&mut app), [uid]);
    assert_eq!(missing(&mut app), json!(0));
}

/// The open dialog holds the filter until the font read finishes. The fonts then wait for the filter's result.
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fonts_read_during_a_filter_wait_for_its_result() {
    if !crate::testing::in_own_process("dialogs::missing_fonts::beside::tests::fonts_read_during_a_filter_wait_for_its_result") {
        return;
    }

    let (_root, mut app, _) = opened("filter", &["Besidefilt AA"], &["Besidefilt AA"], false);
    let uid = app.session.active().unwrap().uid;
    let jobs = crate::tests::plugin_runs::start_held_filter(&mut app);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    start(&mut app, uid).unwrap();
    assert!(fields(&app).is_some(), "the dialog is open");
    jobs.run_all();
    assert!(finish(&mut app).is_empty());
    crate::plugin_runs::poll(&mut app);
    assert!(crate::plugin_runs::any_running(&app), "the filter waits for the read");
    assert!(app.session.active().unwrap().history.undo.is_empty(), "the filter has not applied its result");

    held.run_one();
    assert!(finish(&mut app).is_empty());
    assert_eq!((app.document_fonts.len(), missing(&mut app)), (1, json!(1)), "the fonts wait");

    crate::plugin_runs::poll(&mut app);
    assert!(!crate::plugin_runs::any_pending(&app), "the open dialog does not hold the filter");
    assert_eq!(app.session.active().unwrap().history.undo.len(), 1, "the filter's result is applied: {}", app.ui.status);
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert_eq!(missing(&mut app), json!(0));
    assert!(fields(&app).is_none(), "the dialog closes: no font is missing");
}

#[test]
fn a_completed_folder_read_waits_for_a_font_wheel_run_to_be_canceled() {
    use std::time::Duration;

    use craft::behavior::{CancelReason, EditEvent, GestureId, Mixed};

    if !crate::testing::in_own_process("dialogs::missing_fonts::beside::tests::a_completed_folder_read_waits_for_a_font_wheel_run_to_be_canceled") {
        return;
    }

    let family = "Besidewheel A";
    let (_root, mut app, _) = opened("wheel", &[family], &[family], false);
    let uid = app.session.active().unwrap().uid;
    let text = app.session.execute("text.create", &json!({"x": 10, "y": 80, "text": "Type", "font": "Inter"})).unwrap();
    app.session.execute("select.set", &json!({"ids": [text["id"]]})).unwrap();
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    let wheel = GestureId::new(1);
    crate::font_menu::apply_family(&mut app, EditEvent::begin(wheel, Mixed::Same("Inter".into()), "Font Family".into(), None), None);
    crate::font_menu::apply_family(&mut app, EditEvent::update(wheel, "Source Serif 4".into()), None);
    assert!(crate::font_menu::wheel_previews(&app));
    held.run_one();

    let ctx = app.ui_ctx.clone().unwrap();
    for _ in 0..8 {
        if !ctx.has_requested_repaint() {
            break;
        }
        ctx.run_ui(Default::default(), |_| {}).textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint(), "the window settles");
    let mut frame = ctx.run_ui(Default::default(), |_| assert!(finish(&mut app).is_empty()));
    frame.textures_delta.clear();
    let delay = frame.viewport_output[&egui::ViewportId::ROOT].repaint_delay;
    assert!(delay <= Duration::from_millis(100), "a frame looks for the end of the run");
    assert!(!FontDb::global().has_family(family), "the font waits for the run");

    crate::font_menu::apply_family(&mut app, EditEvent::cancel(wheel, CancelReason::Escape, None), None);
    assert_eq!(finish(&mut app), [uid]);
    assert_eq!(missing(&mut app), json!(0));
}

#[cfg(not(target_arch = "wasm32"))]
#[test]
fn fonts_read_for_another_document_refresh_the_open_dialog_after_a_filter() {
    if !crate::testing::in_own_process(
        "dialogs::missing_fonts::beside::tests::fonts_read_for_another_document_refresh_the_open_dialog_after_a_filter",
    ) {
        return;
    }

    let (shared, missing_family) = ("Besidecross A", "Besidecross B");
    let (_root, mut app, _) = opened("cross-filter", &[shared], &[shared], false);
    let uid = app.session.active().unwrap().uid;
    let ctx = app.ui_ctx.clone().unwrap();
    assert!(host(&app, |h| h.cancel_by_id(&ctx, dialog_id(KIND))));
    pump(&mut app);

    app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
    for (i, family) in [shared, missing_family].into_iter().enumerate() {
        app.run("text.create", json!({"x": 10, "y": 40 + 40 * i, "text": "Type", "font": family})).unwrap();
    }
    let active = app.session.active().unwrap();
    assert_ne!(active.uid, uid);
    let undo = active.history.undo.len();
    let jobs = crate::tests::plugin_runs::start_held_filter(&mut app);
    crate::dialogs::missing_fonts::open_command(&mut app, None).unwrap();
    assert_eq!(fields(&app).unwrap()["fonts"].as_array().unwrap().len(), 2);
    start(&mut app, uid).unwrap();
    jobs.run_all();
    assert!(finish(&mut app).is_empty());
    assert_eq!((app.document_fonts.len(), missing(&mut app)), (1, json!(2)), "the fonts wait");

    crate::plugin_runs::poll(&mut app);
    assert!(!crate::plugin_runs::any_pending(&app), "the open dialog does not hold the filter");
    assert_eq!(app.session.active().unwrap().history.undo.len(), undo + 1, "the filter's result is applied: {}", app.ui.status);
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert!(FontDb::global().has_family(shared));
    let f = fields(&app).expect("the active document's dialog stays open");
    assert_eq!((f["fonts"].as_array().unwrap().len(), &f["fonts"][0]["family"]), (1, &json!(missing_family)), "{f}");
}

/// A dialog opened again while the fonts are read lists the ones the document still misses once they are used.
#[test]
fn a_dialog_opened_during_the_read_lists_the_fonts_still_missing() {
    let (_root, mut app, _) = opened("reopened", &["Besidereop AA", "Besidereop BB"], &["Besidereop AA"], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert_eq!(app.document_fonts.len(), 1, "the read is under way");
    crate::dialogs::missing_fonts::open_command(&mut app, None).unwrap();
    assert_eq!(fields(&app).unwrap()["fonts"].as_array().unwrap().len(), 2);
    ask(&app, json!(true)).unwrap();

    held.run_one();
    pump(&mut app);
    let f = fields(&app).expect("one font is still missing");
    assert_eq!((f["fonts"].as_array().unwrap().len(), &f["fonts"][0]["family"]), (1, &json!("Besidereop BB")), "{f}");
    assert_eq!(f["canUseForDocument"], json!(false), "the folder was looked in");
    assert_eq!(f["useForDocument"], json!(true));
    assert!(app.ui.pending_fonts.is_empty(), "the document does not ask twice");

    let ctx = app.ui_ctx.clone().unwrap();
    assert!(!host(&app, |h| h.confirm_by_id(&ctx, dialog_id(KIND))));
    let (request, _reply) = craft::automation::ControlRequest::new("ui.dialog.confirm", json!({}));
    let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("confirm answered later") };
    assert_eq!(reply, json!({"ok": false, "error": NOT_OFFERED}));
}

#[test]
fn saving_in_a_different_folder_restarts_the_pending_read_there() {
    let family = "Besidesave AA";
    let (root, mut app, _) = opened("save", &[family], &[family], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let uid = app.session.active().unwrap().uid;
    start(&mut app, uid).unwrap();
    let other = root.join("other");
    let new_font = other.join("Fonts").join("New.ttf");
    std::fs::create_dir_all(other.join("Fonts")).unwrap();
    std::fs::write(&new_font, vectorcraft_testkit::fonts::renamed(family)).unwrap();
    app.run("document.save", json!({"path": other.join("doc.vectorcraft")})).unwrap();

    held.run_one();
    assert!(finish(&mut app).is_empty());
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    held.run_one();
    assert_eq!(finish(&mut app), [uid]);
    let r = app.run("text.documentFonts", json!({})).unwrap();
    assert_eq!(r["fonts"][0]["file"], json!(new_font), "{r}");
}

#[test]
fn saving_without_a_fonts_folder_discards_the_pending_read() {
    let family = "Besidegone AA";
    let (root, mut app, _) = opened("gone", &[family], &[family], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(fields(&app).is_none());
    let other = root.join("other");
    std::fs::create_dir(&other).unwrap();
    app.run("document.save", json!({"path": other.join("doc.vectorcraft")})).unwrap();

    held.run_one();
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert_eq!(app.ui.status, "There is no Fonts folder next to the document");
    assert_eq!(fields(&app).expect("the dialog comes back")["canUseForDocument"], json!(false));
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    assert!(!FontDb::global().has_family(family));
}

#[test]
fn a_document_closed_while_its_fonts_are_read_leaves_nothing_loaded() {
    let (_root, mut app, _) = opened("closed", &["Besideclose A"], &["Besideclose A"], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let uid = app.session.active().unwrap().uid;
    start(&mut app, uid).unwrap();
    assert!(finish(&mut app).is_empty() && app.document_fonts.len() == 1, "not read yet");
    app.session.execute("file.close", &json!({})).unwrap();
    assert_eq!(app.ui.status, READING);
    held.run_one();
    assert!(finish(&mut app).is_empty() && app.document_fonts.is_empty(), "no document to ask about");
    assert!(app.ui.status.is_empty());
    assert!(!FontDb::global().has_family("Besideclose A"));
    assert!(start(&mut app, uid).is_err_and(|e| e.contains("no longer open")));
}

#[test]
fn a_revert_discards_the_pending_font_read() {
    let family = "Besiderevrt A";
    let (_root, mut app, _) = opened("revert", &[family], &[family], false);
    let held = Arc::new(Held::default());
    with_jobs(&mut app, held.clone());
    let st = app.session.active().unwrap();
    let (uid, reverts) = (st.uid, st.reverts);
    ask(&app, json!(true)).unwrap();
    confirm(&mut app);
    assert!(fields(&app).is_none());

    // Revert is there only for a document with unsaved changes.
    app.session.execute("shape.rectangle", &json!({"x": 0, "y": 0, "width": 10, "height": 10})).unwrap();
    app.session.execute("file.revert", &json!({})).unwrap();
    let st = app.session.active().unwrap();
    assert_eq!(st.uid, uid);
    assert_ne!(st.reverts, reverts);

    held.run_one();
    pump(&mut app);
    assert!(app.document_fonts.is_empty());
    assert!(app.ui.status.is_empty());
    assert_eq!(fields(&app).expect("the dialog comes back")["canUseForDocument"], json!(true));
    assert!(!documentfonts::looked_in_current_folder(app.session.active().unwrap()));
    assert!(!FontDb::global().has_family(family));
}

/// The button is drawn only where it is offered.
#[test]
fn the_button_is_drawn_where_the_folder_was_not_looked_in() {
    for offered in [true, false] {
        let mut shown = false;
        let mut out = crate::testing::ui_context().run_ui(Default::default(), |ui| {
            let before = ui.min_rect();
            Part { offered, asked: None }.button(ui, true);
            shown = ui.min_rect() != before;
        });
        out.textures_delta.clear();
        assert_eq!(shown, offered);
    }
}

#[test]
fn the_status_tells_how_many_fonts_are_used_and_the_first_note() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    status(&mut app, &json!({"fonts": [], "notes": []}));
    assert!(app.ui.status.starts_with("No matching fonts"));
    let reply = json!({"fonts": [{}, {}], "notes": ["A Regular is drawn from b.ttf"]});
    status(&mut app, &reply);
    assert!(app.ui.status.starts_with("2 fonts next to the document"));
    assert!(app.ui.status.ends_with("; 1 note: A Regular is drawn from b.ttf"));
}

#[test]
fn the_status_keeps_every_note_for_the_hover() {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    let notes = ["A Regular is drawn from b.ttf", "c.ttf could not be read", "d.ttf could not be read"];
    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    let ru = crate::i18n::tests::lang("ru");
    crate::i18n::in_language(ru, || status(&mut app, &json!({"fonts": [{}], "notes": notes, "warning": warning})));
    let used = "1 font next to the document is used while it is open; 3 notes: A Regular is drawn from b.ttf";
    assert_eq!(app.ui.status, format!("{warning} {used}"), "the message is kept in English");
    assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), notes.map(str::to_string).to_vec())));
    // The status bar translates the warning and the count each by itself.
    let russian = [warning, used].map(|text| crate::i18n::message(ru, text));
    assert_ne!(russian[0], warning);
    assert_eq!(crate::i18n::in_language(ru, || crate::chrome::status_message(&app)), russian.join(" "));
}
