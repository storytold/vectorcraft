//! AI Enlarge over stand-ins for the model and the account: nothing here downloads the model or asks a service.

use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::Duration;

use vectorcraft_engine::Session;

use super::*;
use crate::artcraft_account::stand_in;
use crate::trace_runs;

/// A broken test ends after this instead of never.
pub(crate) const GIVE_UP: Duration = Duration::from_secs(60);

/// What a [`Stand`] does with a picture.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Does {
    /// Each pixel becomes 2 × 2.
    Enlarges,
    /// Has no file: downloads until it is told to stop, or is not allowed to.
    Downloads,
    /// Has no file and can't download it.
    NoFile,
    /// Downloads until it is told to stop, though the file is complete by then.
    Arrives,
    /// Is at the picture until it is told to stop.
    Takes,
    Fails,
}

/// A stand-in for the model.
pub(crate) struct Stand {
    does: Mutex<Does>,
    /// Whether each picture came with leave to download.
    pub(crate) asked: Mutex<Vec<bool>>,
    /// Told once per picture, when the first step was reported.
    began: Sender<()>,
}

impl Stand {
    pub(crate) fn does(&self, does: Does) {
        *self.does.lock().unwrap() = does;
    }

    fn asked(&self) -> Vec<bool> {
        self.asked.lock().unwrap().clone()
    }
}

impl PictureEnlarger for Stand {
    fn enlarge(&self, picture: &TraceImage, may_download: bool, report: &(dyn Fn(EnlargeStep) -> bool + Sync)) -> Result<TraceImage, EnlargeError> {
        self.asked.lock().unwrap().push(may_download);
        let until_stopped = |step| {
            let going = report(step);
            let _ = self.began.send(());
            vectorcraft_testkit::wait_until("the enlarging to be stopped", || !going || !report(step));
            Err(EnlargeError::Stopped)
        };
        let does = *self.does.lock().unwrap();
        match does {
            Does::Enlarges => {
                let row = |y: u32| (0..picture.width * 2).flat_map(move |x| picture.pixel(x / 2, y / 2));
                Ok(TraceImage { width: picture.width * 2, height: picture.height * 2, rgba: (0..picture.height * 2).flat_map(row).collect() })
            }
            Does::Downloads if may_download => until_stopped(EnlargeStep::Downloading { done: 5, total: 20 }),
            Does::Downloads | Does::NoFile => Err(EnlargeError::NoModel),
            Does::Arrives => until_stopped(EnlargeStep::Downloading { done: 20, total: 20 })
                .or_else(|_| until_stopped(EnlargeStep::Enlarging { done: 0, total: 0 })),
            Does::Takes => until_stopped(EnlargeStep::Enlarging { done: 1, total: 4 }),
            Does::Fails => Err(EnlargeError::Failed),
        }
    }
}

/// Gives `app` a stand-in for the model → it, and the news of each picture it began.
pub(crate) fn stand(app: &mut VectorcraftApp, does: Does) -> (Arc<Stand>, Receiver<()>) {
    let (began, news) = channel();
    let stand = Arc::new(Stand { does: Mutex::new(does), asked: Mutex::default(), began });
    app.services.enlarger = Some(stand.clone());
    (stand, news)
}

/// Places a `width` × 20 px picture with a dark square in it.
pub(crate) fn place(app: &mut VectorcraftApp, width: u32) {
    let picture = image::RgbaImage::from_fn(width, 20, |x, y| image::Rgba(if x < 12 && y < 15 { [0, 0, 0, 255] } else { [255, 255, 255, 255] }));
    let mut png = vec![];
    picture.write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    app.run("file.place", json!({"name": "small.png", "dataBase64": vectorcraft_format::base64_encode(&png), "link": false})).unwrap();
}

/// A document with a 20 × 20 px picture selected, and a person who is `signed_in`.
fn app(signed_in: bool, does: Does) -> (VectorcraftApp, Arc<Stand>, Receiver<()>) {
    let mut app = VectorcraftApp::new(Session::new(), Default::default());
    app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
    place(&mut app, 20);
    stand_in::person(&mut app, signed_in);
    let (stand, news) = stand(&mut app, does);
    tick(&mut app);
    app.trace_runs.off_the_ui_thread = true;
    (app, stand, news)
}

/// The settings and results the selected Image Trace object stores.
fn stored(app: &VectorcraftApp) -> Value {
    crate::panels::first_selected(app).unwrap().extras().trace.as_deref().cloned().unwrap_or_default()
}

/// The person makes a trace, which ends → what it stores.
#[track_caller]
fn make(app: &mut VectorcraftApp, params: Value) -> Value {
    trace_runs::start(app, "imageTrace.make", params, false).unwrap();
    end(app);
    stored(app)
}

#[track_caller]
fn end(app: &mut VectorcraftApp) {
    assert!(trace_runs::wait_until_done(app, GIVE_UP), "the trace ends");
    trace_runs::poll(app);
}

fn undos(app: &VectorcraftApp) -> usize {
    app.session.doc().unwrap().history.undo.len()
}

