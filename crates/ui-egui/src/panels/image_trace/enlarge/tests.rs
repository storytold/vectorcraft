//! AI Enlarge's row, in the Image Trace panel, Quick Actions and Properties, over stand-ins for the model and the
//! account.

use craft::behavior::Mixed;
use vectorcraft_engine::Session;

use super::*;
use crate::ai_enlarge::tests::{Does, GIVE_UP, Stand, place, stand};
use crate::artcraft_account::stand_in;
use crate::panels::properties;
use crate::tests::panel_harness::Panel;

const ROW: &str = "AI Enlarge";

/// A document with a picture `width` pixels wide selected, and a person who is `signed_in`.
pub(super) fn app(width: u32, signed_in: bool, does: Does) -> (VectorcraftApp, std::sync::Arc<Stand>) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    place(&mut app, width);
    stand_in::person(&mut app, signed_in);
    let (stand, _) = stand(&mut app, does);
    ai_enlarge::tick(&mut app);
    (app, stand)
}

fn stored(panel: &Panel) -> Value {
    crate::panels::first_selected(&panel.app()).unwrap().extras().trace.as_deref().cloned().unwrap_or_default()
}

fn on(panel: &Panel) -> bool {
    panel.toggled(ROW) == Some(Mixed::Same(true))
}

/// The row's line for a picture `width` pixels wide with the settings of `preset`.
fn line(width: u32, signed_in: bool, preset: &str) -> Line {
    let (mut app, _) = app(width, signed_in, Does::Enlarges);
    let params = super::super::find_preset(&presets(&mut app).presets, preset).unwrap().1.clone();
    let target = target(&mut app);
    row(&mut app, &target, &params).unwrap().line
}

/// Before the account page has read the account, the shared list says whether somebody is signed in. The list is asked
/// once each time the window gets the focus, and the account is left for the page to read.
#[test]
fn the_row_asks_the_shared_list_while_the_account_is_not_read() {
    for (listed, line) in [(true, Line::About), (false, Line::SignIn)] {
        let (mut app, _) = app(20, !listed, Does::Enlarges);
        stand_in::unread(&mut app, listed);
        let shown = row_of_selection(&mut app).unwrap();
        assert_eq!((shown.line, shown.signed_out), (line, !listed));
        stand_in::unread(&mut app, !listed);
        assert_eq!(row_of_selection(&mut app), Some(shown), "asked once");
        come_back(&mut app);
        assert_eq!(row_of_selection(&mut app).unwrap().signed_out, listed, "another app signed in or out");
    }
}

/// The person comes back to the window.
fn come_back(app: &mut VectorcraftApp) {
    let input = egui::RawInput { events: vec![egui::Event::WindowFocused(true)], ..Default::default() };
    egui::Context::default().run_ui(input, |ui| artcraft_account::tick(app, ui.ctx())).textures_delta.clear();
    ai_enlarge::tick(app);
}

/// An account that the page has read counts until another app signs in or out.
#[test]
fn a_sign_in_or_out_in_another_app_counts_once_the_person_is_back() {
    for signed_in in [true, false] {
        let (mut app, _) = app(20, !signed_in, Does::Enlarges);
        come_back(&mut app);
        assert_eq!(row_of_selection(&mut app).unwrap().signed_out, signed_in, "nothing changed");
        stand_in::elsewhere(&mut app, signed_in);
        come_back(&mut app);
        assert_eq!(row_of_selection(&mut app).unwrap().signed_out, !signed_in);
        let made = app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": true}})).unwrap();
        assert_eq!(made["enlarge"], if signed_in { "used" } else { "signedOut" });
    }
}

/// The next picture takes a sign-in or a sign-out in another app at once: a script can trace while the window does not
/// have the focus.
#[test]
fn a_sign_in_or_out_in_another_app_counts_for_the_next_picture() {
    for signed_in in [true, false] {
        let (mut app, _) = app(20, !signed_in, Does::Enlarges);
        stand_in::elsewhere(&mut app, signed_in);
        ai_enlarge::tick(&mut app);
        let made = app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": true}})).unwrap();
        assert_eq!(made["enlarge"], if signed_in { "used" } else { "signedOut" });
    }
}

