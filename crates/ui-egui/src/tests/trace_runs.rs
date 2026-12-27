//! Image Trace in the app ([`crate::trace_runs`], #3098): a trace the user asks for runs off the UI
//! thread and is applied as one undo step once it is done, unless its image changed meanwhile. A
//! newer trace of the same object replaces it; Cancel stops it; its progress window shows it.

use std::time::{Duration, Instant};

use serde_json::json;
use vectorcraft_engine::{EngineError, Session};

use crate::export_progress::{self, DELAY};
use crate::{VectorcraftApp, trace_runs};

/// How long a test waits for a trace to end.
const WAIT: Duration = Duration::from_secs(60);

/// An app with a 100 × 100 pt document and a 40 × 40 px image placed in it, selected; traces run
/// off the UI thread.
fn app() -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    place_half_image(&mut app);
    app.trace_runs.off_the_ui_thread = true;
    app
}

fn place_half_image(app: &mut VectorcraftApp) {
    let img = image::RgbaImage::from_fn(40, 40, |x, y| image::Rgba(if x < 20 && y < 30 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    {
        let __dyn: image::DynamicImage = img.into();
        let (__w, __h) = (__dyn.width(), __dyn.height());
        let (__layout, __sample, __raw) = match __dyn {
            image::DynamicImage::ImageLuma8(b) => (craft_image_codecs::ChannelLayout::Gray, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLumaA8(b) => (craft_image_codecs::ChannelLayout::GrayA, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgb8(b) => (craft_image_codecs::ChannelLayout::Rgb, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageRgba8(b) => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, b.into_raw()),
            image::DynamicImage::ImageLuma16(b) => (
                craft_image_codecs::ChannelLayout::Gray,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageLumaA16(b) => (
                craft_image_codecs::ChannelLayout::GrayA,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgb16(b) => (
                craft_image_codecs::ChannelLayout::Rgb,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            image::DynamicImage::ImageRgba16(b) => (
                craft_image_codecs::ChannelLayout::Rgba,
                craft_image_codecs::SampleType::U16,
                b.into_raw().into_iter().flat_map(|s| s.to_ne_bytes()).collect(),
            ),
            other => (craft_image_codecs::ChannelLayout::Rgba, craft_image_codecs::SampleType::U8, other.into_rgba8().into_raw()),
        };
        let __cimg = craft_image_codecs::Image::from_raw(__w, __h, __layout, __sample, __raw).unwrap();
        craft_image_codecs::encode(&__cimg, craft_image_codecs::Format::Png, &craft_image_codecs::EncodeOptions::default())
            .map(|__b| png.extend_from_slice(&__b))
    }
    .unwrap();
    let data = vectorcraft_format::base64_encode(&png);
    app.run("file.place", json!({"name": "half.png", "dataBase64": data, "link": false})).unwrap();
}

/// Applies the traces' results as the frames would, until none is left (at most 30 s).
fn wait(app: &mut VectorcraftApp) {
    let t0 = Instant::now();
    while !app.trace_runs.running.is_empty() && t0.elapsed() < Duration::from_secs(30) {
        trace_runs::poll(app);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(app.trace_runs.running.is_empty(), "still running");
}

/// Undo steps of the active document.
fn undos(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

/// Draws the progress window at `time` seconds → the texts it drew.
fn progress(app: &mut VectorcraftApp, ctx: &egui::Context, time: f64) -> String {
    let mut out = ctx.run_ui(egui::RawInput { time: Some(time), ..Default::default() }, |ui| export_progress::show(app, ui));
    out.textures_delta.clear();
    crate::tests_labels::shapes_text(&out)
}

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
    let ctx = app.ui_ctx.clone().expect("a window");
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
    app.trace_runs.off_the_ui_thread = false;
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
            app.trace_runs.off_the_ui_thread = threaded;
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