#[test]
fn a_person_signed_in_traces_the_enlarged_picture_and_enlarges_it_once() {
    let (mut app, stand, _news) = app(true, Does::Enlarges);
    let before = undos(&app);
    let made = make(&mut app, json!({"preset": "Default"}));
    assert_eq!((&made["info"]["enlarge"], &made["params"]["enlarge"], &made["preset"]), (&json!("used"), &json!(true), &json!("Default")));
    assert_eq!(undos(&app), before + 1);
    // Another preset, for the same picture: the enlarged one is kept, and so is the object's setting.
    let made = make(&mut app, json!({"preset": "3 Colors"}));
    assert_eq!((&made["info"]["enlarge"], &made["params"]["enlarge"]), (&json!("used"), &json!(true)));
    assert_eq!(stand.asked(), [true]);
    // Another picture is not taken for it.
    place(&mut app, 24);
    make(&mut app, json!({"preset": "Default"}));
    assert_eq!(stand.asked(), [true, true]);
}

/// Signed out, the trace is the one that the picture gives without AI Enlarge, and it says nothing.
#[test]
fn a_person_signed_out_gets_todays_trace_without_a_word() {
    let traced = |on: bool| {
        let (mut app, stand, _news) = app(false, Does::Enlarges);
        app.ui.image_trace_enlarge = on;
        let made = make(&mut app, json!({"preset": "Default"}));
        assert!(stand.asked().is_empty());
        assert!(app.ui.status.is_empty(), "{}", app.ui.status);
        let counts = ["paths", "anchors", "colors"].map(|key| made["info"][key].clone());
        (counts, made["info"]["enlarge"].clone())
    };
    let (with, without) = (traced(true), traced(false));
    assert_eq!(with.0, without.0);
    assert_eq!((with.1, without.1), (json!("signedOut"), Value::Null));
}

/// Before the window has read who is signed in, the shared list of accounts says it.
#[test]
fn an_account_that_was_not_read_yet_counts_as_the_shared_list_has_it() {
    for (listed, outcome) in [(true, "used"), (false, "signedOut")] {
        let (mut app, ..) = app(false, Does::Enlarges);
        stand_in::unread(&mut app, listed);
        tick(&mut app);
        assert_eq!(make(&mut app, json!({"preset": "Default"}))["info"]["enlarge"], outcome);
    }
}

/// A script that waits for the window's first frame has AI Enlarge in that frame.
#[test]
fn a_script_in_the_first_frame_enlarges_the_picture() {
    let (mut app, stand, _news) = app(true, Does::Enlarges);
    app.session.trace_enlarger = None;
    app.session.script_frames = true;
    let source = "vc.run('imageTrace.make', {preset: 'Default', params: {enlarge: true}})";
    app.run("script.run", json!({"source": source, "name": "t.js"})).unwrap();
    app.tick(&egui::Context::default());
    assert!(!app.session.script_running(), "one frame runs it");
    assert_eq!((stored(&app)["info"]["enlarge"].as_str(), stand.asked().len()), (Some("used"), 1));
}

#[test]
fn cancel_during_the_download_traces_the_small_picture_until_the_person_tries_again() {
    let (mut app, stand, news) = app(true, Does::Downloads);
    let before = undos(&app);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
    news.recv_timeout(GIVE_UP).unwrap();
    let id = vectorcraft_engine::cmd::image_trace_target(&app.session, &Value::Null).unwrap();
    let doc = app.session.doc().unwrap().uid;
    assert_eq!(trace_runs::enlarging(&app, doc, id), Some(Stage::Downloading));
    assert_eq!(trace_runs::cancel_all(&mut app), json!({"cancelled": 1}));
    end(&mut app);
    assert_eq!(stored(&app)["info"]["enlarge"], "failed");
    assert_eq!(undos(&app), before + 1);
    assert!(app.ui.status.ends_with(vectorcraft_engine::cmd::ENLARGE_FAILED), "{}", app.ui.status);
    // The next trace neither downloads nor warns again.
    assert!(gave_up(&app));
    make(&mut app, json!({"preset": "3 Colors"}));
    assert_eq!((stand.asked().len(), app.ui.status.as_str()), (1, ""));
    // Asked again, it is there.
    stand.does(Does::Enlarges);
    try_again(&app);
    assert_eq!(make(&mut app, json!({"preset": "Default"}))["info"]["enlarge"], "used");
}

/// Cancel at the end of the download counts, also when the file is there by then. The next trace has it.
#[test]
fn cancel_as_the_download_ends_traces_the_small_picture() {
    let (mut app, stand, news) = app(true, Does::Arrives);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
    news.recv_timeout(GIVE_UP).unwrap();
    trace_runs::cancel_all(&mut app);
    end(&mut app);
    assert_eq!(stored(&app)["info"]["enlarge"], "failed");
    assert!(!gave_up(&app), "the file is there");
    stand.does(Does::Enlarges);
    assert_eq!(make(&mut app, json!({"preset": "Default"}))["info"]["enlarge"], "used");
}

