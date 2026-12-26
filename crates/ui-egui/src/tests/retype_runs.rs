//! Retype in the app ([`crate::retype_runs`]): Type › Retype and the Retype panel's Find Matching
//! Fonts search the installed fonts off the UI thread, then run their command, unless the document
//! or its selection changed meanwhile; Cancel stops the search and changes nothing; its progress
//! window shows it.

use serde_json::json;
use vectorcraft_engine::{EngineError, Session};

use crate::export_progress::{self, DELAY};
use crate::{VectorcraftApp, retype_runs};

/// An app whose searches run off the UI thread, with "Retype me" set in Source Sans 3, outlined and
/// selected → the app and the outlines' group.
fn outlined() -> (VectorcraftApp, u64) {
    crate::i18n::set_current(crate::i18n::Lang::EN);
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.session.execute("file.new", &json!({"width": 600, "height": 400})).unwrap();
    let id = app.session.execute("text.create", &json!({"x": 40, "y": 100, "text": "Retype me", "size": 30, "font": "Source Sans 3"})).unwrap()["id"]
        .as_u64()
        .unwrap();
    app.session.execute("select.set", &json!({"ids": [id]})).unwrap();
    let g = app.session.execute("type.createOutlines", &json!({})).unwrap()["ids"][0].as_u64().unwrap();
    app.session.execute("select.set", &json!({"ids": [g]})).unwrap();
    app.retype_runs.off_the_ui_thread = true;
    (app, g)
}

fn undos(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

fn has_type(app: &VectorcraftApp) -> bool {
    let mut found = false;
    app.session.doc().unwrap().doc.walk(|n| found |= matches!(n.kind, vectorcraft_doc::NodeKind::Text(_)));
    found
}

/// Draws the progress window at `time` seconds in a frame as the hosts run it → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> String {
    let out = crate::testing::part_frame(app, ctx, egui::RawInput { time: Some(time), ..Default::default() }, export_progress::show);
    let mut texts = String::new();
    for (t, _) in crate::tests_labels::text_shapes(&out) {
        texts.push_str(t.galley.text());
        texts.push('\n');
    }
    texts
}

#[test]
fn type_retype_searches_off_the_ui_thread_then_retypes_as_one_undo_step() {
    let (mut app, _) = outlined();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    assert!(app.retype_runs.running.is_some(), "the search runs in the background");
    assert_eq!(app.ui.status, "Finding matching fonts…");
    assert_eq!(undos(&app), before, "nothing yet");
    retype_runs::wait(&mut app);
    assert!(app.retype_runs.running.is_none());
    assert_eq!(undos(&app), before + 1, "one undo step: {}", app.ui.status);
    assert!(has_type(&app), "the outlines are type again");
}

/// Starting a search asks for a frame, so its result is picked up without input.
#[test]
fn starting_a_search_asks_for_a_frame() {
    let (mut app, _) = outlined();
    let ctx = crate::testing::ui_context();
    for _ in 0..5 {
        crate::testing::part_frame(&mut app, &ctx, Default::default(), |_, _| {});
        if !ctx.has_requested_repaint() {
            break;
        }
    }
    assert!(!ctx.has_requested_repaint(), "the context settled");
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    assert!(app.retype_runs.running.is_some());
    assert!(ctx.has_requested_repaint());
    retype_runs::wait(&mut app);
}

#[test]
fn cancel_changes_nothing() {
    let (mut app, _) = outlined();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    assert_eq!(app.run("retype.cancelSearch", json!({})).unwrap(), json!({"cancelled": 1}));
    assert_eq!(app.run("retype.cancelSearch", json!({})).unwrap(), json!({"cancelled": 0}), "already canceled");
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), before, "canceled: nothing changes, even when the search ended first");
    assert!(!has_type(&app));
    assert_eq!(app.ui.status, EngineError::Cancelled.to_string());
}

/// The progress window opens after its delay with Cancel and no Continue in Background; its Cancel
/// stops the search, which then changes nothing.
#[test]
fn the_progress_window_shows_a_search() {
    let (mut app, _) = outlined();
    // The app's clock stands still: the search is only old enough for its window when made so.
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    assert!(app.retype_runs.running.is_some());
    assert!(!progress(&mut app, &ctx, 0.0).contains("Finding matching fonts"), "not before the delay");
    // The delay counts on the app's clock: the search started that long ago.
    if let Some(r) = app.retype_runs.running.as_mut() {
        r.started -= DELAY;
    }
    let shown = progress(&mut app, &ctx, DELAY + 0.05);
    assert!(shown.contains("Finding matching fonts…") && shown.contains("Reading the installed fonts…"), "{shown}");
    assert!(shown.contains("Cancel") && !shown.contains("Continue in Background"), "{shown}");
    assert_eq!(app.run("retype.cancelSearch", json!({})).unwrap(), json!({"cancelled": 1}));
    // The window open in the last frame is gone from the next two.
    for time in [DELAY + 1.0, DELAY + 1.1] {
        assert!(!progress(&mut app, &ctx, time).contains("Finding matching fonts"), "a canceled search isn't shown");
    }
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), before, "canceled: nothing changes");
}

