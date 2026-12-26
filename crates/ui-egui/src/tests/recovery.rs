//! Data Recovery in the app: the timer (driven by a fake clock), copies written in the background,
//! the Recover Documents dialog at launch, and quitting leaving no copies behind.

use std::sync::Arc;

use craft::ui::dialog::{RecoveryDialog, StackDialog};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

use crate::dialogs::missing_links::MissingLinksDialog; // PLAN: assumed type name (files-w12)
use crate::{Services, VectorcraftApp, background, dialogs, recovery};

/// An app keeping its copies in `store`, with a modified document.
fn app_with(store: &Arc<MemoryStore>, services: Services) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..services });
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    app
}

fn copies(store: &MemoryStore) -> usize {
    store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count()
}

/// An app launched over `store` with a window to show dialogs in.
fn launch(store: &Arc<MemoryStore>) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    app.adopt_context(&crate::testing::ui_context());
    app
}

/// One pass of the window's dialog layer, then the per-frame result pump.
fn frame(app: &mut VectorcraftApp) {
    let (Some(ctx), Some(host)) = (app.ui_ctx.clone(), app.dialogs()) else { panic!("an app with a window") };
    let mut out = ctx.run_ui(egui::RawInput::default(), |ui| host.with(|h| h.run(ui)));
    out.textures_delta.clear();
    dialogs::host::pump(app, &ctx);
}

/// Is a dialog of type `D` open?
fn is_open<D: StackDialog>(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| d.with(|h| h.get::<D>().is_some()))
}

/// Sets the dialog's `choice` field when given, answers its accepting button, and pumps the answer.
fn answer<D: StackDialog>(app: &mut VectorcraftApp, choice: Option<&str>) {
    let (Some(ctx), Some(host)) = (app.ui_ctx.clone(), app.dialogs()) else { panic!("an app with a window") };
    host.with(|h| {
        let id = h.get::<D>().map(|d| d.id()).expect("the dialog is open");
        if let Some(choice) = choice {
            h.set_json_field(&ctx, id, "choice", json!(choice)).unwrap();
        }
        assert!(h.confirm_by_id(&ctx, id));
    });
    dialogs::host::pump(app, &ctx);
}

/// Escape on the open dialog of type `D`, and the pump.
fn dismiss<D: StackDialog>(app: &mut VectorcraftApp) {
    let (Some(ctx), Some(host)) = (app.ui_ctx.clone(), app.dialogs()) else { panic!("an app with a window") };
    host.with(|h| {
        let id = h.get::<D>().map(|d| d.id()).expect("the dialog is open");
        assert!(h.cancel_by_id(&ctx, id));
    });
    dialogs::host::pump(app, &ctx);
}

/// Answers every copy the Recover Documents dialog asks about with `choice` (`None` is Recover).
fn answer_each(app: &mut VectorcraftApp, choice: Option<&str>) {
    loop {
        frame(app);
        if !is_open::<RecoveryDialog>(app) {
            break;
        }
        answer::<RecoveryDialog>(app, choice);
    }
}

#[test]
fn the_timer_writes_modified_documents_every_interval() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, Services::default());
    app.session.prefs.autosave_interval = 2;
    // The first tick starts the clock; nothing before the interval has passed.
    assert_eq!(recovery::tick(&mut app, 10.0), 0);
    assert_eq!(recovery::tick(&mut app, 129.0), 0);
    assert_eq!(copies(&store), 0);
    assert_eq!(recovery::tick(&mut app, 130.0), 1);
    assert_eq!(copies(&store), 1);
    assert_eq!(app.ui.status, "Saved recovery data for Untitled-1");
    // Unchanged: the next round writes nothing.
    assert_eq!(recovery::tick(&mut app, 250.0), 0);
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 300.0), 0, "the interval runs from the last round");
    assert_eq!(recovery::tick(&mut app, 370.0), 1);
    assert_eq!(copies(&store), 1, "the same copy, rewritten");
    // Turned off: no copies, and the clock starts again when turned back on.
    app.session.prefs.autosave_recovery = false;
    app.run("shape.ellipse", json!({"x": 150, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 1000.0), 0);
    app.session.prefs.autosave_recovery = true;
    assert_eq!(recovery::tick(&mut app, 1001.0), 0);
    assert_eq!(recovery::tick(&mut app, 1121.0), 1);
    // A clock that goes back restarts the interval instead of writing.
    app.run("shape.ellipse", json!({"x": 10, "y": 50, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 5.0), 0);
    assert_eq!(recovery::tick(&mut app, 125.0), 1);
}

#[test]
fn copies_are_written_in_the_background_and_go_on_save() {
    let store = Arc::new(MemoryStore::default());
    let services = Services {
        write: Some(Box::new(|_: &str, _: &[u8]| Ok(()))),
        write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))),
        ..Default::default()
    };
    let mut app = app_with(&store, services);
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    assert_eq!(app.background.jobs.len(), 1, "on the worker");
    assert!(app.ui.status.starts_with("Saving recovery data for Untitled-1"), "{}", app.ui.status);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1);
    assert!(app.session.doc().unwrap().recovery.is_some());
    // Saving (in the background too) removes it.
    app.run("file.save", json!({"path": "/docs/a.vectorcraft"})).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 0);
}

