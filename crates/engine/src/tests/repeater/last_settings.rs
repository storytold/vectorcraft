//! General › Repeat › Start New Repeaters From the Last Settings (`repeaterLastSettings`).

use super::*;

include!("../support/repeater/last_settings.rs");

#[test]
fn a_preview_replaced_by_a_queued_tool_preview_does_not_supply_the_last_settings() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    let older = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap());
    let (b, sq) = other_shapes(&mut s);
    s.execute("object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 7})).unwrap();

    s.prefs.real_time_drawing = false;
    let view = ViewInfo { smart_guides: false, ..ViewInfo::default() };
    s.select_tool("rectangle", view).unwrap();
    s.begin_interaction("Repeater Options").unwrap();
    s.preview("object.repeater.options", &json!({"ids": [older.0], "spaceX": 9})).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Down, 60.0, 60.0), view).unwrap();
    s.pointer(&PointerEvent::new(PointerKind::Drag, 85.0, 85.0), view).unwrap();
    assert!(s.doc().unwrap().interaction.as_ref().unwrap().preview_queued);
    // A direct edit replaces the queued rectangle before the tool commits.
    let square = rect(&mut s, 60.0, 60.0, 5.0, 5.0);
    s.pointer(&PointerEvent::new(PointerKind::Up, 85.0, 85.0), view).unwrap();
    assert!(!s.in_interaction());
    assert!(s.doc().unwrap().doc.node(square).is_some());

    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(7.0));
}

/// A Repeater made in a plug-in run counts once the run succeeds.
#[test]
fn a_make_inside_a_plugin_transaction_counts_once_it_succeeds() {
    let mut s = session();
    last_settings(&mut s, true);
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    shapes(&mut s);
    crate::cmd::plugin_call::transaction(&mut s, "Make Repeater", |s| s.execute("object.repeater.make", &json!({"spaceX": 3}))).unwrap();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({})).unwrap();
    assert_eq!(info(&mut s)["spaceX"], json!(3.0), "the successful transaction supplies the spacing");
}

/// A failed `command.batch`, with `discard` or without, a failed script run and a plug-in run that
/// is put back each leave the Repeater new ones start from as it was before them.
#[test]
fn a_run_that_is_put_back_leaves_the_repeater_new_ones_start_from() {
    let mut s = session();
    shapes(&mut s);
    let made = id_of(&s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap());
    let before = s.repeater_last.clone();
    assert!(before.is_some());
    let (b, sq) = other_shapes(&mut s);
    select(&mut s, &[b, sq]);
    let make = json!({"command": "object.repeater.make", "params": {"ids": [b.0, sq.0], "spaceX": 3}});
    let refused = json!({"command": "object.repeater.options", "params": {"extentW": 0}});
    assert!(s.execute("command.batch", &json!({"commands": [make, refused]})).is_err());
    assert_eq!(s.repeater_last, before, "the failed batch");
    let turn = json!({"command": "object.repeater.options", "params": {"ids": [made.0], "angle": 45}});
    // Undo commits the turn before undoing it, which ends the interaction the batch needs.
    let undo = json!({"command": "edit.undo"});
    let error = s.execute("command.batch", &json!({"discard": true, "commands": [turn, undo]})).unwrap_err().to_string();
    assert!(error.contains("`edit.undo`) failed: it ended the preview it ran in"), "{error}");
    assert_eq!(s.repeater_last, before, "the failed batch with discard");
    let source = format!("vc.run('object.repeater.make', {{ids: [{}, {}], spaceX: 3}}); throw new Error('stop');", b.0, sq.0);
    let error = s.execute("script.run", &json!({"source": source, "name": "t.js"})).unwrap_err().to_string();
    assert!(error.contains("Error: stop"), "{error}");
    assert_eq!(s.repeater_last, before, "the failed script run");
    s.execute("object.transform", &json!({"ids": [made.0], "matrix": [2, 0, 0, 2, 0, 0]})).unwrap();
    assert_eq!(s.repeater_last, before, "the transform leaves the remembered settings to be read by the next command");
    let before_doc = s.doc().unwrap().doc.clone();
    let run = crate::cmd::plugin_call::transaction(&mut s, "Make Repeater", |s| {
        let calls = crate::cmd::plugin_call::Calls::of(s, true, true);
        crate::cmd::plugin_call::call(s, &calls, "object.repeater.make", &json!({"ids": [b.0, sq.0], "spaceX": 3}))
            .expect("the make succeeds before rollback");
        assert_ne!(s.repeater_last, before, "the make refreshes the remembered settings from the transformed Repeater");
        Err(EngineError::Other("stop".into()))
    });
    assert!(matches!(run, Err(EngineError::Other(reason)) if reason == "stop"));
    assert_eq!(s.repeater_last, before, "the plug-in run's put-back");
    assert!(std::sync::Arc::ptr_eq(&before_doc, &s.doc().unwrap().doc), "the plug-in run restores the document");
}

#[test]
fn a_command_that_panics_leaves_the_repeater_new_ones_start_from() {
    let mut s = session();
    shapes(&mut s);
    s.execute("object.repeater.make", &json!({"spaceX": 7})).unwrap();
    let before = s.repeater_last.clone();
    shapes(&mut s);
    let run = s.run_guarded("test.panic", |s| {
        s.execute("object.repeater.make", &json!({"spaceX": 3})).unwrap();
        assert_ne!(s.repeater_last, before, "the make is remembered until the panic");
        panic!("after the make")
    });
    assert!(matches!(run, Err(EngineError::Internal { msg, .. }) if msg.contains("after the make")));
    assert_eq!(s.repeater_last, before);
}