#[test]
fn a_search_whose_selection_changed_meanwhile_changes_nothing() {
    let (mut app, g) = outlined();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    app.session.execute("select.set", &json!({"ids": [g]})).unwrap();
    // The same objects selected again: it still applies.
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), before + 1);
    // Another selection when it is done: nothing changes.
    app.run("edit.undo", json!({})).unwrap();
    app.session.execute("select.set", &json!({"ids": [g]})).unwrap();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    app.session.execute("select.set", &json!({"ids": []})).unwrap();
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), before);
    assert_eq!(app.ui.status, "Retype finished, but the document or its selection changed meanwhile: run it again");
}

#[test]
fn find_matching_fonts_lists_the_fonts_once_the_search_is_done() {
    let (mut app, _) = outlined();
    let r = retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    assert_eq!(r["background"], json!(true), "{r}");
    assert!(!app.ui.retype.searched, "nothing listed yet");
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
    // Other tests load renamed copies of the bundled fonts, which tie with it: it may be among the
    // fonts Find more font matches adds.
    let v = &app.ui.retype;
    assert!(!v.fonts.is_empty());
    assert!(v.fonts.iter().chain(&v.rest).any(|f| f.family == "Source Sans 3"), "{:?} {:?}", v.fonts, v.rest);
    assert!(crate::panel_docking::showing(&app.ui, crate::panels::retype::ID), "the panel shows");
    // From a menu or the command palette, retype.find searches in the background too, also with the
    // installed fonts left out.
    app.run("retype.reset", json!({})).unwrap();
    crate::menus::invoke(&mut app, "retype.find", json!({}));
    assert!(app.retype_runs.running.is_some() && !app.ui.retype.searched);
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
    // Find more font matches before any search is a first search, in the background too.
    app.run("retype.reset", json!({})).unwrap();
    crate::menus::invoke(&mut app, "retype.find", json!({"more": true}));
    assert!(app.retype_runs.running.is_some() && !app.ui.retype.searched);
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
    // After a search it adds to the list at once.
    crate::menus::invoke(&mut app, "retype.find", json!({"more": true}));
    assert!(app.retype_runs.running.is_none());
    app.run("retype.reset", json!({})).unwrap();
    crate::menus::invoke(&mut app, "retype.find", json!({"installed": false}));
    assert!(app.retype_runs.running.is_some() && !app.ui.retype.searched);
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
}

#[test]
fn reset_retype_panel_stops_the_panel_s_search() {
    let (mut app, _) = outlined();
    retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    app.run("retype.reset", json!({})).unwrap();
    assert!(app.retype_runs.running.is_none(), "the search is stopped");
    retype_runs::wait(&mut app);
    assert!(!app.ui.retype.searched, "the list stays cleared");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // A new search the command runs at once stops it too, so it does not replace the new list.
    retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    let listed = app.run("retype.find", json!({"installed": false})).unwrap();
    assert!(app.retype_runs.running.is_none(), "the older search is stopped");
    retype_runs::wait(&mut app);
    assert_eq!(app.run("retype.list", json!({})).unwrap(), listed);
    // Retype's own search goes on.
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    app.run("retype.reset", json!({})).unwrap();
    assert!(app.retype_runs.running.is_some());
    retype_runs::wait(&mut app);
}