#[test]
fn launching_after_a_crash_offers_the_copies() {
    let store = Arc::new(MemoryStore::default());
    let mut crashed = app_with(&store, Services::default());
    crashed.run("file.recovery.save", json!({})).unwrap();
    drop(crashed);

    // Recover.
    let mut app = launch(&store);
    recovery::frame(&mut app, 0.0);
    assert_eq!(app.recovery.offered.len(), 1);
    assert_eq!(app.recovery.offered[0]["title"].as_str(), Some("Untitled-1"));
    frame(&mut app);
    assert!(is_open::<RecoveryDialog>(&app));
    answer::<RecoveryDialog>(&mut app, None);
    assert!(!is_open::<RecoveryDialog>(&app));
    let st = app.session.doc().unwrap();
    assert_eq!(st.title(), "Untitled-1 [Recovered]");
    assert!(st.is_dirty());
    assert_eq!(app.views.len(), 1);
    // Asked once per launch.
    recovery::frame(&mut app, 1.0);
    frame(&mut app);
    assert!(!is_open::<RecoveryDialog>(&app));
    // The copy is still there when the app crashes again; Discard deletes it, and nothing is offered next time.
    drop(app);
    let mut app = launch(&store);
    recovery::frame(&mut app, 0.0);
    answer_each(&mut app, Some("discard"));
    assert_eq!(copies(&store), 0);
    assert!(app.session.documents().is_empty());
    let mut next = launch(&store);
    recovery::frame(&mut next, 0.0);
    frame(&mut next);
    assert!(!is_open::<RecoveryDialog>(&next));
}

/// A 40×30 PNG of one color.
fn png(rgb: [u8; 3]) -> Vec<u8> {
    let mut out = vec![];
    let [r, g, b] = rgb;
    {
        let __dyn: image::DynamicImage = (image::RgbaImage::from_pixel(40, 30, image::Rgba([r, g, b, 255]))).into();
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
            .map(|__b| out.extend_from_slice(&__b))
    }
    .unwrap();
    out
}

/// The copies a crash left of `n` documents, each with an image linked to a file in `dir`. The
/// files are deleted and the images' bytes are gone from the store, so each copy restores with a
/// warning about its image and a missing linked file. → the store.
fn crashed_with_lost_images(dir: &std::path::Path, n: u8) -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    app.services.read = Some(Box::new(|p: &str| std::fs::read(p).map_err(|e| e.to_string())));
    for k in 0..n {
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        let p = dir.join(format!("{k}.png"));
        std::fs::write(&p, png([200, k * 100, 0])).unwrap();
        app.run("file.place", json!({"path": p.to_string_lossy()})).unwrap();
    }
    app.run("file.recovery.save", json!({})).unwrap();
    drop(app);
    for k in 0..n {
        std::fs::remove_file(dir.join(format!("{k}.png"))).unwrap();
    }
    for name in store.list().unwrap().into_iter().filter(|n| n.ends_with(".blob")) {
        store.remove(&name).unwrap();
    }
    store
}

/// The app launched after the crash, asking about every copy → the app and the titles the restored
/// documents get, in the dialog's order.
fn launched(store: &Arc<MemoryStore>) -> (VectorcraftApp, Vec<String>) {
    let mut app = launch(store);
    recovery::frame(&mut app, 0.0);
    assert!(!app.recovery.offered.is_empty(), "the copies are offered");
    let titles = app.recovery.offered.iter().map(|c| format!("{} [Recovered]", c["title"].as_str().unwrap())).collect();
    (app, titles)
}

/// Is `note` the warning about a restored document's image that couldn't be read?
fn lost_image(note: &str) -> bool {
    note.starts_with("the image “") && note.contains("” of the recovered document couldn't be read")
}

/// Restore keeps the warnings each restored document opened with: the status bar names the first
/// after the count, and its hover lists them all, each named with its document. The questions
/// about the missing linked files come one document at a time, with that document current.
#[test]
fn restore_keeps_each_documents_notes_and_asks_about_its_links_in_turn() {
    let dir = scratch("restore-notes");
    let store = crashed_with_lost_images(&dir, 2);
    let (mut app, titles) = launched(&store);
    answer_each(&mut app, None);
    let (status, notes) = app.ui.status_notes.clone().expect("the notes are kept");
    assert_eq!(status, app.ui.status);
    assert_eq!(notes.len(), 2, "{notes:?}");
    for (note, title) in notes.iter().zip(&titles) {
        let lost = note.strip_prefix(&format!("{title}: ")).unwrap_or_default();
        assert!(lost_image(lost), "{note}");
    }
    assert_eq!(status, format!("Restored 2 recovered documents: save them to keep them. Opened with 2 notes: {}", notes[0]));
    // The first document's missing file is asked about first, and the second's waits.
    for title in &titles {
        frame(&mut app);
        assert!(is_open::<MissingLinksDialog>(&app), "the missing file's question");
        assert_eq!(&app.session.doc().unwrap().title(), title);
        answer::<MissingLinksDialog>(&mut app, Some("ignore"));
    }
    frame(&mut app);
    assert!(!is_open::<MissingLinksDialog>(&app));
    assert_eq!(app.ui.status, status, "answering the questions keeps the line");
    let _ = std::fs::remove_dir_all(&dir);
}

