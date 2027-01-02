//! Retype in the app ([`crate::retype_runs`]): Type › Retype and the Retype panel's Find Matching
//! Fonts search the installed fonts off the UI thread, then run their command, unless the document
//! or its selection changed meanwhile; Cancel stops the search and changes nothing; its progress
//! window shows it.

use serde_json::json;
use vectorcraft_engine::Session;

use crate::export_progress::{self, DELAY};
use crate::{VectorcraftApp, retype_runs};

include!("../tests/support/tests/retype_runs.rs");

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

/// A successful Retype that leaves something out names it in the status bar, with and without a thread.
#[test]
fn the_status_bar_counts_what_a_successful_retype_left_out() {
    for away in [true, false] {
        let (mut app, g) = outlined();
        app.retype_runs.off_the_ui_thread = away;
        // A shape that is no glyph.
        let star = json!({"cx": 400, "cy": 300, "radius1": 40, "radius2": 13, "points": 11});
        let star = app.session.execute("shape.star", &star).unwrap()["id"].clone();
        app.session.execute("select.set", &json!({"ids": [g, star]})).unwrap();
        let before = undos(&app);
        retype_runs::start(&mut app, "type.retype", json!({"installed": false}), false).unwrap();
        retype_runs::wait(&mut app);
        assert_eq!(undos(&app), before + 1, "the words are type again: {}", app.ui.status);
        assert!(app.ui.status.contains("left 1 shape "), "away: {away}: {}", app.ui.status);
    }
}

/// A Retype that leaves nothing out clears what an earlier one left in the status bar, and no other message.
#[test]
fn a_complete_retype_clears_the_notice_of_an_earlier_one() {
    for (newer, shown) in [(None, ""), (Some("Ready"), "Ready")] {
        let (mut app, g) = outlined();
        app.retype_runs.off_the_ui_thread = false;
        let star = json!({"cx": 400, "cy": 300, "radius1": 40, "radius2": 13, "points": 11});
        let star = app.session.execute("shape.star", &star).unwrap()["id"].clone();
        let retype = |app: &mut VectorcraftApp, ids: serde_json::Value| {
            app.session.execute("select.set", &json!({ "ids": ids })).unwrap();
            retype_runs::start(app, "type.retype", json!({"installed": false}), false).unwrap();
        };
        retype(&mut app, json!([g, star]));
        assert!(app.ui.status.contains("left 1 shape "), "{}", app.ui.status);
        app.session.execute("edit.undo", &json!({})).unwrap();
        if let Some(newer) = newer {
            app.status(newer);
        }
        retype(&mut app, json!([g]));
        assert!(has_type(&app));
        assert_eq!(app.ui.status, shown);
    }
}

/// A run that reached a limit and left a shape out shows both messages, the limit first.
#[test]
fn the_status_bar_shows_a_limit_before_what_retype_left_out() {
    let (mut app, g) = outlined();
    let star = json!({"cx": 400, "cy": 300, "radius1": 40, "radius2": 13, "points": 11});
    let star = app.session.execute("shape.star", &star).unwrap()["id"].clone();
    // A rectangle in more nested groups than Retype looks into.
    let mut deep = app.session.execute("shape.rectangle", &json!({"x": 1, "y": 1, "width": 10, "height": 10})).unwrap()["id"].clone();
    for _ in 0..20 {
        app.session.execute("select.set", &json!({"ids": [deep]})).unwrap();
        deep = app.session.execute("object.group", &json!({})).unwrap()["id"].clone();
    }
    app.session.execute("select.set", &json!({"ids": [g, star, deep]})).unwrap();
    retype_runs::start(&mut app, "type.retype", json!({"installed": false}), false).unwrap();
    retype_runs::wait(&mut app);
    let parts = app.status_parts();
    assert_eq!(parts.len(), 2, "{parts:?}");
    assert!(parts[0].contains("limit") && parts[1].contains("left 1 shape "), "{parts:?}");
}

/// Each count of the reply has a message of its own, and a complete run has none.
#[test]
fn each_kind_retype_left_out_has_a_message() {
    let reply = |shapes: usize, letters: u64, images: usize, fonts: u64| {
        let ids = |n: usize| (1..=n).collect::<Vec<_>>();
        json!({"unmatched": ids(shapes), "imageLettersUnmatched": letters, "imagesNotRead": ids(images), "installed": {"read": 0, "skipped": fonts}})
    };
    assert_eq!(retype_runs::left_out(&reply(0, 0, 0, 0)), Vec::<String>::new());
    let all = retype_runs::left_out(&reply(2, 3, 4, 5));
    assert_eq!(all.len(), 4);
    for (message, (count, kind)) in all.iter().zip([("2", "shapes"), ("3", "image letters"), ("4", "images"), ("5", "installed fonts")]) {
        assert!(message.contains(&format!("{count} {kind}")), "{message}");
    }
    assert!(retype_runs::left_out(&reply(0, 1, 0, 0))[0].ends_with("1 image letter"));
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
/// Letters matched without a font that is available by the time the search ends are matched again on
/// the search's thread, not on the UI thread.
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
