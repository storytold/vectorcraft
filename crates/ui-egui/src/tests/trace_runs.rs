//! Image Trace in the app ([`crate::trace_runs`], #3098): a trace the user asks for runs off the UI
//! thread and is applied as one undo step once it is done, unless its image changed meanwhile. A
//! newer trace of the same object replaces it; Cancel stops it; its progress window shows it.

use std::time::{Duration, Instant};

use serde_json::json;
use vectorcraft_engine::{EngineError, Session};

use crate::export_progress::{self, DELAY};
use crate::{VectorcraftApp, trace_runs};

include!("../tests/support/tests/trace_runs.rs");

/// Draws the progress window at `time` seconds → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> String {
    let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| export_progress::show(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::shapes_text(&out)
}

/// What places an image so wide that its trace has a note.
fn wide_image() -> serde_json::Value {
    let mut png = vec![];
    let img = image::RgbaImage::from_fn(1501, 20, |x, _| image::Rgba(if x < 700 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    img.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    json!({"name": "wide.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})
}

/// The warnings of the place that put a traced image in show once the trace ends, before the trace's own notes. The
/// reason a trace made nothing stays the message, and its hover lists the warnings too.
#[test]
fn a_trace_of_a_placed_image_also_shows_the_places_warnings() {
    let wide = wide_image();
    let warning = || vec!["a warning".to_string()];
    for threaded in [false, true] {
        // Without notes of its own.
        let mut app = app();
        app.trace_runs.off_the_ui_thread = threaded;
        trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), warning()).unwrap();
        assert_eq!(app.ui.status == "Tracing the image…", threaded, "{}", app.ui.status);
        wait(&mut app);
        assert_eq!(app.ui.status, "Placed with 1 note: a warning", "threaded {threaded}");

        // Traced with a note, and nothing traced.
        for (keep, is_traced) in [("#000000", true), ("#ff00ff", false)] {
            app.run("file.place", wide.clone()).unwrap();
            let p = json!({"params": {"mode": "color", "palette": "limited", "colors": 2, "keepColors": [keep]}});
            trace_runs::start_placed(&mut app, "imageTrace.make", p, warning()).unwrap();
            wait(&mut app);
            let (status, notes) = app.ui.status_notes.clone().unwrap();
            assert_eq!(app.ui.status, status);
            assert!(notes.len() > 1 && notes.iter().any(|note| note.contains("1501 × 20 pixels")), "{notes:?}");
            if is_traced {
                assert_eq!((status, &notes[0]), (format!("Placed with {} notes: a warning", notes.len()), &warning()[0]));
            } else {
                assert!(status.starts_with("Nothing was traced"), "{status}");
                assert_eq!((&notes[0], &notes[1]), (&status, &warning()[0]));
            }
        }
    }

    // Traces canceled separately each show only their own image's warnings, if any.
    let mut app = app();
    let canceled = EngineError::Cancelled.to_string();
    for warning in [Some("the first"), Some("the second"), None] {
        let placed = warning.into_iter().map(String::from).collect();
        trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), placed).unwrap();
        trace_runs::cancel_all(&mut app);
        wait(&mut app);
        assert_eq!(app.ui.status, canceled);
        assert_eq!(app.ui.status_notes, warning.map(|warning| (canceled.clone(), vec![canceled.clone(), warning.to_string()])));
    }
}

#[test]
fn placement_warnings_preserve_the_kept_status_print_parts() {
    let mut app = app();
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["a warning".into()]).unwrap();
    app.status("Not saved");
    let print_parts = Some((app.ui.status.clone(), vec!["Not saved".to_string()]));
    app.ui.status_print_parts = print_parts.clone();
    wait(&mut app);
    assert_eq!(app.ui.status, "Not saved");
    assert_eq!(app.ui.status_notes, Some(("Not saved".to_string(), ["Not saved", "a warning"].map(String::from).to_vec())));
    assert_eq!(app.ui.status_print_parts, print_parts);
}

#[test]
fn placement_warnings_preserve_a_tracked_script_print_failure() {
    let mut app = app();
    let failure = "Printing from a script failed: Printer unavailable";
    app.status(failure);
    app.ui.status_notes = Some((failure.into(), vec![failure.into()]));
    app.ui.script_print_failure_notes = vec![(1, 0)];

    let tracked_note = |app: &VectorcraftApp| {
        let [(1, index)] = app.ui.script_print_failure_notes.as_slice() else { panic!("expected one tracked failure") };
        assert_eq!(app.ui.status_notes.as_ref().and_then(|(_, notes)| notes.get(*index)).map(String::as_str), Some(failure));
    };
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["a warning".into()]).unwrap();
    tracked_note(&app);
    trace_runs::cancel_all(&mut app);
    wait(&mut app);
    tracked_note(&app);
}

#[test]
fn traces_canceled_in_the_same_frame_show_both_images_warnings() {
    let mut app = app();
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["first warning".into()]).unwrap();
    place_half_image(&mut app);
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["second warning".into()]).unwrap();
    assert_eq!(trace_runs::cancel_all(&mut app), json!({"cancelled": 2}));
    assert!(trace_runs::wait_until_done(&mut app, WAIT));
    trace_runs::poll(&mut app);
    assert!(app.trace_runs.running.is_empty());
    let canceled = EngineError::Cancelled.to_string();
    assert_eq!(app.ui.status, canceled);
    assert_eq!(app.ui.status_notes, Some((canceled.clone(), vec![canceled, "second warning".into(), "first warning".into()])));
}