/// With one document restored, its notes are not named with its title.
#[test]
fn restoring_one_document_shows_its_notes_after_the_count() {
    let dir = scratch("restore-one");
    let store = crashed_with_lost_images(&dir, 1);
    let (mut app, _) = launched(&store);
    answer_each(&mut app, None);
    let (status, notes) = app.ui.status_notes.clone().expect("the notes are kept");
    assert!(notes.len() == 1 && lost_image(&notes[0]), "{notes:?}");
    assert_eq!(status, format!("{}. Opened with 1 note: {}", recovery::recovered_status(false, 1), notes[0]));
    assert_eq!(app.ui.status, status);
    let _ = std::fs::remove_dir_all(&dir);
}

/// While a panel shows in its icon column's flyout, the launch offers the copies a crash left, and the restored
/// document's question about its missing linked file follows. Neither waits for the flyout to close.
#[test]
fn the_recovery_questions_ask_while_a_panel_shows_in_its_flyout() {
    let dir = scratch("restore-flyout");
    let store = crashed_with_lost_images(&dir, 1);
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    app.run("file.new", json!({"width": 100, "height": 80})).unwrap();
    // The launch looks for copies only once the flyout shows.
    recovery::set_checked(&mut app, true);
    let (mut app, mut frame) = crate::opening::tests::panel_in_flyout(app);
    recovery::set_checked(&mut app, false);
    frame(&mut app);
    frame(&mut app);
    assert!(is_open::<RecoveryDialog>(&app), "the copy is offered");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    answer::<RecoveryDialog>(&mut app, None);
    frame(&mut app);
    frame(&mut app);
    assert!(is_open::<MissingLinksDialog>(&app), "the missing file's question");
    assert_eq!(app.session.doc().unwrap().title(), "Untitled-1 [Recovered]");
    assert_eq!(app.ui.open_panel.as_deref(), Some("imageTrace"), "the flyout stays open");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A copy that can't be restored after another was: the status bar shows the error, and its hover
/// still lists the count and the notes of the document that was restored.
#[test]
fn a_failed_restore_keeps_the_notes_of_the_documents_restored_before_it() {
    let dir = scratch("restore-partial");
    let store = crashed_with_lost_images(&dir, 2);
    let (mut app, _) = launched(&store);
    let second = app.recovery.offered[1]["file"].as_str().unwrap().to_string();
    store.write(&format!("{second}.vectorcraft"), b"not a document").unwrap();
    answer_each(&mut app, None);
    assert_eq!(app.session.documents().len(), 1);
    let e = app.ui.status.clone();
    let (status, notes) = app.ui.status_notes.clone().expect("the notes are kept");
    assert_eq!(status, e);
    assert_eq!(notes.len(), 2, "{notes:?}");
    assert_eq!(notes[0], recovery::recovered_status(false, 1));
    assert!(lost_image(&notes[1]), "{}", notes[1]);
    frame(&mut app);
    assert!(is_open::<MissingLinksDialog>(&app), "its missing file is asked about");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn discard_at_launch_deletes_the_copies_and_cancel_keeps_them() {
    let store = Arc::new(MemoryStore::default());
    let mut crashed = app_with(&store, Services::default());
    crashed.run("file.recovery.save", json!({})).unwrap();
    drop(crashed);
    // Escape: the copy stays, and nothing more is asked this launch; asked again next launch.
    let mut app = launch(&store);
    assert!(recovery::offer(&mut app));
    frame(&mut app);
    dismiss::<RecoveryDialog>(&mut app);
    assert_eq!(copies(&store), 1);
    assert!(app.recovery.offered.is_empty());
    frame(&mut app);
    assert!(!is_open::<RecoveryDialog>(&app));
    // Discard (as agents do: set the choice, confirm).
    let mut app = launch(&store);
    assert!(recovery::offer(&mut app));
    answer_each(&mut app, Some("discard"));
    assert_eq!(copies(&store), 0);
    assert!(app.session.documents().is_empty());
}

const CONTROL_RECOVERY: &str = "key null and one field, `choice`: `recover` (the default) or `discard`";

/// The Data Recovery question as docs/control-protocol.md describes it, answered with requests sent as an agent
/// sends them: listed with key null and the one field `choice`; confirm restores the copy, and `discard` then
/// confirm deletes it.
#[test]
fn the_documented_recovery_answers_restore_or_delete_the_copy() {
    crate::testing::assert_documented("docs/control-protocol.md", include_str!("../../../../docs/control-protocol.md"), &[CONTROL_RECOVERY]);
    for (requests, restored) in [
        (vec![("ui.dialog.confirm", json!({}))], true),
        (vec![("ui.dialog.set", json!({"field": "choice", "value": "discard"})), ("ui.dialog.confirm", json!({}))], false),
    ] {
        let store = Arc::new(MemoryStore::default());
        let mut crashed = app_with(&store, Services::default());
        crashed.run("file.recovery.save", json!({})).unwrap();
        drop(crashed);
        let mut app = launch(&store);
        assert!(recovery::offer(&mut app));
        frame(&mut app);
        let ctx = app.ui_ctx.clone().expect("an app with a window");
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().and_then(|d| d.last().cloned()).expect("the question is listed");
        assert_eq!((listed["key"].clone(), listed["fields"].clone()), (json!(null), json!({"choice": "recover"})), "{listed}");
        for (method, params) in requests {
            let r = crate::testing::control_reply(&mut app, method, params.clone());
            assert_eq!(r["ok"], true, "{method} {params} is refused: {r}");
        }
        assert!(!is_open::<RecoveryDialog>(&app));
        assert_eq!((app.session.documents().len(), copies(&store)), if restored { (1, 1) } else { (0, 0) }, "restored: {restored}");
    }
}

#[test]
fn quitting_with_nothing_unsaved_leaves_no_copies() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, Services::default());
    app.run("file.recovery.save", json!({})).unwrap();
    assert_eq!(copies(&store), 1);
    // Undone back to the saved state, then quit: the copy goes.
    app.run("edit.undo", json!({})).unwrap();
    app.run("app.quit", json!({})).unwrap();
    assert_eq!(app.ui.status, "quit");
    assert_eq!(copies(&store), 0);
}