/// A marquee of the Retype panel's scan mode is searched off the UI thread too: its fonts replace the list once the
/// search is done, and a word picked or Exit before that stops it.
#[test]
fn a_marquee_is_searched_in_the_background_and_a_pick_or_exit_stops_it() {
    let (mut app, _) = outlined();
    crate::menus::invoke(&mut app, "retype.find", json!({"installed": false}));
    retype_runs::wait(&mut app);
    let picked = |app: &mut VectorcraftApp| app.run("retype.scan", json!({})).unwrap()["picked"].clone();
    let (word, listed) = (picked(&mut app), app.run("retype.list", json!({})).unwrap());
    let sides: Vec<f64> = word["area"].as_array().unwrap().iter().filter_map(serde_json::Value::as_f64).collect();
    let [x0, y0, x1, y1] = sides[..] else { panic!("{word}") };
    // The "R" alone.
    let area = json!([x0 - 1.0, y0 - 1.0, x0 + 18.0, y1 + 1.0]);
    let search = |app: &mut VectorcraftApp| retype_runs::start(app, "type.retypeScan", json!({"count": 96, "area": area}), true).unwrap();
    assert_eq!(search(&mut app)["background"], json!(true));
    assert!(app.run("retype.pick", json!({"area": [300, 150, 20, 250]})).is_err());
    assert!(app.retype_runs.running.is_some(), "a bad area leaves the search running");
    assert_eq!(app.run("retype.list", json!({})).unwrap(), listed, "nothing new yet");
    app.run("retype.pick", json!({"at": [(x0 + x1) / 2.0, (y0 + y1) / 2.0]})).unwrap();
    assert!(app.retype_runs.running.is_none(), "the pick stops the search");
    search(&mut app);
    retype_runs::wait(&mut app);
    assert_eq!(picked(&mut app), json!({"group": null, "area": area}));
    assert_eq!(app.run("retype.list", json!({})).unwrap()["shapes"], json!(1));
    search(&mut app);
    app.run("retype.exitScan", json!({})).unwrap();
    assert!(app.retype_runs.running.is_none(), "Exit stops the search");
}

/// A new search of the whole selection, still running, does not undo a pick or Exit made meanwhile. Outside the mode
/// `retype.exitScan` leaves the search running.
#[test]
fn a_pick_or_exit_stops_a_new_search_of_the_selection() {
    let (mut app, _) = outlined();
    crate::menus::invoke(&mut app, "retype.find", json!({"installed": false}));
    retype_runs::wait(&mut app);
    let scan = |app: &mut VectorcraftApp| app.run("retype.scan", json!({})).unwrap();
    let area = scan(&mut app)["picked"]["area"].clone();
    let side = |i: usize| area[i].as_f64().unwrap();
    let at = json!([(side(0) + side(2)) / 2.0, (side(1) + side(3)) / 2.0]);
    crate::menus::invoke(&mut app, "retype.find", json!({}));
    assert!(app.retype_runs.running.is_some());
    assert!(app.run("retype.pick", json!({"at": [-500, -500]})).is_err());
    assert!(app.retype_runs.running.is_some(), "a pick that is none leaves the search running");
    app.run("retype.pick", json!({ "at": at })).unwrap();
    assert!(app.retype_runs.running.is_none(), "the pick stops it");
    crate::menus::invoke(&mut app, "retype.find", json!({}));
    app.run("retype.exitScan", json!({})).unwrap();
    assert!(app.retype_runs.running.is_none(), "Exit stops it");
    assert_eq!(scan(&mut app)["scanning"], json!(false));
    crate::menus::invoke(&mut app, "retype.find", json!({}));
    app.run("retype.exitScan", json!({})).unwrap();
    assert!(app.retype_runs.running.is_some(), "there is no mode to end");
    retype_runs::wait(&mut app);
    assert_eq!(scan(&mut app)["scanning"], json!(true));
}

/// A marquee's search that is done in the frame another tool ends the mode in does not replace the list.
#[test]
fn a_marquee_found_after_another_tool_was_chosen_is_dropped() {
    let (mut app, _) = outlined();
    app.select_tool("selection");
    crate::menus::invoke(&mut app, "retype.find", json!({"installed": false}));
    retype_runs::wait(&mut app);
    let fonts = |app: &mut VectorcraftApp| {
        let list = app.run("retype.list", json!({})).unwrap();
        (list["fonts"].clone(), list["shapes"].clone())
    };
    let listed = fonts(&mut app);
    let area = app.run("retype.scan", json!({})).unwrap()["picked"]["area"].clone();
    let side = |i: usize| area[i].as_f64().unwrap();
    // The "R" alone.
    let marquee = json!([side(0) - 1.0, side(1) - 1.0, side(0) + 18.0, side(3) + 1.0]);
    retype_runs::start(&mut app, "type.retypeScan", json!({"count": 96, "area": marquee}), true).unwrap();
    retype_runs::wait_until_done(&mut app);
    app.select_tool("rectangle");
    app.poll_finished_work();
    assert!(app.retype_runs.running.is_none());
    assert_eq!(fonts(&mut app), listed, "the list is still the words'");
    assert_eq!(app.run("retype.scan", json!({})).unwrap()["scanning"], json!(false));
}