/// The box changed while a picture is traced with a saved preset keeps the settings that the trace started with, though
/// the preset was changed or deleted since.
#[test]
fn the_box_keeps_the_settings_of_a_running_trace() {
    for delete in [false, true] {
        let (mut app, _) = app(20, true, Does::Takes);
        app.trace_runs.off_the_ui_thread = true;
        app.run("imageTrace.presets.save", json!({"name": "Mine", "preset": "Default", "params": {"threshold": 90}})).unwrap();
        crate::trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Mine"}), false).unwrap();
        if delete {
            app.run("imageTrace.presets.delete", json!({"name": "Mine"})).unwrap();
        } else {
            app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"threshold": 200}})).unwrap();
        }
        set(&mut app, false);
        assert!(crate::trace_runs::wait_until_done(&mut app, GIVE_UP), "the traces end");
        crate::trace_runs::poll(&mut app);
        let trace = crate::panels::first_selected(&app).unwrap().extras().trace.as_deref().cloned().unwrap_or_default();
        assert_eq!((&trace["params"]["threshold"], &trace["params"]["enlarge"]), (&json!(90), &json!(false)), "deleted: {delete}");
        assert_eq!(trace["preset"], "Custom");
    }
}

#[test]
fn the_line_says_why_a_picture_is_not_enlarged() {
    assert_eq!(line(512, true, "Default"), Line::About);
    assert_eq!(line(513, true, "Default"), Line::TooLarge);
    assert_eq!(line(64, true, "High Fidelity Photo"), Line::Photo);
    assert_eq!(line(64, false, "Default"), Line::SignIn);
    // Signing in would not help either of these.
    assert_eq!(line(513, false, "Default"), Line::TooLarge);
    assert_eq!(line(64, false, "Low Fidelity Photo"), Line::Photo);
}

/// The web, a nightly and a window with Use ArtCraft in This App turned off have no row.
#[test]
fn there_is_no_row_without_a_model_or_an_account() {
    let hidden: [fn(&mut VectorcraftApp); 3] =
        [|app| app.services.enlarger = None, |app| app.services.artcraft = None, |app| app.ui.artcraft.on = false];
    for hide in hidden {
        let (mut app, _) = app(20, true, Does::Enlarges);
        hide(&mut app);
        let panel = Panel::new(app, super::super::show);
        assert!(panel.shows("Enhanced") && !panel.shows(ROW));
    }
}

/// The picture's box follows the preference. An Image Trace object keeps its own, is traced again with a new one, and
/// keeps its preset.
#[test]
fn the_box_is_the_objects_and_changing_it_traces_again() {
    let (app, stand) = app(20, true, Does::Enlarges);
    let mut panel = Panel::new(app, super::super::show);
    assert!(on(&panel));
    panel.click("Enhanced");
    panel.click("Trace");
    assert_eq!(stored(&panel)["info"]["enlarge"], "used");
    panel.click(ROW);
    assert!(!on(&panel));
    let made = stored(&panel);
    assert_eq!((&made["params"]["enlarge"], &made["preset"]), (&json!(false), &json!("Default")));
    assert_eq!(made["info"]["enlarge"], Value::Null);
    assert_eq!(panel.toggled("Enhanced"), Some(Mixed::Same(true)), "AI Enlarge belongs to no preset");
    // The next picture starts as the box was left.
    place(&mut panel.app(), 24);
    panel.frame();
    assert!(!on(&panel));
    panel.click("Trace");
    assert_eq!(stored(&panel)["params"]["enlarge"], Value::Null);
    assert_eq!(stand.asked.lock().unwrap().len(), 1);
}

/// An object traced before there was AI Enlarge stays without it, also where the preference is on.
#[test]
fn an_object_that_says_nothing_shows_it_off_and_is_left_alone() {
    let (mut app, stand) = app(20, true, Does::Enlarges);
    app.session.execute("imageTrace.make", &json!({"preset": "Default"})).unwrap();
    let undos = app.session.doc().unwrap().history.undo.len();
    let panel = Panel::new(app, super::super::show);
    assert!(!on(&panel));
    assert_eq!(panel.app().session.doc().unwrap().history.undo.len(), undos);
    assert!(stand.asked.lock().unwrap().is_empty());
}

