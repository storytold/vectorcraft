//! Retype in the app ([`crate::retype_runs`]): Type › Retype and the Retype panel's Find Matching
//! Fonts search the installed fonts off the UI thread, then run their command, unless the document
//! or its selection changed meanwhile; Cancel stops the search and changes nothing; its progress
//! window shows it.

use serde_json::json;
use vectorcraft_engine::{EngineError, Session};

use crate::{VectorcraftApp, retype_runs};

include!("../../../ui-egui/src/tests/support/tests/retype_runs.rs");

#[test]
fn type_retype_searches_off_the_ui_thread_then_retypes_as_one_undo_step() {
    let (mut app, _) = outlined();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    assert!(app.retype_running(), "the search runs in the background");
    assert_eq!(app.ui.status, "Finding matching fonts…");
    assert_eq!(undos(&app), before, "nothing yet");
    retype_runs::wait(&mut app);
    assert!(!app.retype_running());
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
    assert!(app.retype_running());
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
    assert!(app.retype_running() && !app.ui.retype.searched);
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
    // Find more font matches before any search is a first search, in the background too.
    app.run("retype.reset", json!({})).unwrap();
    crate::menus::invoke(&mut app, "retype.find", json!({"more": true}));
    assert!(app.retype_running() && !app.ui.retype.searched);
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
    // After a search it adds to the list at once.
    crate::menus::invoke(&mut app, "retype.find", json!({"more": true}));
    assert!(!app.retype_running());
    app.run("retype.reset", json!({})).unwrap();
    crate::menus::invoke(&mut app, "retype.find", json!({"installed": false}));
    assert!(app.retype_running() && !app.ui.retype.searched);
    retype_runs::wait(&mut app);
    assert!(app.ui.retype.searched);
}

#[test]
fn reset_retype_panel_stops_the_panel_s_search() {
    let (mut app, _) = outlined();
    retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    app.run("retype.reset", json!({})).unwrap();
    assert!(!app.retype_running(), "the search is stopped");
    retype_runs::wait(&mut app);
    assert!(!app.ui.retype.searched, "the list stays cleared");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // A new search the command runs at once stops it too, so it does not replace the new list.
    retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    let listed = app.run("retype.find", json!({"installed": false})).unwrap();
    assert!(!app.retype_running(), "the older search is stopped");
    retype_runs::wait(&mut app);
    assert_eq!(app.run("retype.list", json!({})).unwrap(), listed);
    // Retype's own search goes on.
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    app.run("retype.reset", json!({})).unwrap();
    assert!(app.retype_running());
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
    assert!(app.retype_running(), "a bad area leaves the search running");
    assert_eq!(app.run("retype.list", json!({})).unwrap(), listed, "nothing new yet");
    app.run("retype.pick", json!({"at": [(x0 + x1) / 2.0, (y0 + y1) / 2.0]})).unwrap();
    assert!(!app.retype_running(), "the pick stops the search");
    search(&mut app);
    retype_runs::wait(&mut app);
    assert_eq!(picked(&mut app), json!({"group": null, "area": area}));
    assert_eq!(app.run("retype.list", json!({})).unwrap()["shapes"], json!(1));
    search(&mut app);
    app.run("retype.exitScan", json!({})).unwrap();
    assert!(!app.retype_running(), "Exit stops the search");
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
    assert!(app.retype_running());
    assert!(app.run("retype.pick", json!({"at": [-500, -500]})).is_err());
    assert!(app.retype_running(), "a pick that is none leaves the search running");
    app.run("retype.pick", json!({ "at": at })).unwrap();
    assert!(!app.retype_running(), "the pick stops it");
    crate::menus::invoke(&mut app, "retype.find", json!({}));
    app.run("retype.exitScan", json!({})).unwrap();
    assert!(!app.retype_running(), "Exit stops it");
    assert_eq!(scan(&mut app)["scanning"], json!(false));
    crate::menus::invoke(&mut app, "retype.find", json!({}));
    app.run("retype.exitScan", json!({})).unwrap();
    assert!(app.retype_running(), "there is no mode to end");
    retype_runs::wait(&mut app);
    assert_eq!(scan(&mut app)["scanning"], json!(true));
}

#[test]
fn choosing_another_script_stops_the_panel_s_search() {
    let (mut app, _) = outlined();
    retype_runs::start(&mut app, "type.retypeFonts", json!({"count": 96}), true).unwrap();
    // The script it searches, or a value that is an error, leaves it running.
    app.run("retype.setScript", json!({"script": "all"})).unwrap();
    assert!(app.run("retype.setScript", json!({"script": "latin"})).is_err());
    assert!(app.retype_running(), "the search goes on");
    app.run("retype.setScript", json!({"script": "roman"})).unwrap();
    assert!(!app.retype_running(), "the search is stopped");
    retype_runs::wait(&mut app);
    assert!(!app.ui.retype.searched, "the stopped search lists nothing");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // Retype's own search goes on.
    crate::menus::invoke(&mut app, "type.retype", json!({}));
    app.run("retype.setScript", json!({"script": "japanese"})).unwrap();
    assert!(app.retype_running());
    retype_runs::wait(&mut app);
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