#[test]
fn a_second_app_never_asks_about_a_running_apps_copies() {
    let store = Arc::new(MemoryStore::default());
    let mut a = app_with(&store, Services::default());
    a.run("file.recovery.save", json!({})).unwrap();
    // B launches while A runs: no Recover Documents dialog, A's copy untouched.
    let mut b = launch(&store);
    recovery::frame(&mut b, 0.0);
    frame(&mut b);
    assert!(!b.any_dialog_open());
    assert_eq!(copies(&store), 1);
    // A crashes: the next launch asks.
    drop(a);
    let mut c = launch(&store);
    recovery::frame(&mut c, 0.0);
    frame(&mut c);
    assert!(is_open::<RecoveryDialog>(&c));
}

#[test]
fn the_timer_asks_for_frames_while_idle() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut app = app_with(&store, Services::default());
    app.session.prefs.autosave_interval = 2;
    // The interval and the heartbeat each want a frame on time, even with no input.
    let wait = recovery::frame(&mut app, 0.0).unwrap();
    assert!((1.0..=60.0).contains(&wait), "{wait}");
    app.session.prefs.autosave_recovery = false;
    assert!(recovery::frame(&mut app, 1.0).is_none());
}

/// The end of a failed recovery round's status line: how to use another folder.
const TO_DO: &str = "; to use another folder, set Preferences → File Handling → Data Recovery → Folder (recoveryFolder)";

/// An app keeping its copies in `folder` (the folder the app sets) or the one the preference
/// names, with a modified document, a recovery round every 2 minutes and the clock started.
fn app_in_folder(folder: &str, services: Services) -> VectorcraftApp {
    let mut app = VectorcraftApp::new(Session::new(), services);
    app.session.recovery.set_default_folder(Some(folder.to_string()));
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    app.session.prefs.autosave_interval = 2;
    recovery::tick(&mut app, 0.0);
    app
}