/// Choosing a preset, and Enhanced, keep the box as it is.
#[test]
fn a_preset_that_says_nothing_keeps_the_box() {
    let (app, _) = app(20, true, Does::Enlarges);
    let mut panel = Panel::new(app, super::super::show);
    panel.click(ROW);
    panel.click("Auto Color");
    assert!(!on(&panel));
    panel.click("Enhanced");
    assert!(!on(&panel));
    assert_eq!(panel.app().ui.image_trace_panel.shown.preset, "Auto Color");
}

#[test]
fn signed_out_the_row_offers_the_sign_in_and_trace_works() {
    let (app, stand) = app(20, false, Does::Enlarges);
    let mut panel = Panel::new(app, super::super::show);
    assert!(on(&panel) && panel.shows("Sign in to ArtCraft to use it. You can trace without it. No credits used."));
    panel.click("Trace");
    assert_eq!(stored(&panel)["info"]["enlarge"], "signedOut");
    assert!(stand.asked.lock().unwrap().is_empty());
    panel.click("Sign In");
    assert_eq!(crate::prefs_dialog::page(&panel.app()), Some(artcraft_account::PAGE));
}

/// Signing in does not trace again by itself: the row says that this trace went without it, and offers to.
#[test]
fn a_trace_from_before_the_sign_in_can_be_made_again() {
    let (app, _) = app(20, false, Does::Enlarges);
    let mut panel = Panel::new(app, super::super::show);
    panel.click("Trace");
    stand_in::person(&mut panel.app(), true);
    ai_enlarge::tick(&mut panel.app());
    panel.frame();
    assert!(panel.shows("Traced without AI Enlarge, since nobody was signed in."));
    panel.click("Try Again");
    assert_eq!(stored(&panel)["info"]["enlarge"], "used");
    assert!(!panel.shows("Try Again"));
}

/// The box counts for the first trace of a picture while it runs: the trace starts again with it.
#[test]
fn the_box_changes_the_first_trace_while_it_runs() {
    let (app, stand) = app(20, true, Does::Takes);
    let mut panel = Panel::new(app, super::super::show);
    panel.app().trace_runs.off_the_ui_thread = true;
    panel.click("Enhanced");
    panel.click("Trace");
    panel.click(ROW);
    assert!(!on(&panel));
    assert!(crate::trace_runs::wait_until_done(&mut panel.app(), GIVE_UP), "the traces end");
    crate::trace_runs::poll(&mut panel.app());
    panel.frame();
    let made = stored(&panel);
    assert_eq!((&made["params"]["enlarge"], &made["info"]["enlarge"], &made["preset"]), (&json!(false), &Value::Null, &json!("Default")));
    assert!(!on(&panel));
    assert_eq!(panel.toggled("Enhanced"), Some(Mixed::Same(true)), "the rest of its settings stay");
    assert!(stand.asked.lock().unwrap().len() <= 1);
}

/// So it does for a trace with a preset that has AI Enlarge on, and for the box outside the panel that started it.
#[test]
fn the_box_goes_over_the_preset_of_a_running_trace() {
    for from_panel in [false, true] {
        let (mut app, _) = app(20, true, Does::Takes);
        app.trace_runs.off_the_ui_thread = true;
        app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"enlarge": true}})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        if from_panel {
            panel.click("Preset");
            panel.click("Mine");
            panel.click("Trace");
        } else {
            crate::trace_runs::start(&mut panel.app(), "imageTrace.make", json!({"preset": "Mine"}), false).unwrap();
        }
        set(&mut panel.app(), false);
        assert!(crate::trace_runs::wait_until_done(&mut panel.app(), GIVE_UP), "the traces end");
        crate::trace_runs::poll(&mut panel.app());
        panel.frame();
        assert_eq!((&stored(&panel)["params"]["enlarge"], on(&panel)), (&json!(false), false), "{from_panel}");
    }
}

/// Automation can't start a sign-in from the row.
#[test]
fn an_injected_press_of_sign_in_opens_nothing() {
    let (mut app, _) = app(20, false, Does::Enlarges);
    app.ui.answering_control = true;
    artcraft_account::ask_sign_in(&mut app);
    assert_eq!(crate::prefs_dialog::page(&app), None);
}

