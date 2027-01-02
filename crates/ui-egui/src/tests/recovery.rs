//! Data Recovery in the app: the timer (driven by a fake clock), copies written in the background,
//! the Recover Documents dialog at launch, and quitting leaving no copies behind.

use std::sync::Arc;

use craft::ui::dialog::{RecoveryDialog, StackDialog};
use serde_json::json;
use vectorcraft_engine::Session;
use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};

use crate::dialogs::missing_links::MissingLinksDialog; // PLAN: assumed type name (files-w12)
use crate::{Services, VectorcraftApp, background, dialogs, recovery};

include!("../tests/support/tests/recovery.rs");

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

/// A save whose folder does not answer keeps the recovery copy of the document. The details of that copy name the
/// version that the save wrote, also when the file was streamed.
#[cfg(unix)]
#[test]
fn a_copy_kept_for_a_streamed_save_names_the_saved_version() {
    use vectorcraft_engine::cmd::fileio;

    let typed = Services { save_stream: Some(Arc::new(fileio::write_save_file_with)), ..Services::default() };
    let untyped = Services {
        stream_shared: Some(Arc::new(|path: &str, fill: &mut dyn FnMut(&mut dyn std::io::Write) -> std::io::Result<()>| {
            fileio::write_file_with(path, fill).map_err(|e| e.to_string())
        })),
        ..Services::default()
    };
    for (writer, services) in [("typed", typed), ("untyped", untyped)] {
        let files = vectorcraft_testkit::TempDir::new("copy-kept-for-a-save");
        let path = files.join("doc.vectorcraft");
        let store = Arc::new(MemoryStore::default());
        let mut app = app_with(&store, services);
        app.adopt_context(&crate::testing::ui_context());
        app.run("file.recovery.save", json!({})).unwrap();
        let _folder = vectorcraft_format::HeldFolder::new(&files).unwrap();
        app.run("file.saveAs", json!({"path": path})).unwrap();
        background::wait_all(&mut app);
        assert!(!app.session.doc().unwrap().has_unsaved_work(), "{writer}: {}", app.ui.status);
        drop(app);
        let entries = store.list().unwrap();
        let details = entries.iter().find(|name| name.ends_with(".json")).expect("the copy was kept");
        let details: serde_json::Value = serde_json::from_slice(&store.read(details).unwrap()).unwrap();
        let saved = std::fs::read(&path).unwrap();
        let version = json!([{"path": path, "size": saved.len(), "sha256": crate::session_fonts::digest(&saved)}]);
        assert_eq!(details["saved_files"], version, "{writer}");
    }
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

/// The question about the next restored document's missing file waits while a plug-in run holds the documents, and the
/// document that the run works on stays the current one.
#[test]
fn the_next_documents_link_question_waits_while_a_plugin_run_holds_the_documents() {
    use vectorcraft_engine::cmd::plugin::FilterRun;

    let dir = scratch("restore-held");
    let store = crashed_with_lost_images(&dir, 2);
    let (mut app, titles) = launched(&store);
    let id = "test.ui.recovery.held";
    app.session.allow_plugin_grants_from_requests();
    super::plugin_runs::install_calling(&mut app, id, "select.all", "{}", r#"{"objects":[]}"#);
    answer_each(&mut app, None);
    frame(&mut app);
    assert!(is_open::<MissingLinksDialog>(&app), "the first document's question");
    FilterRun::begin_calls(&mut app.session, "plugin.run", &json!({"id": id})).unwrap();
    answer::<MissingLinksDialog>(&mut app, Some("ignore"));
    frame(&mut app);
    assert!(!is_open::<MissingLinksDialog>(&app), "the second document's question waits");
    assert_eq!(app.session.doc().unwrap().title(), titles[0]);

    app.session.end_plugin_calls();
    frame(&mut app);
    assert!(is_open::<MissingLinksDialog>(&app), "the second document's question");
    assert_eq!(app.session.doc().unwrap().title(), titles[1]);
    app.run("plugin.remove", json!({"id": id})).unwrap();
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