/// A fresh empty folder for test `name`.
fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("vc-ui-recovery-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A recovery round that can't start names the recovery folder in use, whether the preference or
/// the app set it, the error, and what to do.
#[test]
fn a_round_that_fails_names_the_folder_in_use_and_what_to_do() {
    let dir = scratch("round");
    let file = dir.join("not-a-folder");
    std::fs::write(&file, b"").unwrap();
    let shown = file.to_string_lossy().into_owned();
    let mut app = app_in_folder(&shown, Services::default());
    assert_eq!(recovery::tick(&mut app, 120.0), 0);
    let start = format!("Couldn't save recovery data: {shown} is not a folder: ");
    let end = format!(". Copies go to {shown}, the default recovery folder{TO_DO}");
    assert!(app.ui.status.starts_with(&start) && app.ui.status.ends_with(&end), "{}", app.ui.status);
    // A preference of spaces is no preference.
    app.session.prefs.recovery_folder = "  ".into();
    assert_eq!(recovery::tick(&mut app, 240.0), 0);
    assert!(app.ui.status.starts_with(&start) && app.ui.status.ends_with(&end), "{}", app.ui.status);
    app.session.prefs.recovery_folder = format!(" {shown} ");
    assert_eq!(recovery::tick(&mut app, 360.0), 0);
    let end = format!(". Copies go to {shown}, the folder set in Preferences{TO_DO}");
    assert!(app.ui.status.starts_with(&start) && app.ui.status.ends_with(&end), "{}", app.ui.status);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Hold the serial worker while the next copy is planned, then temporarily hide the marker.
/// The write itself must fail, not the planning step. Restore the marker and check that the
/// previous good draft and its details survived the failure.
fn fail_next_copy(app: &mut VectorcraftApp, folder: &std::path::Path, during: impl FnOnce(&mut VectorcraftApp)) {
    let name = app.session.doc().unwrap().recovery.as_ref().unwrap().file.clone();
    let copy = folder.join(format!("{name}.vectorcraft"));
    let details = folder.join(format!("{name}.json"));
    let before = (std::fs::read(&copy).unwrap(), std::fs::read(&details).unwrap());
    let marker = copy.parent().unwrap().join(".vectorcraft-recovery-area");
    let parked = marker.with_extension("parked");
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    super::background::threaded(app);
    let (release, wait) = std::sync::mpsc::channel();
    let queued = background::run(app, true, String::new(), None, move |_| wait.recv().map_err(|e| e.to_string()), |_, r| r).unwrap();
    assert_eq!(queued["background"], true);
    assert_eq!(recovery::tick(app, 240.0), 1);
    std::fs::rename(&marker, &parked).unwrap();
    during(app);
    release.send(json!(null)).unwrap();
    background::wait_all(app);
    std::fs::rename(&parked, &marker).unwrap();
    assert_eq!((std::fs::read(copy).unwrap(), std::fs::read(details).unwrap()), before);
    assert_eq!(app.session.doc().unwrap().recovery.as_ref().unwrap().file, name);
}

/// A collision known before planning no longer causes a worker failure. The worker must save
/// to a different name, preserve the obstructing folder and leave the edited draft restorable.
#[test]
fn a_preexisting_folder_collision_preserves_its_contents_and_saves_the_edited_draft() {
    let dir = scratch("preexisting");
    let folder = dir.join("recovery");
    let shown = folder.to_string_lossy().into_owned();
    let mut app = app_in_folder(&shown, on_the_worker());
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    background::wait_all(&mut app);
    let name = app.session.doc().unwrap().recovery.as_ref().unwrap().file.clone();
    let copy = folder.join(format!("{name}.vectorcraft"));
    std::fs::remove_file(&copy).unwrap();
    std::fs::create_dir(&copy).unwrap();
    std::fs::write(copy.join("in-the-way"), b"keep me").unwrap();
    app.run("shape.ellipse", json!({"x": 100, "y": 10, "width": 20, "height": 20})).unwrap();
    assert_eq!(recovery::tick(&mut app, 240.0), 1);
    background::wait_all(&mut app);
    let next = app.session.doc().unwrap();
    let fresh = next.recovery.as_ref().unwrap().file.clone();
    assert_ne!(name, fresh);
    assert!(folder.join(format!("{fresh}.vectorcraft")).is_file());
    let count = next.doc.node_count();
    assert_eq!(app.ui.status, "Saved recovery data for Untitled-1");
    drop(app);
    let mut launch = Session::new();
    launch.recovery.set_default_folder(Some(shown));
    let r = launch.execute("file.recovery.restore", &json!({"file":fresh})).unwrap();
    assert_eq!(r["restored"].as_array().unwrap().len(), 1);
    assert_eq!(launch.doc().unwrap().doc.node_count(), count);
    assert!(copy.is_dir());
    assert_eq!(std::fs::read(copy.join("in-the-way")).unwrap(), b"keep me");
    drop(launch);
    std::fs::remove_dir_all(dir).unwrap();
}

/// A copy that fails on the background worker is reported the same way, not as the job's own
/// "Saving recovery data for … failed" line.
#[test]
fn a_copy_that_fails_in_the_background_names_the_folder_and_what_to_do() {
    let dir = scratch("copy");
    let folder = dir.join("recovery");
    let shown = folder.to_string_lossy().into_owned();
    let services = Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    let mut app = app_in_folder(&shown, services);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    assert_eq!(app.background.jobs.len(), 1, "on the worker");
    background::wait_all(&mut app);
    assert_eq!(app.ui.status, "Saved recovery data for Untitled-1");
    fail_next_copy(&mut app, &folder, |app| {
        // A folder chosen while the copy runs isn't the one that failed.
        app.session.prefs.recovery_folder = dir.join("chosen-later").to_string_lossy().into_owned();
    });
    let end = format!(". Copies go to {shown}, the default recovery folder{TO_DO}");
    assert!(app.ui.status.starts_with("Couldn't save recovery data for Untitled-1: ") && app.ui.status.ends_with(&end), "{}", app.ui.status);
    // Kept for replies to automation clients, which hide it outside their read roots.
    assert_eq!(app.recovery.named, std::slice::from_ref(&shown));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// A store the host installed whose document copies can't be written (other entries, such as
/// locks, can).
struct Refusing(MemoryStore);

impl RecoveryStore for Refusing {
    fn list(&self) -> Result<Vec<String>, String> {
        self.0.list()
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.0.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if name.ends_with(".vectorcraft") { Err("the store is full".into()) } else { self.0.write(name, bytes) }
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.0.remove(name)
    }
    fn location(&self) -> String {
        self.0.location()
    }
    fn lock(&self, area: &str) -> Result<vectorcraft_engine::cmd::recovery::Lock, String> {
        self.0.lock(area)
    }
    fn now(&self) -> Option<i64> {
        self.0.now()
    }
}

/// With a store the host installed there is no folder to name: a copy that fails shows the job's
/// own line with the document's title, both on the worker and when it is written right away.
#[test]
fn a_copy_that_fails_in_a_host_store_names_the_document() {
    let worker = Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
    for services in [worker, Services::default()] {
        let store: Arc<dyn RecoveryStore> = Arc::new(Refusing(MemoryStore::default()));
        let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..services });
        app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
        app.session.prefs.autosave_interval = 2;
        recovery::tick(&mut app, 0.0);
        assert_eq!(recovery::tick(&mut app, 120.0), 1);
        background::wait_all(&mut app);
        assert_eq!(app.ui.status, "Saving recovery data for Untitled-1 failed: the store is full");
    }
}

/// Services that write recovery copies on the background worker.
fn on_the_worker() -> Services {
    Services { write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() }
}

/// A copy that finishes after a newer message (a restore's, with its notes) was shown is still
/// written, and the newer message and its notes stay in the status bar.
#[test]
fn a_copy_that_finishes_later_keeps_a_newer_status_and_its_notes() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, on_the_worker());
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    assert_eq!(app.background.jobs.len(), 1, "on the worker");
    let newer = "Restored 2 documents with 2 notes: one".to_string();
    crate::io::show_with_notes(&mut app, newer.clone(), vec!["one".into(), "two".into()]);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1);
    assert!(app.session.doc().unwrap().recovery.is_some());
    assert_eq!(app.ui.status, newer);
    assert_eq!(app.ui.status_notes, Some((newer, vec!["one".into(), "two".into()])));
}