#[test]
fn choosing_another_script_stops_the_panel_s_search() {
    let (mut app, _) = outlined();
    retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    // The script it searches, or a value that is an error, leaves it running.
    app.run("retype.setScript", json!({"script": "all"})).unwrap();
    assert!(app.run("retype.setScript", json!({"script": "latin"})).is_err());
    assert!(app.retype_runs.running.is_some(), "the search goes on");
    app.run("retype.setScript", json!({"script": "roman"})).unwrap();
    assert!(app.retype_runs.running.is_none(), "the search is stopped");
    retype_runs::wait(&mut app);
    assert!(!app.ui.retype.searched, "the stopped search lists nothing");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // Retype's own search goes on.
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    app.run("retype.setScript", json!({"script": "japanese"})).unwrap();
    assert!(app.retype_runs.running.is_some());
    retype_runs::wait(&mut app);
}

/// With the installed fonts left out, outlined shapes are matched and read in the loaded fonts off the
/// UI thread. The progress window names that, and a cancel leaves the document as it was.
#[test]
fn outlines_are_read_in_the_background_with_the_installed_fonts_left_out() {
    let (mut app, _) = outlined();
    let (before, undo) = (app.session.doc().unwrap().doc.clone(), undos(&app));
    let start = |app: &mut VectorcraftApp| retype_runs::start(app, "type.retype", json!({"installed": false}), false).unwrap();
    assert_eq!(start(&mut app)["background"], json!(true));
    assert_eq!(retype_runs::shown(&app).unwrap().step, "Comparing the loaded fonts…");
    assert_eq!(app.run("retype.cancelSearch", json!({})).unwrap(), json!({"cancelled": 1}));
    retype_runs::wait(&mut app);
    assert!(std::sync::Arc::ptr_eq(&app.session.doc().unwrap().doc, &before), "canceled: the document is as it was");
    assert_eq!(undos(&app), undo);
    start(&mut app);
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), undo + 1, "one undo step: {}", app.ui.status);
    assert!(has_type(&app));
}

/// A limit that leaves a shape out of Retype shows in the status bar, with and without a thread.
#[test]
fn the_status_bar_says_when_retype_reached_a_limit() {
    for away in [true, false] {
        let (mut app, g) = outlined();
        app.retype_runs.off_the_ui_thread = away;
        // A rectangle in more nested groups than Retype looks into.
        let mut deep = app.session.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap()["id"].clone();
        for _ in 0..20 {
            app.session.execute("select.set", &json!({"ids": [deep]})).unwrap();
            deep = app.session.execute("object.group", &json!({})).unwrap()["id"].clone();
        }
        app.session.execute("select.set", &json!({"ids": [g, deep]})).unwrap();
        let before = undos(&app);
        retype_runs::start(&mut app, "type.retype", json!({"installed": false}), false).unwrap();
        retype_runs::wait(&mut app);
        assert_eq!(undos(&app), before + 1, "the words are type again: {}", app.ui.status);
        let expected = "Retype reached a processing limit: some shapes or image parts may be left as they were, and some lines may be split";
        assert_eq!(app.ui.status, expected, "away: {away}");
    }
}

#[test]
fn without_a_thread_or_with_plain_shapes_alone_the_command_runs_at_once() {
    let (mut app, _) = outlined();
    app.retype_runs.off_the_ui_thread = false;
    let r = retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    assert_eq!(r["searched"], json!(true), "what retype.find returns: {r}");
    assert!(app.retype_runs.running.is_none());
    // A request that runs at once stops the search before it, which does not apply later.
    let (mut app, _) = outlined();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    assert!(app.retype_runs.running.is_some());
    // A request with bad params leaves it running.
    assert!(retype_runs::start(&mut app, "type.retype", json!({"installed": 1}), false).is_err());
    assert!(app.retype_runs.running.is_some(), "the search goes on");
    let plain = app.session.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap()["id"].clone();
    app.session.execute("select.set", &json!({"ids": [plain]})).unwrap();
    let r = retype_runs::start(&mut app, "type.retypeScan", json!({"count": 96}), true).unwrap();
    assert_eq!(r["searched"], json!(true), "what retype.find returns: {r}");
    assert!(app.retype_runs.running.is_none(), "the older search is stopped");
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), before + 1, "the rectangle alone: the older search retyped nothing");
    // Bad params fail before anything runs.
    let (mut app, _) = outlined();
    assert!(retype_runs::start(&mut app, "type.retype", json!({"installed": 1}), false).is_err());
    assert!(crate::panels::retype::find_in_background(&mut app, &json!({"more": "yes"})).is_err());
    assert!(crate::panels::retype::find_in_background(&mut app, &json!({"installed": "yes"})).is_err());
    crate::menus::invoke(&mut app, "retype.find", json!({"more": 1}));
    assert!(app.retype_runs.running.is_none() && !app.ui.retype.searched);
    assert!(app.ui.status.contains("`more` must be true or false"), "{}", app.ui.status);
}

