use super::tests_support::*;
use super::*;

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