/// Of two copies started in one round, the first one to finish leaves the second one's
/// "Saving…" line, and the second one reports.
#[test]
fn a_copy_that_finishes_leaves_the_line_of_a_copy_started_after_it() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, on_the_worker());
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 2);
    let second = app.ui.status.clone();
    let Some(title) = second.strip_prefix("Saving recovery data for ").and_then(|s| s.strip_suffix('…')) else {
        panic!("{second}");
    };
    let title = title.to_string();
    background::wait_until(&mut app, |app| app.background.jobs.len() == 1);
    assert_eq!(app.ui.status, second);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 2);
    assert_eq!(app.ui.status, format!("Saved recovery data for {title}"));
}

/// A copy that fails after a newer message was shown leaves that message in the status bar, in a
/// store the host installed and in a recovery folder; the folder is still recorded.
#[test]
fn a_copy_that_fails_later_keeps_a_newer_status() {
    let store: Arc<dyn RecoveryStore> = Arc::new(Refusing(MemoryStore::default()));
    let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..on_the_worker() });
    app.run("file.new", json!({"width": 200, "height": 100})).unwrap();
    app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 20})).unwrap();
    app.session.prefs.autosave_interval = 2;
    recovery::tick(&mut app, 0.0);
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    app.status("Newer");
    background::wait_all(&mut app);
    assert_eq!(app.ui.status, "Newer");

    let dir = scratch("later");
    let folder = dir.join("recovery");
    let shown = folder.to_string_lossy().into_owned();
    let mut app = app_in_folder(&shown, on_the_worker());
    assert_eq!(recovery::tick(&mut app, 120.0), 1);
    background::wait_all(&mut app);
    fail_next_copy(&mut app, &folder, |app| app.status("Newer"));
    assert_eq!(app.ui.status, "Newer");
    assert_eq!(app.recovery.named, std::slice::from_ref(&shown));
    drop(app);
    let _ = std::fs::remove_dir_all(&dir);
}

/// Issue #367: a tab whose timers were paused (in the background) long enough for another tab to
/// take it for gone and discard its copy writes the copy again on its first heartbeat after it
/// resumes, even with the timer off (the copy was written by hand).
#[test]
fn a_resumed_tab_writes_again_the_copies_another_tab_discarded() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut a = app_with(&store, Services::default());
    a.session.prefs.autosave_recovery = false;
    a.run("file.recovery.save", json!({})).unwrap();
    recovery::frame(&mut a, 0.0);
    store.set_now(1_000_000 + 400);
    let mut b = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    b.run("file.recovery.discard", json!({})).unwrap();
    assert_eq!(copies(&store), 0);
    store.set_now(1_000_000 + 410);
    recovery::frame(&mut a, 30.0);
    assert_eq!(copies(&store), 0, "the store is looked at with the heartbeat, not every frame");
    recovery::frame(&mut a, 410.0);
    assert_eq!(copies(&store), 1);
    assert_eq!(a.ui.status, "Saved recovery data for Untitled-1");
}

/// A heartbeat that finds a copy gone while none can be made (a plug-in run holds the documents)
/// has it written once one can.
#[test]
fn a_copy_found_gone_while_copies_wait_is_written_again_afterward() {
    use vectorcraft_plugins::wat as tpl;
    const FILTER: &str = "test.ui.recovery.filter";
    let store = Arc::new(MemoryStore::without_locks());
    let mut app = app_with(&store, Services::default());
    app.session.allow_plugin_grants_from_requests();
    let grant = json!(["doc.read", "doc.write", "commands"]);
    let manifest = format!(r#"{{"id":"{FILTER}","name":"Test","kind":"filter","api":2,"permissions":{grant},"commandAllowlist":["select.all"]}}"#);
    let wasm = wat::parse_str(tpl::returning(&manifest, r#"{"objects":[]}"#)).unwrap();
    app.run("plugin.install", json!({"dataBase64": vectorcraft_format::base64_encode(&wasm), "grant": grant})).unwrap();
    app.session.prefs.autosave_recovery = false;
    app.run("file.recovery.save", json!({})).unwrap();
    recovery::frame(&mut app, 0.0);
    store.set_now(1_000_000 + 400);
    let mut other = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    other.run("file.recovery.discard", json!({})).unwrap();
    store.set_now(1_000_000 + 410);
    vectorcraft_engine::cmd::plugin::FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": FILTER})).unwrap();
    recovery::frame(&mut app, 410.0);
    assert_eq!(copies(&store), 0, "the run holds the documents");
    app.session.end_plugin_calls();
    recovery::frame(&mut app, 411.0);
    assert_eq!(copies(&store), 1);
    vectorcraft_plugins::registry::remove(FILTER);
}

/// A copy found gone while its document is still being written is written again once that ends, not
/// left to the next round.
#[test]
fn a_copy_found_gone_while_its_document_is_written_is_written_again_afterward() {
    let store = Arc::new(MemoryStore::without_locks());
    let mut app = app_with(&store, on_the_worker());
    app.session.prefs.autosave_recovery = false;
    app.run("file.recovery.save", json!({})).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1);
    recovery::frame(&mut app, 0.0);
    store.set_now(1_000_000 + 400);
    let mut other = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store.clone()), ..Default::default() });
    other.run("file.recovery.discard", json!({})).unwrap();
    store.set_now(1_000_000 + 410);
    let uid = app.session.active().unwrap().uid;
    let (release, wait) = std::sync::mpsc::channel();
    let work = move |_: background::Writer| wait.recv().map_err(|e| e.to_string());
    background::run(&mut app, true, String::new(), Some(uid), work, |_, r| r).unwrap();
    recovery::frame(&mut app, 410.0);
    assert_eq!(app.background.jobs.len(), 1, "the document is still being written");
    release.send(json!(null)).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 0);
    recovery::frame(&mut app, 411.0);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1, "the copy found gone is written once the document can be");
}

