//! Image Trace in the app ([`crate::trace_runs`], #3098): a trace the user asks for runs off the UI
//! thread and is applied as one undo step once it is done, unless its image changed meanwhile. A
//! newer trace of the same object replaces it; Cancel stops it; its progress window shows it.

use std::time::{Duration, Instant};

use serde_json::json;
use vectorcraft_engine::{EngineError, Session};

use crate::{VectorcraftApp, trace_runs};

include!("../../../ui-egui/src/tests/support/tests/trace_runs.rs");

/// Object › Image Trace › Make traces in the background, the status bar saying so, and its result is
/// one undo step, the Image Trace object selected.
#[test]
fn make_traces_off_the_ui_thread_as_one_undo_step() {
    let mut app = app();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert_eq!(app.trace_runs.running.len(), 1);
    assert_eq!(app.ui.status, "Tracing the image…");
    assert_eq!(undos(&app), before, "nothing yet");
    wait(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), before + 1, "one undo step");
    assert_eq!(st.history.undo.last().unwrap().label, "Image Trace");
    let [id] = st.selection.objects[..] else { panic!("{:?}", st.selection.objects) };
    assert_eq!(st.doc.node(id).unwrap().name.as_deref(), Some("Image Trace"));
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
    // Make and Expand too.
    crate::menus::invoke(&mut app, "imageTrace.makeAndExpand", json!({"preset": "Default"}));
    assert_eq!(app.trace_runs.running.len(), 1);
    wait(&mut app);
    assert_eq!(app.session.doc().unwrap().history.undo.last().unwrap().label, "Image Trace (Make and Expand)");
}

/// The app with the Image Trace panel docked with the Gradient panel in the icon column and open in its flyout, drawn in
/// a window: the frames it takes run it.
fn in_flyout() -> (VectorcraftApp, impl FnMut(&mut VectorcraftApp)) {
    let mut app = crate::testing::windowed(app());
    let ctx = app.ui_ctx().clone().expect("a window");
    let mut time = 0.0;
    let mut frame = move |app: &mut VectorcraftApp| {
        time += 0.05;
        crate::testing::app_frame(app, &ctx, egui::RawInput { time: Some(time), ..Default::default() });
    };
    frame(&mut app);
    app.run("window.panel.dock", json!({"panel": "imageTrace", "onto": "gradient"})).unwrap();
    for _ in 0..3 {
        frame(&mut app);
    }
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the panel shows in its icon column's flyout");
    (app, frame)
}

/// A trace the Image Trace panel starts while it shows in its icon column's flyout is applied while the flyout stays
/// open: the flyout asks nothing, so the result does not wait for it to close (#11147).
#[test]
fn a_trace_from_the_panel_in_a_flyout_is_applied_while_the_flyout_shows() {
    let (mut app, mut frame) = in_flyout();
    let before = undos(&app);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), true).unwrap();
    assert!(trace_runs::wait_until_done(&mut app, WAIT), "the trace ended");
    frame(&mut app);
    assert!(app.trace_runs.running.is_empty(), "the trace was applied");
    assert_eq!(undos(&app), before + 1, "one undo step");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
}

/// A dialog opened over the flyout still holds a finished trace until it closes: its OK acts on the document the
/// trace changes.
#[test]
fn a_dialog_over_the_flyout_still_holds_the_trace() {
    let (mut app, mut frame) = in_flyout();
    let before = undos(&app);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), true).unwrap();
    crate::menus::invoke(&mut app, "view.rotate", json!({}));
    assert!(trace_runs::wait_until_done(&mut app, WAIT), "the trace ended");
    frame(&mut app);
    assert_eq!((app.trace_runs.running.len(), undos(&app)), (1, before), "held while the Rotate View dialog asks");
    let dialog = super::picks::open_dialogs(&app).pop().expect("the Rotate View dialog").id;
    super::picks::answer_dialog(&mut app, dialog, &[("angle", json!(0))], true);
    assert!(super::picks::open_dialogs(&app).is_empty(), "OK closed the dialog");
    // The first frame after it still reads the pass the dialog showed in.
    frame(&mut app);
    frame(&mut app);
    assert!(app.trace_runs.running.is_empty(), "applied once the dialog closed");
    assert_eq!(undos(&app), before + 1);
}