/// A picture that could not be enlarged says so in the row, and Try Again traces it again.
#[test]
fn try_again_traces_the_picture_again() {
    let (app, stand) = app(20, true, Does::Fails);
    let mut panel = Panel::new(app, super::super::show);
    panel.click("Trace");
    assert!(panel.shows(ENLARGE_FAILED));
    stand.does(Does::Enlarges);
    panel.click("Try Again");
    assert_eq!(stored(&panel)["info"]["enlarge"], "used");
    assert!(!panel.shows("Try Again") && !panel.shows(ENLARGE_FAILED));
}

/// Without the model's file, a picture that is not traced yet says so and offers another try. An object that was
/// enlarged before is not told that it wasn't.
#[test]
fn a_missing_file_is_not_said_of_an_enlarged_object() {
    let (mut app, stand) = app(20, true, Does::Enlarges);
    let enlarged = app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": true}})).unwrap()["id"].clone();
    place(&mut app, 24);
    stand.does(Does::NoFile);
    app.trace_runs.off_the_ui_thread = true;
    crate::trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
    assert!(crate::trace_runs::wait_until_done(&mut app, GIVE_UP), "the trace ends");
    crate::trace_runs::poll(&mut app);
    assert_eq!(row_of_selection(&mut app).unwrap().line, Line::Failed);
    place(&mut app, 28);
    assert_eq!(row_of_selection(&mut app).unwrap().line, Line::NoModel);
    app.run("select.set", json!({"ids": [enlarged]})).unwrap();
    assert_eq!(row_of_selection(&mut app).unwrap().line, Line::About);
}

/// Before the trace, the panel and Quick Actions show the same box for the same picture.
#[test]
fn the_panel_follows_the_box_in_quick_actions() {
    let (app, stand) = app(20, true, Does::Enlarges);
    let mut panel = Panel::new(app, super::super::show);
    panel.click(ROW);
    assert!(!on(&panel));
    set(&mut panel.app(), true);
    panel.frame();
    assert!(on(&panel));
    panel.click("Trace");
    assert_eq!((&stored(&panel)["info"]["enlarge"], stand.asked.lock().unwrap().len()), (&json!("used"), 1));
}

/// What stands below the row stays where it is, whatever the line says.
#[test]
fn the_rows_below_do_not_move_with_the_line() {
    let top = |signed_in, does, trace: bool| {
        let (app, _) = app(20, signed_in, does);
        let mut panel = Panel::new(app, super::super::show);
        if trace {
            panel.click("Trace");
        }
        panel.rect("Press and hold to view the source image").top()
    };
    let about = top(true, Does::Enlarges, false);
    assert_eq!(top(false, Does::Enlarges, false), about, "signed out");
    assert_eq!(top(true, Does::Fails, true), about, "failed");
}

/// The way to a trace that does not pass the Image Trace panel has the row too: Quick Actions and Properties, for a
/// picture and then for its Image Trace object.
#[test]
fn quick_actions_and_properties_have_the_row() {
    let quick: fn(&mut VectorcraftApp, &mut Ui) = properties::show_quick_actions;
    for (draw, traced) in [(quick, false), (properties::show, false), (properties::show, true)] {
        let (mut app, stand) = app(20, true, Does::Enlarges);
        if traced {
            app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": true}})).unwrap();
        }
        let mut panel = Panel::new(app, draw);
        assert!(on(&panel));
        panel.click(ROW);
        assert!(!on(&panel) && !panel.app().ui.image_trace_enlarge);
        if traced {
            assert_eq!((&stored(&panel)["params"]["enlarge"], &stored(&panel)["preset"]), (&json!(false), &json!("Default")));
        } else {
            assert_eq!(stored(&panel), Value::Null, "a picture waits for Image Trace");
            assert!(stand.asked.lock().unwrap().is_empty());
        }
    }
}

