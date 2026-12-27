use super::tests_playback::first_action;
use super::tests_support::*;
use super::*;
use craft::automation::actions::ActionStep;

/// A step that fails after Continue at a stop is named by its place in the action, the stops
/// before it counted, the excluded one too.
#[test]
fn an_error_after_a_stop_names_the_step_in_the_action() {
    let (mut app, _) = app_with_three_moves();
    let stop = ActionStep::new(STOP_STEP, json!({"message": "", "allowContinue": true}));
    let a = first_action(&app);
    app.ui.actions.insert_step(a, 1, stop.clone()).unwrap();
    app.ui.actions.insert_step(a, 3, stop).unwrap();
    app.ui.actions.insert_step(a, app.ui.actions.step_count(a), ActionStep::new("object.align", json!({}))).unwrap();
    app.ui.actions.set_step(a, 3, false).unwrap();
    assert_eq!(play(&mut app, 0, 0).unwrap()["atStop"], json!(true));
    assert_names_step(&app.run(CONTINUE_PLAYBACK, json!({})).unwrap_err(), 6, "object.align");
    assert!(app.ui.action_playing.is_none(), "the playback ended");
}

/// A View menu step before a stop plays before the playback waits there, and the steps after the
/// stop play on Continue.
#[test]
fn an_inserted_view_item_plays_up_to_a_stop() {
    let (mut app, x) = app_with_a_view_step();
    app.run(INSERT_STOP, json!({"set": 0, "action": 0, "step": 1})).unwrap();
    let r = play(&mut app, 0, 0).unwrap();
    assert_eq!(r["atStop"], json!(true), "{r}");
    assert!(app.outline_view());
    assert_eq!(x(&app), 1.0);
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!(x(&app), 7.0);
    assert!(app.outline_view(), "Outline did not play again");
}

#[test]
fn step_by_step_and_pause_for_hold_at_a_stop() {
    for (speed, seconds) in [("step", 1), ("pause", 2)] {
        let (mut app, x) = app_with_a_stop(false);
        app.run(PLAYBACK_OPTIONS, json!({"speed": speed, "seconds": seconds})).unwrap();
        let r = play(&mut app, 0, 0).unwrap();
        assert_eq!((r["pending"].clone(), r["atStop"].clone()), (json!(3), Value::Null), "{speed}");
        assert_eq!(open_kind(&app), None, "{speed}: the stop comes after the step before it is shown");
        let mut now = 0.0;
        while !waiting_at_stop(&app) {
            assert!(now < 100.0, "{speed}: the playback reaches the stop");
            frame(&mut app, now);
            now += 1.0;
        }
        assert_eq!(open_kind(&app).as_deref(), Some(crate::dialogs::action_stop::MESSAGE_KIND), "{speed}");
        for _ in 0..5 {
            assert_eq!(frame(&mut app, now + 1000.0), None, "{speed}");
            assert_eq!(x(&app), 1.0, "{speed}: no later step runs while the action waits");
        }
        let r = app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
        assert_eq!(r["pending"], json!(1), "{speed}: Play runs the next step, and the last stays for its turn");
        assert_eq!(x(&app), 3.0, "{speed}");
        for _ in 0..20 {
            if app.ui.action_playing.is_none() {
                break;
            }
            frame(&mut app, now);
            now += 10.0;
        }
        assert_eq!(x(&app), 7.0, "{speed}: the paced playback goes on to the end");
        assert!(app.ui.action_playing.is_none(), "{speed}");
    }
}

#[test]
fn a_paced_playback_holds_at_a_stop_when_another_document_became_active() {
    let (mut app, _) = app_with_a_stop(false);
    app.run(PLAYBACK_OPTIONS, json!({"speed": "pause", "seconds": 1})).unwrap();
    play(&mut app, 0, 0).unwrap();
    assert_eq!(tick_playback(&mut app, 0.0), Some(1.0));
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    app.run("shape.rectangle", json!({"x": 1, "y": 1, "width": 5, "height": 5})).unwrap();
    assert_eq!(tick_playback(&mut app, 1.0), None);
    assert!(waiting_at_stop(&app), "the stop holds the playback, as it does at Accelerated");
    assert_ne!(app.ui.status, "the action stopped playing: its document is no longer active");
    let r = app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!(r["pending"], json!(1), "Continue runs the next step in the document active now");
}

#[test]
fn stop_at_a_stop_ends_the_playback_and_keeps_the_steps_run() {
    let (mut app, x) = app_with_a_stop(false);
    let undo = undo_steps(&app);
    play(&mut app, 0, 0).unwrap();
    assert_eq!(app.run(STOP_RECORDING, json!({})).unwrap(), json!({"stopped": true}));
    assert!(app.ui.action_playing.is_none());
    assert_eq!(open_kind(&app), None, "the message box closes");
    assert_eq!(frame(&mut app, 100.0), None);
    assert_eq!(x(&app), 1.0, "the steps after the stop do not run; the one played stays");
    assert_eq!(undo_steps(&app), undo + 1);
    assert_eq!(app.run(CONTINUE_PLAYBACK, json!({})).unwrap_err(), "no action is waiting at a stop");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(x(&app), 0.0, "the step played undoes");
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app), "the action plays again after Stop");
}

#[test]
fn a_stop_with_an_empty_message_still_waits() {
    let (mut app, x) = app_with_three_moves();
    app.run(INSERT_STOP, json!({"set": 0, "action": 0, "step": 0})).unwrap();
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app));
    assert_eq!(x(&app), 1.0);
    assert_eq!(open_kind(&app).as_deref(), Some(crate::dialogs::action_stop::MESSAGE_KIND));
}

#[test]
fn a_stop_reached_while_recording_is_recorded() {
    let (mut app, _) = app_with_a_stop(false);
    app.run(START_RECORDING, json!({})).unwrap();
    play(&mut app, 0, 0).unwrap();
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    app.run(STOP_RECORDING, json!({})).unwrap();
    let recorded = set_actions(&app, 0).pop().unwrap();
    let ids: Vec<&str> = recorded.steps.iter().map(|s| s.command.as_str()).collect();
    assert_eq!(ids, ["command.batch", STOP_STEP, "command.batch"]);
    assert_eq!(recorded.steps[1].params, json!({"message": "Paint it", "allowContinue": false}));
}

#[test]
fn play_on_from_a_stop_uses_the_document_active_then() {
    let (mut app, x) = app_with_a_stop(false);
    play(&mut app, 0, 0).unwrap();
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    app.run("document.activate", json!({"index": 0})).unwrap();
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!(x(&app), 7.0);
    let (mut app, _) = app_with_a_stop(false);
    app.run(PLAYBACK_OPTIONS, json!({"speed": "step"})).unwrap();
    play(&mut app, 0, 0).unwrap();
    frame(&mut app, 0.0);
    frame(&mut app, 0.0);
    assert!(waiting_at_stop(&app));
    app.run("file.new", json!({"width": 50, "height": 50})).unwrap();
    let id = app.run("shape.rectangle", json!({"x": 0, "y": 0, "width": 5, "height": 5})).unwrap()["id"].as_u64().unwrap();
    app.run("select.set", json!({"ids": [id]})).unwrap();
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert!(app.ui.action_playing.is_some(), "a document opened at the stop does not end the playback");
    let bounds = app.session.active().unwrap().doc.node(vectorcraft_doc::NodeId(id)).unwrap().geometric_bounds().unwrap();
    assert_eq!(bounds.x0, 2.0, "the next step runs on the document active now");
}