/// Starting a trace asks for a frame, so its result is picked up without input: the frame that
/// started it may have asked for its next one before it did (#4617 review).
#[test]
fn starting_a_trace_asks_for_a_frame() {
    let mut app = app();
    let ctx = crate::testing::ui_context();
    app.adopt_context(&ctx);
    for _ in 0..5 {
        if !ctx.has_requested_repaint() {
            break;
        }
        let mut out = ctx.run_ui(Default::default(), |_| {});
        out.textures_delta.clear();
    }
    assert!(!ctx.has_requested_repaint(), "the context settled");
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert_eq!(app.trace_runs.running.len(), 1);
    assert!(ctx.has_requested_repaint());
    wait(&mut app);
}

/// Without threads (the web, `VECTORCRAFT_SYNC_OPEN`, unit tests that don't ask), Make traces at once.
#[test]
fn without_threads_make_traces_at_once() {
    let mut app = app();
    app.set_trace_off_the_ui_thread(false);
    let before = undos(&app);
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert!(app.trace_runs.running.is_empty());
    assert_eq!(undos(&app), before + 1);
}

/// A trace's notes: the status bar names how many there are and the first of them, and keeps them
/// all, in the reply's order, for the message's hover. Make and Make and Expand, at once, off the
/// UI thread and from the Image Trace panel; a trace without notes leaves the status bar empty.
/// A trace that made no paths shows its first note as it is, and keeps them all for the hover.
#[test]
fn a_trace_shows_how_many_notes_it_has() {
    let mut app = app();
    let img = image::RgbaImage::from_fn(1501, 20, |x, _| image::Rgba(if x < 700 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    let slow = "The image is 1501 × 20 pixels, more than 1500 on a side: it is traced, but more slowly. A lower-fidelity preset or a smaller copy of the image traces faster.";
    let some = ("#000000", "keepColors: none of the colors the trace found matches #00ffff, so nothing of it is traced.");
    let none = ("#ff00ff", "Nothing was traced: none of the colors the trace found matches keepColors (#ff00ff, #00ffff).");
    for (command, threaded, from_panel) in
        [("imageTrace.make", false, false), ("imageTrace.make", true, false), ("imageTrace.makeAndExpand", true, true)]
    {
        for (keep, first) in [some, none] {
            app.run("file.place", json!({"name": "wide.png", "dataBase64": data, "link": false})).unwrap();
            app.set_trace_off_the_ui_thread(threaded);
            app.ui.status.clear();
            let p = json!({"params": {"mode": "color", "palette": "limited", "colors": 2, "keepColors": [keep, "#00ffff"]}});
            trace_runs::start(&mut app, command, p, from_panel).unwrap();
            wait(&mut app);
            let notes = [first, slow].map(String::from).to_vec();
            let status = if keep == some.0 { format!("Traced with 2 notes: {first}") } else { first.to_string() };
            assert_eq!(app.ui.status, status, "{command}, threaded {threaded}");
            assert_eq!(app.ui.status_notes, Some((status, notes)), "{command}, threaded {threaded}");
        }
    }
    // The 40 × 40 px image of [`app`] traces without notes: the status bar stays empty.
    let mut app = self::app();
    for command in ["imageTrace.make", "imageTrace.makeAndExpand"] {
        app.ui.status.clear();
        let v = app.run(command, json!({"preset": "Default"})).unwrap();
        assert_eq!(v["warnings"], json!([]), "{command}");
        assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("", &None), "{command}");
        app.run("edit.undo", json!({})).unwrap();
    }
}

/// A batch that traces shows the trace's notes as the command alone does, and one whose trace has none clears
/// them. A batch that undoes its steps leaves the status bar as it was.
#[test]
fn a_batch_shows_the_notes_of_its_trace() {
    let mut app = app();
    let note = "keepColors: none of the colors the trace found matches #00ffff, so nothing of it is traced.";
    let traced = json!({"params": {"mode": "color", "palette": "limited", "colors": 2, "keepColors": ["#000000", "#00ffff"]}});
    let batch =
        |discard: bool, params: &serde_json::Value| json!({"discard": discard, "commands": [{"command": "imageTrace.make", "params": params}]});
    app.ui.status.clear();
    app.run("command.batch", batch(true, &traced)).unwrap();
    assert_eq!(app.ui.status, "", "undone");
    app.run("command.batch", batch(false, &traced)).unwrap();
    let status = format!("Traced with 1 note: {note}");
    assert_eq!(app.ui.status, status);
    assert_eq!(app.ui.status_notes, Some((status, vec![note.to_string()])));
    app.run("command.batch", batch(false, &json!({"preset": "Default"}))).unwrap();
    assert_eq!((app.ui.status.as_str(), &app.ui.status_notes), ("", &None), "a trace without notes");
}

/// Nothing to trace fails at once, before anything runs.
#[test]
fn nothing_to_trace_fails_at_once() {
    let mut app = app();
    app.run("select.none", json!({})).unwrap();
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert!(app.trace_runs.running.is_empty());
    assert!(!app.ui.status.is_empty(), "the status bar says why");
}

/// A second trace of the same object replaces the one running: only it is applied, and the first
/// ends without a word.
#[test]
fn a_new_trace_of_the_same_object_replaces_the_one_running() {
    let mut app = app();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Black and White Logo"}));
    assert_eq!(app.trace_runs.running.len(), 2);
    wait(&mut app);
    let st = app.session.doc().unwrap();
    assert_eq!(st.history.undo.len(), before + 1, "the newer trace alone");
    let [id] = st.selection.objects[..] else { panic!() };
    let stored = st.doc.node(id).unwrap().extras().trace.as_deref().cloned().unwrap();
    assert_eq!(stored["preset"], "Black and White Logo");
    assert!(app.ui.status.is_empty(), "{}", app.ui.status);
}

/// Cancel (the progress window's, `imageTrace.cancelRuns`) changes nothing, even when the trace
/// had ended just before it.
#[test]
fn cancel_changes_nothing() {
    let mut app = app();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert_eq!(app.run("imageTrace.cancelRuns", json!({})).unwrap(), json!({"cancelled": 1}));
    wait(&mut app);
    assert_eq!(undos(&app), before);
    assert_eq!(app.ui.status, EngineError::Cancelled.to_string());
}

/// An image moved while it is traced doesn't take the trace: nothing changes, and the status bar
/// says to trace it again.
#[test]
fn a_trace_needs_its_image_as_it_was() {
    let mut app = app();
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    app.run("object.move", json!({"dx": 5, "dy": 0})).unwrap();
    let before = undos(&app);
    wait(&mut app);
    assert_eq!(undos(&app), before, "nothing changes");
    assert!(app.ui.status.contains("changed meanwhile: trace it again"), "{}", app.ui.status);
}

/// A trace started before File › Revert doesn't apply after it, even when the document was
/// reverted to the same image: nothing changes, and the status bar says why.
#[test]
fn a_trace_started_before_a_revert_does_not_apply() {
    let mut app = app();
    let i = app.session.active_index().unwrap();
    let copy = (*app.session.doc().unwrap().doc).clone();
    let [img] = app.session.doc().unwrap().selection.objects[..] else { panic!("the image is selected") };
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert!(app.session.replace_document(i, copy));
    wait(&mut app);
    assert_eq!(undos(&app), 0, "nothing changes");
    let st = app.session.doc().unwrap();
    assert!(matches!(st.doc.node(img).unwrap().kind, vectorcraft_doc::NodeKind::Image(_)), "the image is not traced");
    assert_eq!(app.ui.status, "Image Trace finished, but its document was reverted: trace it again");
}