/// The box in Properties shows what the running trace of an Image Trace object was asked for, so a second press takes
/// it back. After Cancel it is as the object has it.
#[test]
fn the_box_in_properties_shows_the_setting_of_the_running_trace() {
    for cancel in [false, true] {
        let (mut app, _) = app(20, true, Does::Takes);
        app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": false}})).unwrap();
        app.trace_runs.off_the_ui_thread = true;
        let mut panel = Panel::new(app, properties::show);
        assert!(!on(&panel));
        panel.click(ROW);
        assert!(on(&panel), "the trace runs with it");
        if cancel {
            crate::trace_runs::cancel_all(&mut panel.app());
            panel.frame();
        } else {
            panel.click(ROW);
        }
        assert!(!on(&panel));
        assert!(crate::trace_runs::wait_until_done(&mut panel.app(), GIVE_UP), "the traces end");
        crate::trace_runs::poll(&mut panel.app());
        panel.frame();
        assert_eq!((&stored(&panel)["params"]["enlarge"], on(&panel)), (&json!(false), false), "cancel: {cancel}");
    }
}

/// So it does while a picture is traced for the first time.
#[test]
fn the_box_in_properties_shows_the_setting_of_a_first_trace() {
    let (mut app, _) = app(20, true, Does::Takes);
    app.trace_runs.off_the_ui_thread = true;
    app.ui.image_trace_enlarge = false;
    app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"enlarge": true}})).unwrap();
    let mut panel = Panel::new(app, properties::show);
    assert!(!on(&panel));
    crate::trace_runs::start(&mut panel.app(), "imageTrace.make", json!({"preset": "Mine"}), false).unwrap();
    panel.frame();
    assert!(on(&panel), "the trace runs with it");
    panel.click(ROW);
    assert!(!on(&panel));
    assert!(crate::trace_runs::wait_until_done(&mut panel.app(), GIVE_UP), "the traces end");
    crate::trace_runs::poll(&mut panel.app());
    panel.frame();
    assert_eq!(stored(&panel)["params"]["enlarge"], json!(false));
}

/// The box changed while the object is traced with another preset keeps that preset, and it shows a saved preset's own
/// setting.
#[test]
fn the_box_in_properties_keeps_the_preset_that_is_traced() {
    let (mut app, _) = app(20, true, Does::Enlarges);
    app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": false}})).unwrap();
    app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"enlarge": true}})).unwrap();
    app.trace_runs.off_the_ui_thread = true;
    let mut panel = Panel::new(app, properties::show);
    for (preset, shown) in [("6 Colors", false), ("Mine", true)] {
        crate::trace_runs::start(&mut panel.app(), "imageTrace.make", json!({"preset": preset}), false).unwrap();
        panel.frame();
        assert_eq!(on(&panel), shown, "{preset}");
        panel.click(ROW);
        assert!(crate::trace_runs::wait_until_done(&mut panel.app(), GIVE_UP), "the traces end");
        crate::trace_runs::poll(&mut panel.app());
        let stored = stored(&panel);
        assert_eq!((&stored["preset"], &stored["params"]["enlarge"]), (&json!(preset), &json!(!shown)));
    }
}

/// The box changed in Properties while a trace from the panel runs is changed in the panel too once the trace has landed.
/// Canceled, the panel keeps its own setting, and so it does with a preset chosen since, also when another setting of it
/// was changed then.
#[test]
fn the_panel_takes_the_box_that_properties_set_for_its_trace() {
    for (canceled, chosen, custom, own) in
        [(false, false, false, false), (true, false, false, true), (false, false, true, false), (false, true, false, true), (false, true, true, true)]
    {
        let case = format!("canceled: {canceled}, chosen: {chosen}, custom: {custom}");
        let (mut app, _) = app(20, true, Does::Takes);
        app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"enlarge": true}})).unwrap();
        app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": false}})).unwrap();
        app.trace_runs.off_the_ui_thread = true;
        let mut panel = Panel::new(app, super::super::show);
        panel.click(ROW);
        assert!(on(&panel));
        assert_eq!(panel.app().trace_runs.running.len(), 1);
        let (doc, id) = target(&mut panel.app()).object.unwrap();
        crate::trace_runs::set_enlarge(&mut panel.app(), doc, id, false);
        if canceled {
            crate::trace_runs::cancel_all(&mut panel.app());
        }
        // With Preview off: the settings wait in the panel.
        panel.app().ui.image_trace_preview = false;
        if chosen {
            panel.click("Preset");
            panel.click("Mine");
            assert_eq!(panel.app().ui.image_trace_panel.shown.preset, "Mine");
            assert!(on(&panel));
        }
        if custom {
            panel.app().ui.image_trace_panel.shown.preset = "Custom".into();
        }
        assert!(crate::trace_runs::wait_until_done(&mut panel.app(), GIVE_UP), "the traces end");
        crate::trace_runs::poll(&mut panel.app());
        panel.frame();
        assert_eq!((&stored(&panel)["params"]["enlarge"], on(&panel)), (&json!(false), own), "{case}");
    }
}