/// Three images whose traces have no notes end in one frame: the message counts all their warnings. A message from before
/// that frame which looks the same stays as it is, with the warnings in its hover.
#[test]
fn traces_that_end_in_the_same_frame_count_the_warnings_of_all_their_images() {
    let trace_three = |app: &mut VectorcraftApp| {
        for (at, warning) in ["first warning", "second warning", "third warning"].into_iter().enumerate() {
            if at > 0 {
                place_half_image(app);
            }
            trace_runs::start_placed(app, "imageTrace.make", json!({"preset": "Default"}), vec![warning.into()]).unwrap();
        }
        assert_eq!(app.trace_runs.running.len(), 3);
        assert!(trace_runs::wait_until_done(app, WAIT));
    };
    let mut app = app();
    trace_three(&mut app);
    trace_runs::poll(&mut app);
    assert!(app.trace_runs.running.is_empty());
    let status = "Placed with 3 notes: first warning".to_string();
    let notes = ["first warning", "second warning", "third warning"].map(String::from).to_vec();
    assert_eq!((&app.ui.status, &app.ui.status_notes), (&status, &Some((status.clone(), notes))));

    let mut app = self::app();
    trace_three(&mut app);
    let other = "Placed with 1 note: another place";
    crate::io::show_with_notes(&mut app, other.into(), vec!["another place".into()]);
    trace_runs::poll(&mut app);
    assert_eq!(app.ui.status, other);
    let (_, notes) = app.ui.status_notes.clone().unwrap();
    assert_eq!(notes, [other, "third warning", "second warning", "first warning", "another place"]);
}

/// The notes of a trace that ends later in the same frame, on another image or as a new trace of the same one, do not
/// replace the warnings.
#[test]
fn placement_warnings_stay_beside_the_notes_of_a_later_trace() {
    for same_image in [false, true] {
        let mut app = app();
        if same_image {
            app.run("file.place", wide_image()).unwrap();
        }
        trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["a warning".into()]).unwrap();
        if !same_image {
            app.run("file.place", wide_image()).unwrap();
        }
        trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
        assert_eq!(app.trace_runs.running.len(), 2);
        assert!(trace_runs::wait_until_done(&mut app, WAIT));
        trace_runs::poll(&mut app);
        assert!(app.trace_runs.running.is_empty());
        let (status, notes) = app.ui.status_notes.clone().unwrap();
        assert_eq!((&app.ui.status, notes[0].as_str()), (&status, "a warning"), "same image {same_image}");
        assert!(notes[1..].iter().any(|note| note.contains("1501 × 20 pixels")), "same image {same_image}: {notes:?}");
    }

    // A later trace without notes keeps the notes of the first one beside its warnings.
    let mut app = app();
    app.run("file.place", wide_image()).unwrap();
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["a warning".into()]).unwrap();
    place_half_image(&mut app);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
    assert!(trace_runs::wait_until_done(&mut app, WAIT));
    trace_runs::poll(&mut app);
    let (_, notes) = app.ui.status_notes.clone().unwrap();
    assert!(notes[0] == "a warning" && notes[1..].iter().any(|note| note.contains("1501 × 20 pixels")), "{notes:?}");

    // Nor does the message of a later trace whose image is gone hide them.
    let mut app = self::app();
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["a warning".into()]).unwrap();
    place_half_image(&mut app);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
    app.run("edit.undo", json!({})).unwrap();
    assert!(trace_runs::wait_until_done(&mut app, WAIT));
    trace_runs::poll(&mut app);
    let (status, notes) = app.ui.status_notes.clone().unwrap();
    assert!(status == app.ui.status && status.contains("changed meanwhile"), "{status}");
    assert_eq!(notes, [status, "a warning".into()]);
}

/// A trace that starts again with another setting of AI Enlarge shows the warnings of the place with its own notes, also
/// when the one before it stops in an earlier frame.
#[test]
fn placement_warnings_go_on_with_a_trace_that_starts_again() {
    let mut app = app();
    app.run("file.place", wide_image()).unwrap();
    trace_runs::start_placed(&mut app, "imageTrace.make", json!({"preset": "Default"}), vec!["a warning".into()]).unwrap();
    let doc = app.session.doc().unwrap().uid;
    let target = vectorcraft_engine::cmd::image_trace_target(&app.session, &json!({})).unwrap();
    trace_runs::set_enlarge(&mut app, doc, target, true);
    assert_eq!(app.trace_runs.running.len(), 2);
    let tracing = app.ui.status.clone();
    assert!(trace_runs::finish_first(&mut app));
    assert_eq!((app.trace_runs.running.len(), &app.ui.status), (1, &tracing), "the newer trace still runs");
    trace_runs::finish_all(&mut app);
    let (status, notes) = app.ui.status_notes.clone().unwrap();
    assert_eq!((&app.ui.status, notes[0].as_str()), (&status, "a warning"));
    assert!(notes[1..].iter().any(|note| note.contains("1501 × 20 pixels")), "{notes:?}");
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
