//! Image Trace in the app ([`crate::trace_runs`], #3098): a trace the user asks for runs off the UI
//! thread and is applied as one undo step once it is done, unless its image changed meanwhile. A
//! newer trace of the same object replaces it; Cancel stops it; its progress window shows it.

use std::time::{Duration, Instant};

use serde_json::json;
use vectorcraft_engine::Session;

use crate::export_progress::{self, DELAY};
use crate::{VectorcraftApp, trace_runs};

include!("../tests/support/tests/trace_runs.rs");

/// Draws the progress window at `time` seconds → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> String {
    let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| export_progress::show(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::shapes_text(&out)
}

/// The status bar goes on to say that the image is traced when a trace that a newer one replaced ends first.
#[test]
fn a_replaced_trace_leaves_the_message_of_the_one_that_runs() {
    let mut app = app();
    for _ in 0..2 {
        crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    }
    assert_eq!(app.trace_runs.running.len(), 2);
    assert!(trace_runs::finish_first(&mut app));
    assert_eq!((app.trace_runs.running.len(), app.ui.status.as_str()), (1, "Tracing the image…"));
    assert!(trace_runs::finish_first(&mut app));
    assert_eq!((app.trace_runs.running.len(), app.ui.status.as_str()), (0, ""));

    // A newer trace that was canceled has no message to keep.
    for _ in 0..2 {
        crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    }
    trace_runs::cancel_all(&mut app);
    assert!(trace_runs::finish_first(&mut app));
    assert_eq!((app.trace_runs.running.len(), app.ui.status.as_str()), (1, ""));
}

/// The line of a trace is in English in the status bar and in the reply, whatever language the interface has. The trace
/// that ends takes its line off.
#[test]
fn the_line_of_a_trace_is_kept_in_english() {
    let mut app = app();
    crate::i18n::in_language(crate::i18n::Lang::PSEUDO, || {
        let reply = trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
        let line = "Tracing the image…";
        assert_eq!((reply["status"].as_str(), app.ui.status.as_str()), (Some(line), line));
        assert!(trace_runs::finish_first(&mut app));
    });
    assert_eq!(app.ui.status, "");
}

/// The hover notes of a message that the trace's own message replaced go once the trace ends, but not those that a
/// script's failed print still counts in.
#[test]
fn a_trace_that_ends_drops_the_notes_of_a_replaced_message() {
    for failed_prints in [vec![], vec![(1, 0)]] {
        let mut app = app();
        app.status("Traced with 1 note: a note");
        app.ui.status_notes = Some((app.ui.status.clone(), vec!["a note".to_string()]));
        app.ui.script_print_failure_notes = failed_prints.clone();
        crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
        assert!(trace_runs::finish_first(&mut app));
        assert_eq!(app.ui.status_notes.is_some(), !failed_prints.is_empty(), "{failed_prints:?}");
    }
}

/// A trace without notes clears the message an earlier trace's notes left, with its hover notes,
/// and leaves any other message, one with the same text set since included.
#[test]
fn a_trace_without_notes_clears_an_earlier_traces_notes() {
    let mut app = app();
    let earlier = "Traced with 2 notes: a note";
    for (then, kept) in [(None, ""), (Some("Ready"), "Ready"), (Some(earlier), earlier)] {
        app.status(earlier);
        app.trace_runs.notes_status = Some((earlier.to_string(), app.ui.status_sets));
        if let Some(then) = then {
            app.status(then);
        }
        app.ui.status_notes = Some((app.ui.status.clone(), vec!["a note".to_string(), "another".to_string()]));
        let v = app.run("imageTrace.make", json!({"preset": "Default"})).unwrap();
        assert_eq!(v["warnings"], json!([]), "{then:?}");
        assert_eq!(app.ui.status, kept, "{then:?}");
        assert_eq!(app.ui.status_notes.is_none(), kept.is_empty(), "{then:?}");
        assert_eq!(app.trace_runs.notes_status, None, "{then:?}");
        app.run("edit.undo", json!({})).unwrap();
    }
}

/// The progress window opens after its delay with Cancel and Continue in Background; Continue in
/// Background closes it and the trace goes on.
#[test]
fn the_progress_window_shows_a_trace() {
    let mut app = app();
    // The app's clock stands still: the trace is only old enough for its window when made so.
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    assert!(!progress(&mut app, &ctx, 0.0).contains("Tracing the image"), "not before the delay");
    // The delay counts on the app's clock: the trace started that long ago.
    app.trace_runs.running[0].started -= DELAY;
    progress(&mut app, &ctx, DELAY + 0.05); // a new window measures itself unseen first
    let shown = progress(&mut app, &ctx, DELAY + 0.1);
    assert!(shown.contains("Tracing the image…") && shown.contains("Cancel") && shown.contains("Continue in Background"), "{shown}");
    assert_eq!(app.run("imageTrace.hideRuns", json!({})).unwrap(), json!({"hidden": 1}));
    assert!(!progress(&mut app, &ctx, DELAY + 1.0).contains("Tracing the image"));
    let before = undos(&app);
    wait(&mut app);
    assert_eq!(undos(&app), before + 1, "it went on");
}

/// A trace that ended waits for an edit under way to end, and its progress window stays away
/// meanwhile, so the edit can end.
#[test]
fn the_progress_window_of_a_trace_waits_for_an_edit() {
    let mut app = app();
    app.now_override = Some(0.0);
    let ctx = crate::testing::ui_context();
    let before = undos(&app);
    crate::menus::invoke(&mut app, "imageTrace.make", json!({"preset": "Default"}));
    app.trace_runs.running[0].started -= DELAY;
    assert!(trace_runs::wait_until_done(&mut app, WAIT), "the trace ended");
    app.session.begin_interaction("Preview").unwrap();
    trace_runs::poll(&mut app);
    assert_eq!((app.trace_runs.running.len(), undos(&app)), (1, before), "held while the edit is under way");
    progress(&mut app, &ctx, 0.0); // a new window measures itself unseen first
    assert_eq!(progress(&mut app, &ctx, 0.05), "", "the window would block the input that ends the edit");
    app.session.cancel_interaction().unwrap();
    progress(&mut app, &ctx, 0.1);
    assert!(progress(&mut app, &ctx, 0.15).contains("Tracing the image…"), "shown once the edit ended");
    wait(&mut app);
    assert_eq!(undos(&app), before + 1);
}