/// A document left out of a round for its fonts that is being written when the next round is due is
/// copied once that ends, not left to the round after.
#[test]
fn a_document_left_out_of_a_round_and_written_during_the_next_is_copied_afterward() {
    let store = Arc::new(MemoryStore::default());
    let mut app = app_with(&store, on_the_worker());
    app.session.prefs.autosave_interval = 2;
    recovery::frame(&mut app, 0.0);
    let uid = app.session.active().unwrap().uid;
    app.recovery.left_out = vec![uid];
    let (release, wait) = std::sync::mpsc::channel();
    let work = move |_: background::Writer| wait.recv().map_err(|e| e.to_string());
    background::run(&mut app, true, String::new(), Some(uid), work, |_, r| r).unwrap();
    recovery::frame(&mut app, 120.0);
    assert_eq!(app.background.jobs.len(), 1, "the document is still being written");
    assert_eq!(app.recovery.left_out, [uid]);
    release.send(json!(null)).unwrap();
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 0);
    recovery::frame(&mut app, 121.0);
    background::wait_all(&mut app);
    assert_eq!(copies(&store), 1, "copied before the next round");
    assert!(app.recovery.left_out.is_empty());
}

/// Exercise the real startup caller and the dialog host, with timed saves off. A copy-only
/// draft is not a destructive choice, including for automation and in a mixed recovery queue.
#[test]
fn a_copy_only_recovery_prompt_can_skip_or_open_without_discard() {
    use crate::recovery::CopyPrompt;
    for choice in ["cancel", "alternate", "proceed"] {
        let root = scratch("mixed-recovery");
        let crash = || {
            let mut app = app_in_folder(&root.to_string_lossy(), Services::default());
            app.run("file.recovery.save", json!({})).unwrap();
            root.join(app.session.recovery.own_area().unwrap())
        };
        let legacy = crash();
        std::fs::remove_file(legacy.join(".vectorcraft-recovery-area")).unwrap();
        // Make its order deterministic even if the second save crosses a clock boundary.
        let first = root.join("100-1");
        std::fs::rename(legacy, &first).unwrap();
        let source = first.join("Untitled-1-1.vectorcraft");
        let bytes = std::fs::read(&source).unwrap();
        let owned = crash().join("Untitled-1-1.vectorcraft");
        let mut app = VectorcraftApp::new(Session::new(), Services::default());
        app.session.recovery.set_default_folder(Some(root.to_string_lossy().into_owned()));
        app.session.prefs.autosave_recovery = false;
        app.adopt_context(&crate::testing::ui_context());
        recovery::frame(&mut app, 0.0);
        frame(&mut app);
        assert_eq!(app.recovery.offered.len(), 2);
        assert!(is_open::<CopyPrompt>(&app));
        assert!(!is_open::<RecoveryDialog>(&app));
        let ctx = app.ui_ctx.clone().unwrap();
        let listed = crate::control::inspect(&app, &ctx)["dialogs"].as_array().unwrap().last().unwrap().clone();
        assert_eq!(listed["key"], "recoveryCopy");
        assert_eq!(listed["fields"], json!({"choice":"proceed"}));
        let set =
            |app: &mut VectorcraftApp, value: &str| crate::testing::control_reply(app, "ui.dialog.set", json!({"field":"choice","value":value}));
        assert_eq!(set(&mut app, "discard")["ok"], false);
        if choice == "cancel" {
            dismiss::<CopyPrompt>(&mut app);
            assert!(app.recovery.offered.is_empty());
            assert!(owned.exists());
        } else {
            assert_eq!(set(&mut app, choice)["ok"], true);
            assert_eq!(crate::testing::control_reply(&mut app, "ui.dialog.confirm", json!({}))["ok"], true);
            frame(&mut app);
            assert!(is_open::<RecoveryDialog>(&app));
            assert!(!is_open::<CopyPrompt>(&app));
            answer::<RecoveryDialog>(&mut app, Some("discard"));
            assert!(!owned.exists());
        }
        assert_eq!(app.session.documents().len(), usize::from(choice == "proceed"));
        if choice == "proceed" {
            let doc = app.session.doc().unwrap();
            assert!(doc.is_dirty() && doc.path.is_none());
        }
        assert_eq!(std::fs::read(source).unwrap(), bytes);
        drop(app);
        std::fs::remove_dir_all(root).unwrap();
    }
}

