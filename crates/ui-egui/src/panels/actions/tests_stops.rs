use super::tests_playback::{first_action, host_frame, on_host};
use super::tests_support::*;
use super::*;
use crate::dialogs::action_playback::PlaybackDialog;
use crate::dialogs::action_stop::StopMessage;
use craft::automation::actions::ActionStep;
use craft::ui::dialog::StackDialog;

/// Makes `steps` the steps of the action [`app_with_three_moves`] builds.
fn set_steps(app: &mut VectorcraftApp, steps: &[(&str, Value)]) {
    let a = first_action(app);
    for step in (0..app.ui.actions.step_count(a)).rev() {
        app.ui.actions.delete_step(a, step).unwrap();
    }
    for (at, (command, params)) in steps.iter().enumerate() {
        app.ui.actions.insert_step(a, at, ActionStep::new(*command, params.clone())).unwrap();
    }
}

/// Whether a stop's message box is open.
fn message_open(app: &VectorcraftApp) -> bool {
    app.dialogs().unwrap().with(|host| host.is_open::<StopMessage>())
}

/// Sets the answer of the stop's message box, as automation's `ui.dialog.set` does: `"proceed"` is Continue and
/// `"cancel"` is Stop. Refused for an answer the box has no button for.
fn choose(app: &VectorcraftApp, choice: &str) -> Result<(), String> {
    let ctx = app.ui_ctx.clone().unwrap();
    app.dialogs().unwrap().with(|host| -> Result<(), String> {
        let id = host.get::<StopMessage>().map(|stop| stop.id()).ok_or("no stop message is open")?;
        host.set_json_field(&ctx, id, "choice", json!(choice))
    })
}

/// At Accelerated, the steps up to a stop play as saved steps, as they do without a stop: a key
/// their command no longer reads, recorded by an older version, is taken.
#[test]
fn steps_before_a_stop_play_with_a_key_no_longer_read() {
    let (mut app, _) = app_with_three_moves();
    let old = json!({"x": 10, "y": 50, "width": 20, "height": 20, "cornerStyle": "round"});
    assert!(app.run("shape.rectangle", old.clone()).is_err());
    let stop = (STOP_STEP, json!({"message": "", "allowContinue": false}));
    set_steps(&mut app, &[("shape.rectangle", old), stop]);
    let shapes = app.session.active().unwrap().doc.layers[0].children().unwrap().len();
    let r = play(&mut app, 0, 0).unwrap();
    assert_eq!(r["atStop"], json!(true), "{r}");
    assert_eq!(app.session.active().unwrap().doc.layers[0].children().unwrap().len(), shapes + 1);
    assert!(!app.session.replaying());
}

#[test]
fn accelerated_playback_holds_at_a_stop_and_play_plays_the_rest() {
    let (mut app, x) = app_with_a_stop(false);
    let undo = undo_steps(&app);
    let r = play(&mut app, 0, 0).unwrap();
    assert_eq!((r["pending"].clone(), r["atStop"].clone(), r["results"].as_array().map(Vec::len)), (json!(2), json!(true), Some(1)));
    assert_eq!(x(&app), 1.0, "the step before the stop runs");
    assert!(message_open(&app), "the stop shows its message");
    assert!(choose(&app, "proceed").is_err(), "without Allow Continue the message offers no Continue");
    for now in [0.0, 100.0, 1000.0] {
        assert_eq!(frame(&mut app, now), None);
        assert_eq!(x(&app), 1.0, "no later step runs while the action waits");
    }
    assert_eq!(play(&mut app, 0, 0).unwrap_err(), "an action is already playing");
    let r = app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!((r["pending"].clone(), r["atStop"].clone()), (json!(0), Value::Null));
    assert_eq!(x(&app), 7.0, "Play runs every step after the stop");
    assert!(app.ui.action_playing.is_none());
    assert_eq!(open_kind(&app), None, "the message box closes");
    assert_eq!(undo_steps(&app), undo + 2, "the steps on each side of the stop are one undo step each");
    assert_eq!(app.run(CONTINUE_PLAYBACK, json!({})).unwrap_err(), "no action is waiting at a stop");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(x(&app), 1.0, "one undo takes back the steps after the stop");
    app.run("edit.undo", json!({})).unwrap();
    assert_eq!(x(&app), 0.0, "and one more the steps before it");
}

/// While a panel shows in its icon column's flyout, a playback that reaches a stop shows its message at once: the flyout
/// is not a dialog, and the playback does not stall behind it.
#[test]
fn a_stop_shows_its_message_while_a_panel_shows_in_its_flyout() {
    let (app, x) = app_with_a_stop(false);
    let (mut app, mut frame) = crate::opening::tests::panel_in_flyout(app);
    let r = play(&mut app, 0, 0).unwrap();
    assert_eq!(r["atStop"], json!(true), "{r}");
    assert_eq!(x(&app), 1.0, "the step before the stop runs");
    frame(&mut app);
    assert!(message_open(&app), "the stop shows its message");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!(x(&app), 7.0, "Play runs every step after the stop");
}