/// A selected disposable image, without outlined shapes or an installed-font search.
fn image_app() -> VectorcraftApp {
    let (mut app, _) = outlined();
    app.run("object.rasterize", json!({"ppi": 216, "background": "white", "padding": 4})).unwrap();
    app
}

#[test]
fn image_only_retype_runs_in_background_even_without_installed_fonts() {
    let mut app = image_app();
    let before = undos(&app);
    let r = retype_runs::start(&mut app, "type.retype", json!({"installed": false}), false).unwrap();
    assert_eq!(r["background"], json!(true));
    assert_eq!(undos(&app), before);
    assert_eq!(retype_runs::shown(&app).unwrap().step, "Tracing images…");
    retype_runs::wait(&mut app);
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    assert_eq!(undos(&app), before + 1, "one replacement step");
    assert!(has_type(&app));
}

#[test]
fn image_only_retype_cancel_or_stale_inputs_change_nothing() {
    for action in ["cancel", "selection", "content", "document"] {
        let mut app = image_app();
        retype_runs::start(&mut app, "type.retype", json!({}), false).unwrap();
        match action {
            "cancel" => {
                retype_runs::cancel(&mut app);
            }
            "selection" => {
                app.session.execute("select.set", &json!({"ids": []})).unwrap();
            }
            "content" => {
                app.session.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap();
            }
            _ => {
                app.session.execute("file.new", &json!({})).unwrap();
            }
        }
        let before = app.session.doc().unwrap().doc.clone();
        let undo = undos(&app);
        retype_runs::wait(&mut app);
        assert_eq!(app.session.doc().unwrap().doc, before);
        assert_eq!(undos(&app), undo);
        assert!(app.ui.status.contains(if action == "cancel" { "cancel" } else { "changed meanwhile" }), "{}", app.ui.status);
    }
}

/// Letters matched without a font that is available by the time the search ends are matched again on
/// the search's thread, not on the UI thread.
#[test]
fn a_search_runs_again_when_fonts_were_added_meanwhile() {
    let mut app = image_app();
    let before = undos(&app);
    retype_runs::start(&mut app, "type.retype", json!({"installed": false}), false).unwrap();
    retype_runs::wait_until_done(&mut app);
    let names = ("Retype Runs Added", "Regular", "Version 1.000", "RetypeRunsAdded-Regular");
    assert_eq!(vectorcraft_text::FontDb::global().add_font(vectorcraft_text::test_fonts::named_copy(true, names).unwrap()), 1);
    retype_runs::poll(&mut app);
    assert!(app.retype_runs.running.is_some(), "the search runs again");
    assert_eq!(undos(&app), before, "nothing yet");
    retype_runs::wait(&mut app);
    assert_eq!(undos(&app), before + 1, "one replacement step: {}", app.ui.status);
    assert!(has_type(&app));
}

#[test]
fn image_only_retype_reports_worker_decode_failure_without_changes() {
    let mut app = image_app();
    app.session
        .edit("test", |d, _| {
            d.images.clear();
            Ok(())
        })
        .unwrap();
    let before = app.session.doc().unwrap().doc.clone();
    let undo = undos(&app);
    let r = retype_runs::start(&mut app, "type.retype", json!({}), false).unwrap();
    assert_eq!(r["background"], json!(true));
    retype_runs::wait(&mut app);
    assert!(app.ui.status.contains("missing"), "{}", app.ui.status);
    assert_eq!(app.session.doc().unwrap().doc, before);
    assert_eq!(undos(&app), undo);
}

#[test]
fn image_progress_distinguishes_tracing_from_font_search() {
    for installed in [false, true] {
        let mut app = image_app();
        retype_runs::start(&mut app, "type.retype", json!({"installed": installed}), false).unwrap();
        assert_eq!(retype_runs::shown(&app).unwrap().step, if installed { "Tracing images and comparing fonts…" } else { "Tracing images…" });
        retype_runs::cancel(&mut app);
        assert!(retype_runs::shown(&app).is_none());
        retype_runs::wait(&mut app);
    }
}