/// A store with an area that can't be listed, where document copies can't be written while `full`.
struct Unlistable {
    inner: Arc<MemoryStore>,
    full: bool,
}

impl RecoveryStore for Unlistable {
    fn list(&self) -> Result<Vec<String>, String> {
        self.inner.list()
    }
    fn areas(&self) -> Result<Vec<String>, String> {
        let mut areas = self.inner.areas()?;
        areas.push("unreadable".into());
        Ok(areas)
    }
    fn list_area(&self, area: &str) -> Result<Vec<String>, String> {
        if area == "unreadable" { Err("the area is unreadable".into()) } else { self.inner.list_area(area) }
    }
    fn read(&self, name: &str) -> Result<Vec<u8>, String> {
        self.inner.read(name)
    }
    fn write(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        if self.full && name.ends_with(".vectorcraft") { Err("the store is full".into()) } else { self.inner.write(name, bytes) }
    }
    fn remove(&self, name: &str) -> Result<(), String> {
        self.inner.remove(name)
    }
    fn location(&self) -> String {
        self.inner.location()
    }
    fn lock(&self, area: &str) -> Result<vectorcraft_engine::cmd::recovery::Lock, String> {
        self.inner.lock(area)
    }
    fn now(&self) -> Option<i64> {
        self.inner.now()
    }
}

/// The warning that some recovery data couldn't be checked stays in the status line's notes after a
/// discard, which opens nothing, and after a restore that fails.
#[test]
fn a_discard_and_a_failed_restore_keep_the_startup_warning() {
    const WARNING: &str = "Some recovery data could not be checked. Check access to the Data Recovery folder.";
    for (choice, full) in [("discard", false), ("recover", true)] {
        let inner = Arc::new(MemoryStore::default());
        let mut crashed = app_with(&inner, Services::default());
        crashed.run("file.recovery.save", json!({})).unwrap();
        drop(crashed);
        let store: Arc<dyn RecoveryStore> = Arc::new(Unlistable { inner: inner.clone(), full });
        let mut app = VectorcraftApp::new(Session::new(), Services { recovery_store: Some(store), ..Default::default() });
        app.adopt_context(&crate::testing::ui_context());
        assert!(recovery::offer(&mut app));
        frame(&mut app);
        answer::<RecoveryDialog>(&mut app, Some(choice));
        assert!(app.session.documents().is_empty());
        let status = app.ui.status.clone();
        let (shown, notes) = app.ui.status_notes.clone().expect("the warning is kept");
        assert_eq!(shown, status);
        if choice == "discard" {
            assert_eq!(status, format!("Discarded 1 recovered document: {WARNING}"));
            assert_eq!(notes, [WARNING]);
            assert_eq!(copies(&inner), 0);
        } else {
            assert!(status.contains("the store is full"), "{status}");
            assert_eq!(notes, [status.as_str(), WARNING]);
            assert_eq!(copies(&inner), 1);
        }
    }
}

/// Even an error cleaning up a sibling must not silence the one startup offer. A committed
/// destination still opens if the source cannot be unlinked, with the warning in the UI.
#[cfg(unix)]
#[test]
fn startup_recovery_shows_a_cleanup_warning_without_losing_the_document() {
    use std::os::unix::fs::PermissionsExt as _;
    use vectorcraft_engine::cmd::recovery::FolderStore;
    let root = scratch("cleanup-warning");
    let mut crashed = app_in_folder(&root.to_string_lossy(), Services::default());
    crashed.run("file.recovery.save", json!({})).unwrap();
    let source = root.join(crashed.session.recovery.own_area().unwrap());
    drop(crashed);
    let store = FolderStore::new(&root);
    drop(store.lock("100-1").unwrap());
    store.write("100-1/old-1.json", b"{}").unwrap();
    let stale = root.join("100-1");
    let mode = |dir: &std::path::Path, m| std::fs::set_permissions(dir, std::fs::Permissions::from_mode(m)).unwrap();
    mode(&stale, 0o500);
    mode(&source, 0o500);
    if std::fs::write(stale.join("writable"), b"").is_ok() {
        // Root is not subject to these permissions.
        mode(&stale, 0o700);
        mode(&source, 0o700);
        std::fs::remove_dir_all(root).unwrap();
        return;
    }
    let mut app = VectorcraftApp::new(Session::new(), Services::default());
    app.session.recovery.set_default_folder(Some(root.to_string_lossy().into_owned()));
    app.adopt_context(&crate::testing::ui_context());
    recovery::frame(&mut app, 0.0);
    frame(&mut app);
    assert!(app.ui.status.contains("clean up"), "{}", app.ui.status);
    answer::<RecoveryDialog>(&mut app, None);
    mode(&stale, 0o700);
    mode(&source, 0o700);
    assert!(source.join("Untitled-1-1.vectorcraft").exists());
    assert!(stale.join("old-1.json").exists());
    assert_eq!(app.session.documents().len(), 1);
    assert_eq!(app.views.len(), 1);
    assert!(app.ui.status.contains("Restored") && app.ui.status.contains("clean up"), "{}", app.ui.status);
    drop(app);
    std::fs::remove_dir_all(root).unwrap();
}