/// The box that Properties set for a picture stays as it is when the panel shows again after the drawing it showed was
/// closed or left, also with a preset that has a box of its own.
#[test]
fn a_box_set_for_a_picture_outlives_the_object_that_is_gone() {
    for closed in [true, false] {
        let (mut app, _) = app(20, true, Does::Enlarges);
        let picture = app.session.active().unwrap().uid;
        app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"enlarge": true}})).unwrap();
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        place(&mut app, 20);
        app.run("imageTrace.make", json!({"preset": "Mine"})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        assert!(on(&panel));
        {
            let mut app = panel.app();
            if closed {
                app.ui.image_trace_panel.retain_open_drawings(&[picture]);
            }
            let i = app.session.documents().iter().position(|st| st.uid == picture).unwrap();
            app.session.set_active(i);
            super::set(&mut app, false);
        }
        panel.frame();
        assert!(target(&mut panel.app()).is_image);
        assert!(!on(&panel), "closed: {closed}");
    }
}

/// So does the box set for the picture that File › Revert brought back in place of the object the panel showed.
#[test]
fn a_box_set_for_a_picture_after_revert_stays() {
    let (mut app, _) = app(20, true, Does::Enlarges);
    app.run("imageTrace.presets.save", json!({"name": "Mine", "params": {"enlarge": true}})).unwrap();
    let dir = vectorcraft_testkit::TempDir::new("trace-enlarge-revert");
    app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
    app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
    app.run("file.saveAs", json!({"path": dir.join("Picture.vectorcraft")})).unwrap();
    let picture = target(&mut app).object.unwrap().1;
    app.run("imageTrace.make", json!({"preset": "Mine"})).unwrap();
    let mut panel = Panel::new(app, super::super::show);
    assert!(on(&panel));
    {
        let mut app = panel.app();
        app.run("file.revert", json!({"confirmed": true})).unwrap();
        app.run("select.set", json!({"ids": [picture.0]})).unwrap();
        super::set(&mut app, false);
    }
    panel.frame();
    assert!(target(&mut panel.app()).is_image);
    assert!(!on(&panel));
}

/// The setting of an Image Trace object that went with its document, or by Revert, is not the next picture's.
#[test]
fn a_picture_does_not_get_the_box_of_an_object_that_is_gone() {
    for reverted in [false, true] {
        let (mut app, _) = app(20, true, Does::Enlarges);
        app.ui.image_trace_enlarge = false;
        let picture = app.session.active().unwrap().uid;
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        place(&mut app, 20);
        app.run("imageTrace.make", json!({"preset": "Default", "params": {"enlarge": true}})).unwrap();
        let mut panel = Panel::new(app, super::super::show);
        assert!(on(&panel));
        {
            let mut app = panel.app();
            let (uid, reverts) = app.session.active().map(|st| (st.uid, st.reverts)).unwrap();
            let shown = &mut app.ui.image_trace_panel;
            if reverted {
                super::super::discard_retired_drafts(&mut shown.shown, Some((uid, reverts + 1)));
            } else {
                shown.retain_open_drawings(&[picture]);
            }
            let i = app.session.documents().iter().position(|st| st.uid == picture).unwrap();
            app.session.set_active(i);
        }
        panel.frame();
        assert!(target(&mut panel.app()).is_image);
        assert!(!on(&panel), "reverted: {reverted}");
    }
}

/// A saved preset keeps the box as it shows.
#[test]
fn a_saved_preset_brings_its_box() {
    let (mut app, _) = app(20, true, Does::Enlarges);
    app.run("imageTrace.presets.save", json!({"name": "As It Is", "params": {"enlarge": false}})).unwrap();
    let mut panel = Panel::new(app, super::super::show);
    assert!(on(&panel));
    panel.click("Preset");
    panel.click("As It Is");
    assert!(!on(&panel));
    assert!(panel.app().ui.image_trace_enlarge, "choosing a preset is not the person's preference");
}