/// A second Cancel, and one while the picture is enlarged, stop the trace.
#[test]
fn cancel_while_it_enlarges_changes_nothing() {
    let (mut app, _stand, news) = app(true, Does::Takes);
    let before = undos(&app);
    trace_runs::start(&mut app, "imageTrace.make", json!({"preset": "Default"}), false).unwrap();
    news.recv_timeout(GIVE_UP).unwrap();
    trace_runs::cancel_all(&mut app);
    end(&mut app);
    assert_eq!(undos(&app), before);
    assert!(!gave_up(&app), "the model is there");
}

/// One picture that can't be enlarged says nothing about the next.
#[test]
fn a_picture_that_fails_is_traced_at_its_own_size() {
    let (mut app, stand, _news) = app(true, Does::Fails);
    assert_eq!(make(&mut app, json!({"preset": "Default"}))["info"]["enlarge"], "failed");
    assert!(app.ui.status.ends_with(vectorcraft_engine::cmd::ENLARGE_FAILED), "{}", app.ui.status);
    assert!(!gave_up(&app));
    make(&mut app, json!({"preset": "Default"}));
    assert_eq!(stand.asked().len(), 2);
}

/// A command has AI Enlarge only when it asks for it, and never downloads the model.
#[test]
fn a_command_asks_for_it_and_never_downloads() {
    let (mut app, stand, _news) = app(true, Does::Enlarges);
    let make =
        |app: &mut VectorcraftApp, params: Value| app.session.execute("imageTrace.make", &json!({"params": params})).unwrap()["enlarge"].clone();
    assert_eq!(make(&mut app, json!({})), Value::Null);
    assert!(stand.asked().is_empty());
    assert_eq!(make(&mut app, json!({"enlarge": true})), "used");
    assert_eq!(stand.asked(), [false]);
    // Its failure is not the person's: their next trace still tries.
    place(&mut app, 24);
    stand.does(Does::Downloads);
    assert_eq!(make(&mut app, json!({"enlarge": true})), "failed");
    assert!(!gave_up(&app));
    // Use ArtCraft in This App, turned off, takes it away.
    app.ui.artcraft.on = false;
    tick(&mut app);
    assert_eq!(make(&mut app, json!({"enlarge": true})), "signedOut");
    assert_eq!(stand.asked().len(), 2);
}

/// Use ArtCraft in This App, turned off, also counts for a trace that was started before and has not come to its
/// picture.
#[test]
fn a_trace_that_waits_does_not_enlarge_once_artcraft_is_off() {
    let (mut app, stand, _news) = app(true, Does::Enlarges);
    let (waits, _) = for_trace(&app, true).unwrap();
    app.ui.artcraft.on = false;
    tick(&mut app);
    let picture = TraceImage { width: 1, height: 1, rgba: vec![0, 0, 0, 255] };
    assert!(matches!(waits.enlarge(&picture, &|| true), Err(EnlargeFault::SignedOut)));
    assert!(stand.asked().is_empty());
}

/// A trace that automation starts in the window is a command's, not the person's.
#[test]
fn automation_in_the_window_neither_turns_it_on_nor_downloads() {
    let (mut app, stand, _news) = app(true, Does::Enlarges);
    app.ui.answering_control = true;
    assert_eq!(make(&mut app, json!({"preset": "Default"}))["params"]["enlarge"], Value::Null);
    make(&mut app, json!({"preset": "Default", "params": {"enlarge": true}}));
    assert_eq!(stand.asked(), [false]);
}

/// A picture that is not traced yet takes the preference, an Image Trace object keeps its own setting, and what the
/// params or their preset say stays.
#[test]
fn the_setting_comes_from_the_object_else_from_the_preference() {
    let (mut app, ..) = app(true, Does::Enlarges);
    let given = |app: &mut VectorcraftApp, params: Value| with_setting(app, params)["params"]["enlarge"].clone();
    assert_eq!(given(&mut app, json!({"preset": "Default"})), true);
    assert_eq!(given(&mut app, json!({"params": {"enlarge": false}})), false);
    app.run("imageTrace.presets.save", json!({"name": "As It Is", "params": {"enlarge": false}})).unwrap();
    assert_eq!(given(&mut app, json!({"preset": "As It Is"})), Value::Null);
    app.ui.image_trace_enlarge = false;
    assert_eq!(given(&mut app, json!({"preset": "Default"})), Value::Null);
    // Traced without it, then with it, whatever the preference is.
    make(&mut app, json!({"preset": "Default"}));
    app.ui.image_trace_enlarge = true;
    assert_eq!(given(&mut app, json!({"preset": "Default"})), Value::Null);
    make(&mut app, json!({"preset": "Default", "params": {"enlarge": true}}));
    app.ui.image_trace_enlarge = false;
    assert_eq!(given(&mut app, json!({"preset": "Default"})), true);
    // Nothing is added in a window that does not offer it.
    app.services.enlarger = None;
    assert_eq!(given(&mut app, json!({"preset": "Default"})), Value::Null);
}