#[test]
fn allow_continue_offers_continue_and_stop_closes_the_box_and_keeps_waiting() {
    let (mut app, x) = app_with_a_stop(true);
    play(&mut app, 0, 0).unwrap();
    assert_eq!(choose(&app, "proceed"), Ok(()), "Allow Continue offers Continue");
    on_host(&mut app, |host, ctx| host.confirm::<StopMessage>(ctx));
    assert_eq!(x(&app), 7.0, "Continue plays the rest");
    assert!(app.ui.action_playing.is_none());
    assert!(!message_open(&app));

    let (mut app, x) = app_with_a_stop(false);
    play(&mut app, 0, 0).unwrap();
    assert!(choose(&app, "proceed").is_err(), "without Allow Continue there is no Continue");
    assert_eq!(choose(&app, "cancel"), Ok(()), "Stop is offered");
    on_host(&mut app, |host, ctx| host.confirm::<StopMessage>(ctx));
    assert!(!message_open(&app), "the box's only button closes it");
    assert!(waiting_at_stop(&app), "the action waits for the manual task");
    assert_eq!(x(&app), 1.0);
    frame(&mut app, 100.0);
    assert!(!message_open(&app), "the box does not open again");
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!(x(&app), 7.0);

    let (mut app, x) = app_with_a_stop(true);
    play(&mut app, 0, 0).unwrap();
    on_host(&mut app, |host, ctx| host.cancel::<StopMessage>(ctx));
    assert!(!message_open(&app));
    assert!(waiting_at_stop(&app), "Stop closes the box and the action waits");
    assert_eq!(x(&app), 1.0);
}

#[test]
fn stops_first_last_and_in_a_row_each_wait() {
    let (mut app, x) = app_with_three_moves();
    let stop = |message: &str| (STOP_STEP, json!({"message": message, "allowContinue": false}));
    let moved = ("object.move", json!({"dx": 1, "dy": 0}));
    set_steps(&mut app, &[stop("first"), stop("second"), moved, stop("last")]);
    // Which open of the stop's message box shows: the host numbers every open, so each stop's own box has a new one.
    let shown = |app: &VectorcraftApp| {
        app.dialogs()?.with(|host| {
            let id = host.get::<StopMessage>()?.id();
            host.open_serial(id)
        })
    };
    assert_eq!(play(&mut app, 0, 0).unwrap()["atStop"], json!(true));
    let first = shown(&app);
    assert_eq!((first.is_some(), x(&app)), (true, 0.0));
    assert_eq!(app.run(CONTINUE_PLAYBACK, json!({})).unwrap()["atStop"], json!(true));
    let second = shown(&app);
    assert_eq!((second.is_some() && second != first, x(&app)), (true, 0.0), "the second stop shows its own message");
    assert_eq!(app.run(CONTINUE_PLAYBACK, json!({})).unwrap()["atStop"], json!(true));
    let last = shown(&app);
    assert_eq!((last.is_some() && last != second, x(&app)), (true, 1.0), "the last stop shows its own message");
    assert_eq!(app.run(CONTINUE_PLAYBACK, json!({})).unwrap(), json!({"results": [], "pending": 0}));
    assert!(app.ui.action_playing.is_none(), "after the last stop the playback ends");
    assert_eq!(shown(&app), None);
}

#[test]
fn a_stop_nested_in_a_recorded_batch_holds_too() {
    let (mut app, x) = app_with_three_moves();
    let moved = json!({"command": "object.move", "params": {"dx": 1, "dy": 0}});
    let stop = json!({"command": STOP_STEP, "params": {"message": "Inner", "allowContinue": false}});
    set_steps(&mut app, &[("command.batch", json!({"commands": [moved, stop, moved]}))]);
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app));
    assert_eq!(x(&app), 1.0);
    app.run(CONTINUE_PLAYBACK, json!({})).unwrap();
    assert_eq!(x(&app), 2.0);
}

#[test]
fn the_message_waits_for_a_dialog_already_open() {
    let (mut app, _) = app_with_a_stop(false);
    let playback_open = |app: &VectorcraftApp| app.dialogs().unwrap().with(|host| host.is_open::<PlaybackDialog>());
    crate::dialogs::action_playback::open(&mut app);
    // The window shows the dialog before the action plays: a dialog is open while the window shows its layer.
    host_frame(&mut app, false);
    play(&mut app, 0, 0).unwrap();
    assert!(waiting_at_stop(&app));
    host_frame(&mut app, false);
    assert!(playback_open(&app), "the open dialog stays");
    assert!(!message_open(&app), "the message waits for it");
    on_host(&mut app, |host, ctx| host.cancel::<PlaybackDialog>(ctx));
    // The frame after the close still began with the dialog's layer shown; the next one shows the message.
    host_frame(&mut app, false);
    host_frame(&mut app, false);
    assert!(!playback_open(&app));
    assert!(message_open(&app), "the message shows once it closes");
}
