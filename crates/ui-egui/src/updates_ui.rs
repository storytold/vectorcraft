//! Software updates: the check at startup, the startup prompt and the check-result dialog, both
//! on the dialog host.

use serde_json::Value;

use crate::VectorcraftApp;

#[cfg(not(target_arch = "wasm32"))]
use craft::ui::dialog::DialogHost;
use craft::ui::dialog::{Alert, HostedAlert};
#[cfg(not(target_arch = "wasm32"))]
use craft::update::stack_dialogs::{CheckChoice, UpdateCheckDialog, UpdatePromptDialog};
#[cfg(not(target_arch = "wasm32"))]
use craft::update::updater::{Action, Status, Updater};

/// Whether this build checks for, downloads and installs VectorCraft's releases itself. A nightly
/// does not: ArtCraft Launcher manages its updates, and the updater keeps its records, downloads
/// and logs in the stable app's folders (`%LOCALAPPDATA%\VectorCraft` on Windows), which the
/// profile fence refuses.
#[cfg(not(target_arch = "wasm32"))]
const fn app_updates_allowed_for(identity: crate::os_window::LaunchIdentity) -> bool {
    crate::os_window::stable_services_for(identity)
}

#[cfg(not(target_arch = "wasm32"))]
pub(crate) struct Runtime {
    /// This build's updater, built on first use: a check, the check at start or a test. It stays
    /// absent in a nightly, which never checks, downloads or installs.
    updater: Option<Updater>,
    /// Whether this build may build an updater: false in a nightly.
    allowed: bool,
    /// The passes left before the check at start begins: `None` while it is off (tests) or once it
    /// has begun. The desktop app turns it on.
    startup_wait: Option<u8>,
    /// The egui frame number of the last frame the window laid out while the startup wait runs.
    drawn_frame: Option<u64>,
    /// The egui frame number of the last frame the startup wait counted.
    counted_frame: Option<u64>,
    /// Whether the check at start has begun, or a manual check took its place.
    startup_done: bool,
    /// Whether a modal update dialog was open in the last pass.
    was_modal: bool,
}

#[cfg(not(target_arch = "wasm32"))]
impl Runtime {
    /// The runtime `identity` uses: a nightly keeps no updater at all, so no check, download,
    /// install or record can start from it.
    fn for_identity(identity: crate::os_window::LaunchIdentity) -> Self {
        Self {
            updater: None,
            allowed: app_updates_allowed_for(identity),
            startup_wait: None,
            drawn_frame: None,
            counted_frame: None,
            startup_done: false,
            was_modal: false,
        }
    }

    /// The updater, built on the first call in a build that allows one; `None` in a nightly.
    fn updater(&mut self) -> Option<&mut Updater> {
        // The installer starts the new build without this one's command line, so the folders
        // automation is confined to would be forgotten by it: a confined app takes no update.
        if self.updater.is_none() && self.allowed && !vectorcraft_engine::file_access::process_confined() {
            self.updater = Some(Updater::new(&crate::UPDATE_APP, env!("CARGO_PKG_VERSION")));
        }
        self.updater.as_mut()
    }
}

/// The passes the window draws before the check at start begins, so its file reads, its thread
/// and its request run after the first frames are on screen.
#[cfg(not(target_arch = "wasm32"))]
const STARTUP_CHECK_PASSES: u8 = 3;

#[cfg(not(target_arch = "wasm32"))]
impl Default for Runtime {
    fn default() -> Self {
        Self::for_identity(crate::os_window::identity())
    }
}

impl VectorcraftApp {
    /// Whether the app asks for a newer release when it starts (off until the desktop app turns it on).
    /// Turning it on again while the wait runs leaves the wait as it is, and once the check at
    /// start has begun, or a manual check took its place, it starts no other wait.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn set_startup_update_check(&mut self, on: bool) {
        let rt = &mut self.updates_rt;
        if !on {
            rt.startup_wait = None;
        } else if rt.startup_wait.is_none() && !rt.startup_done {
            rt.startup_wait = Some(STARTUP_CHECK_PASSES);
            rt.drawn_frame = None;
            rt.counted_frame = None;
        }
    }

    /// Starts the install helper of an update that is ready, so it installs once the process has
    /// exited (does nothing when no update is ready). Call it in `on_exit` when the process ends
    /// there, since the app is then never dropped.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn start_pending_update(&mut self) {
        let Some(updater) = self.updates_rt.updater.as_mut() else { return };
        updater.start_pending_update();
    }
}

/// The result dialog of a check; its status comes from [`pump`].
#[cfg(not(target_arch = "wasm32"))]
fn check_dialog() -> UpdateCheckDialog {
    UpdateCheckDialog::new(env!("CARGO_PKG_VERSION"))
}

pub(crate) fn check(app: &mut VectorcraftApp) -> Result<Value, String> {
    // PLAN: assumed `VectorcraftApp::dialogs() -> Option<handle>` whose `with(|host: &mut DialogHost| ..)` runs on the host (wg.S1).
    let dialogs = app.dialogs().ok_or("no window")?;
    #[cfg(not(target_arch = "wasm32"))]
    {
        let at_start = app.updates_rt.startup_wait.take().is_some();
        app.updates_rt.startup_done = true;
        if app.updates_rt.allowed && vectorcraft_engine::file_access::process_confined() {
            // Explicit checks always give the reason to both the window and the requesting client.
            let reason = tl!("This window runs with the folders automation may use set, and an update would start again without them. Update from a window started without them.").to_string();
            dialogs.with(|h| {
                if !h.is_open::<HostedAlert>() {
                    h.open(HostedAlert::new(Alert::new(tl!("VectorCraft Updates").to_string(), reason.clone())));
                }
            });
            return Err(reason);
        }
        let Some(updater) = app.updates_rt.updater() else {
            // A nightly's updates are the Launcher's: say so, rather than offer a stable release
            // that would install over the profile this build has to stay inside.
            dialogs.with(|h| {
                // One notice is enough: a second Check while it is open shows nothing new.
                if !h.is_open::<HostedAlert>() {
                    h.open(HostedAlert::new(Alert::new(
                        tl!("VectorCraft Updates").to_string(),
                        tl!("VectorCraft Nightly's updates come from ArtCraft Launcher.").to_string(),
                    )));
                }
            });
            return Ok(Value::Null);
        };
        // An open result dialog shows the new status itself.
        dialogs.with(|h| {
            let _ = h.open_unless_open(check_dialog());
        });
        // Read the last installation outcome before `check_now` marks startup as complete.
        // The manual result replaces the installation notice. A recorded failure remains
        // available to the update prompt if a release is offered.
        if at_start {
            updater.check_at_start();
        }
        updater.check_now();
    }
    #[cfg(target_arch = "wasm32")]
    dialogs.with(|h| {
        h.open(HostedAlert::new(Alert::new(
            tl!("VectorCraft Updates").to_string(),
            tl!("Update check is not supported in the web browser.").to_string(),
        )));
    });
    Ok(Value::Null)
}

/// The window laid out a frame: while the check at start waits in a build that may check, the
/// frame is noted for a [`tick`] in a later frame to count, and another frame is asked for.
pub(crate) fn frame_drawn(app: &mut VectorcraftApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    if app.updates_rt.allowed && app.updates_rt.startup_wait.is_some() {
        app.updates_rt.drawn_frame = Some(ctx.cumulative_frame_nr());
        ctx.request_repaint();
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, ctx);
}

/// Before the shell pass: the updater works, and puts its startup prompt on the host, which must
/// happen before `DialogHost::run`.
pub(crate) fn tick(app: &mut VectorcraftApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        // A nightly keeps no updater: nothing here runs, so nothing checks, downloads or installs.
        if !app.updates_rt.allowed && app.updates_rt.updater.is_none() {
            app.updates_rt.startup_wait = None;
            return;
        }
        if let Some(left) = app.updates_rt.startup_wait {
            // Only a frame the window laid out counts ([`frame_drawn`]), each one once and only
            // after it ended: a logic pass of a hidden window, a pass that follows a discarded one
            // in the same frame, and another call after a frame was counted leave the wait as it is.
            if let Some(frame) = app.updates_rt.drawn_frame
                && frame < ctx.cumulative_frame_nr()
                && app.updates_rt.counted_frame != Some(frame)
            {
                app.updates_rt.counted_frame = Some(frame);
                if left <= 1 {
                    app.updates_rt.startup_wait = None;
                    app.updates_rt.startup_done = true;
                    if let Some(updater) = app.updates_rt.updater() {
                        updater.check_at_start();
                    }
                } else {
                    app.updates_rt.startup_wait = Some(left - 1);
                }
            }
        }
        let Some(updater) = app.updates_rt.updater.as_mut() else { return };
        updater.tick(ctx);
        // An installation, and the close for a ready update, wait for unsaved and running work.
        let safe = safe_to_close(app);
        let Some(dialogs) = app.dialogs() else { return };
        let Some(updater) = app.updates_rt.updater.as_mut() else { return };
        match dialogs.with(|h| updater.run(h, safe)) {
            Action::OpenUrl(url) => app.open_url(&url),
            Action::Close => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
            _ => {}
        }
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, ctx);
}

/// How many of the update's own dialogs, the startup prompt and the check's result, are open.
#[cfg(not(target_arch = "wasm32"))]
fn own_dialogs(h: &DialogHost) -> usize {
    usize::from(h.is_open::<UpdatePromptDialog>()) + usize::from(h.is_open::<UpdateCheckDialog>())
}

/// Whether the update's own dialogs are the only ones open on the dialog host. A script's palettes, which stay open
/// beside the documents, are left out.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn alone_on_host(app: &VectorcraftApp) -> bool {
    app.dialogs().is_some_and(|d| {
        d.with(|h| {
            let own = own_dialogs(h);
            own > 0 && h.open_dialogs().iter().filter(|open| open.key.as_deref() != Some(crate::script_palettes::KIND)).count() == own
        })
    })
}

/// The web build has no dialogs about updates of its own.
#[cfg(target_arch = "wasm32")]
pub(crate) fn alone_on_host(_: &VectorcraftApp) -> bool {
    false
}

/// Whether an update may install and close the app: no document holds unsaved work, no save,
/// export, file opening, plug-in filter or Image Trace is running, no close waits, no action is playing, no
/// dialog (the update's own aside) or file dialog is open, no color is being picked on the screen,
/// and no tool is in the middle of a press, a drag or an edit it computes on another thread.
#[cfg(not(target_arch = "wasm32"))]
fn safe_to_close(app: &VectorcraftApp) -> bool {
    let session = &app.session;
    // The update's own dialogs would hold the install back forever.
    let others_open = app.dialogs().is_some_and(|d| d.with(|h| h.open_dialogs().len() > own_dialogs(h)));
    !crate::unsaved::any_dirty(app)
        && app.background.idle()
        && !app.close_waits.any()
        && !crate::opening::long_operation_busy(app)
        && app.ui.action_playing.is_none()
        && !others_open
        && !app.file_dialog_open()
        && !app.screen_pick.busy()
        && !crate::canvas::edit_in_progress(app)
        && !session.tool_busy()
        && !session.tool_editing()
}

/// After the shell pass: feeds the check dialog the updater's status and opens it for every
/// status but idle (a requested check, and the first start after an update, which reports that it
/// installed or why it failed), never over the startup prompt; carries out what it answered.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let Some(dialogs) = app.dialogs() else { return };
        let Some(updater) = app.updates_rt.updater.as_mut() else { return };
        let status = updater.status().clone();
        let prompt_open = updater.prompt_open();
        let (answered, modal) = dialogs.with(|h| {
            let answered = h.take::<UpdateCheckDialog>();
            if answered.is_none() {
                if let Some(dialog) = h.get_mut::<UpdateCheckDialog>() {
                    dialog.set_status(status.clone());
                } else if !prompt_open && status != Status::Idle {
                    let mut dialog = check_dialog();
                    dialog.set_status(status.clone());
                    h.open(dialog);
                }
            }
            // The prompt is modal, and so is the result dialog for every status but `Updated`, a
            // notice that leaves the app usable behind it.
            (answered, prompt_open || (h.is_open::<UpdateCheckDialog>() && !matches!(status, Status::Updated(_))))
        });
        if let Some(result) = answered {
            match result.ok() {
                Some(CheckChoice::CheckAgain | CheckChoice::CheckNow) => updater.check_now(),
                Some(CheckChoice::RestartToUpdate) => updater.restart_to_update(),
                // Closing the dialog dismisses the outcome it showed.
                Some(CheckChoice::Close) | None => updater.dismiss_status(),
                // The app never offers a release itself, so Update and Download do not arrive.
                Some(_) => {}
            }
        }
        // A check at startup can open the prompt while a floating document's window covers it.
        if modal && !app.updates_rt.was_modal {
            crate::doc_windows::focus_main_window(app, ctx);
        }
        app.updates_rt.was_modal = modal;
    }
    #[cfg(target_arch = "wasm32")]
    let _ = (app, ctx);
}

/// Opens the update prompt for a test in another module.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn open_prompt_for_test(app: &mut VectorcraftApp) {
    tests::offer(app);
}

/// Opens the update prompt at once, with no updater behind it, for a test in another module. It stays open until the test
/// closes it.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn show_prompt_for_test(app: &VectorcraftApp) {
    tests::show_prompt(app);
}

/// Opens the result dialog of a check as [`show_prompt_for_test`] opens the prompt. It shows a check that goes on.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn show_check_for_test(app: &VectorcraftApp) {
    tests::show_check(app);
}

/// Closes the update prompt and the result dialog for a test in another module.
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn close_dialogs_for_test(app: &mut VectorcraftApp) {
    app.updates_rt.updater = Some(tests::isolated_updater(env!("CARGO_PKG_VERSION"), "closed"));
    // The dialogs are the host's: a new updater does not take them down.
    if let (Some(ctx), Some(dialogs)) = (app.ui_ctx.clone(), app.dialogs()) {
        dialogs.with(|h| {
            h.cancel::<UpdatePromptDialog>(&ctx);
            h.cancel::<UpdateCheckDialog>(&ctx);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_tools::{PointerEvent, PointerKind};

    include!("tests/support/updates_ui/tests.rs");

    /// The folder that holds `name`'s update records.
    #[cfg(not(target_arch = "wasm32"))]
    fn update_root(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("vectorcraft-updates-{}-{name}", std::process::id()))
    }

    /// An updater that reads its records and the launcher's pins only under [`update_root`].
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn isolated_updater(version: &str, name: &str) -> Updater {
        let root = update_root(name);
        Updater::new(&crate::UPDATE_APP, version)
            .with_source(std::sync::Arc::new(|| Ok(None)))
            .with_paths(craft::update::Paths::under(&root))
            .with_pins_path(root.join("pins.json"))
    }

    /// Opens the prompt about a new version on the dialog host itself. No updater runs, so nothing but the test closes it,
    /// unlike the one that [`offer`] finds.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn show_prompt(app: &VectorcraftApp) {
        let prompt = UpdatePromptDialog::new(release_99(), env!("CARGO_PKG_VERSION"), false);
        app.dialogs().unwrap().with(|h| h.open(prompt));
    }

    /// Opens the result dialog of a check on the dialog host itself, as [`show_prompt`] opens the prompt.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn show_check(app: &VectorcraftApp) {
        app.dialogs().unwrap().with(|h| h.open(check_dialog()));
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn offer(app: &mut VectorcraftApp) {
        let mut updater = isolated_updater(env!("CARGO_PKG_VERSION"), "prompt");
        offer_and_wait(&mut updater, release_99());
        app.updates_rt.updater = Some(updater);
    }

    /// Offers `release` and returns once its prompt is open. The updater reads the installed
    /// files for an offer on a thread of its own; `settle_for_tests` waits on that thread's answer
    /// and hands it to a tick, which opens the prompt. A copy the launcher manages ignores the
    /// offer and fails the test.
    #[cfg(not(target_arch = "wasm32"))]
    fn offer_and_wait(updater: &mut Updater, release: craft::update::Release) {
        let ctx = crate::testing::ui_context();
        updater.tick(&ctx);
        updater.offer(release);
        // `offer` reads the launcher's choice; a managed copy starts no inspection.
        assert!(updater.managed().is_none(), "the launcher manages this copy, so it ignored the offer");
        updater.settle_for_tests(&ctx);
        assert!(updater.prompt_open(), "the offer's prompt never opened");
    }

    /// An app with one saved document holding a selected rectangle.
    #[cfg(not(target_arch = "wasm32"))]
    fn app_with_saved_object() -> VectorcraftApp {
        let services = crate::Services { write: Some(Box::new(|_: &str, _: &[u8]| Ok(()))), ..Default::default() };
        let mut app = VectorcraftApp::new(Session::new(), services);
        app.run("file.new", json!({"width": 200, "height": 200})).unwrap();
        app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 50, "height": 50})).unwrap();
        app.run("file.save", json!({"path": "/docs/saved.vectorcraft"})).unwrap();
        assert!(!crate::unsaved::any_dirty(&app));
        app
    }

    /// An app whose updater signals on the returned channel each time its check asks for a
    /// release, and finds none.
    #[cfg(not(target_arch = "wasm32"))]
    fn app_with_signaling_check(name: &str) -> (VectorcraftApp, std::sync::mpsc::Receiver<()>) {
        let (asked, signal) = std::sync::mpsc::channel::<()>();
        let asked = std::sync::Mutex::new(asked);
        let updater = isolated_updater(env!("CARGO_PKG_VERSION"), name).with_source(std::sync::Arc::new(move || {
            if let Ok(asked) = asked.lock() {
                let _ = asked.send(());
            }
            Ok(None)
        }));
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.updates_rt.updater = Some(updater);
        (app, signal)
    }

    /// The check at start waits for the window's first passes, asking for more while it waits,
    /// and then asks for a release once.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_startup_check_begins_after_the_first_passes() {
        let (mut app, signal) = app_with_signaling_check("deferred");
        app.set_startup_update_check(true);
        let ctx = crate::testing::ui_context();
        // Whether a pass that runs `work` asks for another pass at once, as the window reads it.
        let wants_next_pass = |work: &mut dyn FnMut(&egui::Context)| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| work(ui.ctx()));
            out.textures_delta.clear();
            out.viewport_output.get(&egui::ViewportId::ROOT).is_some_and(|v| v.repaint_delay.is_zero())
        };
        // egui asks for passes of its own at first; the count starts once an empty pass asks none.
        let mut warmed = false;
        for _ in 0..10 {
            if !wants_next_pass(&mut |_| {}) {
                warmed = true;
                break;
            }
        }
        assert!(warmed, "empty passes kept asking for more");
        // Each pass ticks, as the window's logic does, and then lays out the frame. A tick counts
        // the frame laid out before it; a second tick in the same pass does not count it again.
        for pass in 0..STARTUP_CHECK_PASSES {
            assert!(
                wants_next_pass(&mut |ctx| {
                    tick(&mut app, ctx);
                    tick(&mut app, ctx);
                    frame_drawn(&mut app, ctx);
                }),
                "pass {pass} asked for no further pass"
            );
            assert_eq!(app.updates_rt.startup_wait, Some(STARTUP_CHECK_PASSES - pass), "pass {pass} counted wrongly");
        }
        // Nothing started a thread yet, so no answer can be on its way.
        assert!(matches!(signal.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)), "the check asked early");
        wants_next_pass(&mut |ctx| tick(&mut app, ctx));
        assert!(app.updates_rt.startup_wait.is_none());
        // Wait for the check's thread to answer before reading the status it leaves.
        if let Some(updater) = app.updates_rt.updater.as_mut() {
            updater.settle_for_tests(&ctx);
        }
        assert!(app.updates_rt.updater.as_ref().is_some_and(|u| u.status() == &Status::Idle));
        // Dropping the updater leaves the check's thread the only holder of the sender, so the
        // count ends once that thread does, and at once if no check started.
        app.updates_rt.updater = None;
        assert_eq!(signal.iter().count(), 1, "the check at start asks for a release once");
    }

    /// A manual check ends the startup wait and reports its result even after an installation failed.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_check_during_the_startup_wait_ends_the_wait() {
        let (mut app, signal) = app_with_signaling_check("early");
        app.set_startup_update_check(true);
        let ctx = crate::unsaved::ready_for_test(&mut app);
        assert!(app.updates_rt.startup_wait.is_some(), "the first frame ended the wait");
        let paths = craft::update::Paths::under(&update_root("early"));
        std::fs::create_dir_all(paths.logs()).unwrap();
        let record = paths.logs().join("self-update-error.txt");
        std::fs::write(&record, "installation failed").unwrap();
        // A record older than the running program counts as stale; date it after the program.
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(3600);
        std::fs::File::options().write(true).open(&record).unwrap().set_modified(later).unwrap();
        check(&mut app).unwrap();
        assert!(app.updates_rt.startup_wait.is_none(), "the check left the wait running");
        // A requested check reports `Checking` over the recorded failure, and the dialog shows
        // its own result when it answers.
        assert_eq!(app.updates_rt.updater.as_ref().unwrap().status(), &Status::Checking);
        for _ in 0..(STARTUP_CHECK_PASSES * 2) {
            tick(&mut app, &ctx);
        }
        // The check read the recorded failure, and kept its reason for the next offer's prompt.
        assert!(!record.exists(), "the check left the recorded failure unread");
        let mut updater = app.updates_rt.updater.take().unwrap();
        offer_and_wait(&mut updater, release_99());
        assert!(
            updater.status_message().is_some_and(|m| m.contains("installation failed")),
            "the offer's prompt does not say why the last update failed: {:?}",
            updater.status_message()
        );
        drop(updater);
        assert!(signal.iter().count() >= 1, "the check asked for no release");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn repeated_logic_ticks_do_not_request_startup_repaints() {
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.updates_rt = Runtime::for_identity(crate::os_window::LaunchIdentity::Stable);
        app.set_startup_update_check(true);
        let ctx = crate::testing::ui_context();
        let (repaint, repaints) = std::sync::mpsc::channel();
        ctx.set_repaint_observer(move |_| {
            let _ = repaint.send(());
        });
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| tick(&mut app, ui.ctx()));
        out.textures_delta.clear();
        // The first logic tick may count the pass that just completed.
        tick(&mut app, &ctx);
        let left = app.updates_rt.startup_wait;
        while repaints.try_recv().is_ok() {}
        for _ in 0..STARTUP_CHECK_PASSES {
            tick(&mut app, &ctx);
        }
        assert_eq!(app.updates_rt.startup_wait, left);
        assert!(matches!(repaints.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)), "logic ticks requested a repaint");
        assert!(app.updates_rt.updater.is_none(), "logic ticks started the updater");
    }

    /// Passes of a hidden window, which run the logic and lay out no frame, leave the startup
    /// wait as it is.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn hidden_window_passes_do_not_count_toward_the_startup_wait() {
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.updates_rt = Runtime::for_identity(crate::os_window::LaunchIdentity::Stable);
        app.set_startup_update_check(true);
        let ctx = crate::testing::ui_context();
        let pass = |work: &mut dyn FnMut(&egui::Context)| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| work(ui.ctx()));
            out.textures_delta.clear();
        };
        pass(&mut |ctx| {
            tick(&mut app, ctx);
            frame_drawn(&mut app, ctx);
        });
        for _ in 0..(STARTUP_CHECK_PASSES * 4) {
            pass(&mut |ctx| tick(&mut app, ctx));
        }
        assert_eq!(app.updates_rt.startup_wait, Some(STARTUP_CHECK_PASSES - 1), "hidden passes counted as drawn frames");
        assert!(app.updates_rt.updater.is_none(), "hidden passes started the check at start");
    }

    /// A pass that follows a discarded one in the same frame does not count that frame: only a
    /// tick in a later frame does.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_discarded_pass_does_not_count_its_frame_early() {
        let (mut app, signal) = app_with_signaling_check("discard");
        app.set_startup_update_check(true);
        let ctx = crate::testing::ui_context();
        ctx.options_mut(|o| o.max_passes = std::num::NonZeroUsize::MIN.saturating_add(1));
        let frame = |discard: bool, app: &mut VectorcraftApp| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                tick(app, ui.ctx());
                frame_drawn(app, ui.ctx());
                if discard && ui.ctx().current_pass_index() == 0 {
                    ui.ctx().request_discard("test");
                }
            });
            out.textures_delta.clear();
            out.platform_output.num_completed_passes
        };
        frame(false, &mut app);
        frame(false, &mut app);
        assert_eq!(app.updates_rt.startup_wait, Some(STARTUP_CHECK_PASSES - 1));
        assert_eq!(frame(true, &mut app), 2, "the third frame was not discarded and run again");
        assert_eq!(app.updates_rt.startup_wait, Some(STARTUP_CHECK_PASSES - 2), "the discarded frame was counted before it ended");
        // Dropping the updater drops the check's only sender, so `recv` ends at once if no check
        // started.
        app.updates_rt.updater = None;
        assert!(signal.recv().is_err(), "the check at start began in the discarded frame");
    }

    /// Turning the check at start on again leaves a running wait as it is, and starts no wait
    /// after the check at start has begun.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn turning_the_startup_check_on_again_does_not_restart_it() {
        let (mut app, signal) = app_with_signaling_check("again");
        app.set_startup_update_check(true);
        let ctx = crate::testing::ui_context();
        let pass = |app: &mut VectorcraftApp| {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                tick(app, ui.ctx());
                frame_drawn(app, ui.ctx());
            });
            out.textures_delta.clear();
        };
        pass(&mut app);
        pass(&mut app);
        assert_eq!(app.updates_rt.startup_wait, Some(STARTUP_CHECK_PASSES - 1));
        app.set_startup_update_check(true);
        assert_eq!(app.updates_rt.startup_wait, Some(STARTUP_CHECK_PASSES - 1), "turning it on again restarted the wait");
        for _ in 0..STARTUP_CHECK_PASSES {
            pass(&mut app);
        }
        assert!(app.updates_rt.startup_wait.is_none(), "the check at start did not begin");
        app.set_startup_update_check(true);
        assert!(app.updates_rt.startup_wait.is_none(), "turning it on after the check began started another wait");
        app.updates_rt.updater = None;
        assert_eq!(signal.iter().count(), 1, "the check at start asks for a release once");
    }

    /// A nightly with the check at start turned on asks for no repaint and ends the wait at once.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_nightly_with_the_startup_check_on_asks_for_no_repaints() {
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.updates_rt = Runtime::for_identity(crate::os_window::LaunchIdentity::NightlyV1);
        app.set_startup_update_check(true);
        let ctx = crate::testing::ui_context();
        let (repaint, repaints) = std::sync::mpsc::channel();
        ctx.set_repaint_observer(move |_| {
            let _ = repaint.send(());
        });
        while repaints.try_recv().is_ok() {}
        frame_drawn(&mut app, &ctx);
        assert!(matches!(repaints.try_recv(), Err(std::sync::mpsc::TryRecvError::Empty)), "a nightly asked for a repaint");
        tick(&mut app, &ctx);
        assert!(app.updates_rt.startup_wait.is_none(), "a nightly kept the startup wait running");
        assert!(app.updates_rt.updater.is_none());
    }

    /// With the check at start off, no number of passes starts one.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn no_pass_starts_a_check_while_the_startup_check_is_off() {
        let (mut app, signal) = app_with_signaling_check("off");
        app.set_startup_update_check(false);
        let ctx = crate::testing::ui_context();
        for _ in 0..(STARTUP_CHECK_PASSES * 4) {
            tick(&mut app, &ctx);
        }
        // Dropping the updater drops the check's only sender, so `recv` ends at once if no
        // check holds a clone of it.
        app.updates_rt.updater = None;
        assert!(signal.recv().is_err(), "a check asked for a release");
    }

    /// A build that allows updates builds no updater until something uses it: passes with the
    /// check at start off, and the exit hook, leave it unbuilt.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn the_updater_is_built_only_when_used() {
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.updates_rt = Runtime::for_identity(crate::os_window::LaunchIdentity::Stable);
        assert!(app.updates_rt.updater.is_none(), "the runtime built an updater at once");
        let ctx = crate::testing::ui_context();
        for _ in 0..(STARTUP_CHECK_PASSES * 4) {
            tick(&mut app, &ctx);
            pump(&mut app, &ctx);
        }
        app.start_pending_update();
        assert!(app.updates_rt.updater.is_none(), "a pass or the exit hook built an updater");
        assert!(app.updates_rt.updater().is_some(), "a use builds the updater");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_confined_stable_window_refuses_updates() {
        use crate::os_window::LaunchIdentity;
        use vectorcraft_engine::file_access::{AutomationRoots, confine_process, unconfined};

        if !crate::testing::in_own_process("updates_ui::tests::a_confined_stable_window_refuses_updates") {
            return;
        }
        let root = tempfile::tempdir().unwrap();
        let roots = AutomationRoots::new(&[root.path()], &[]).unwrap().unwrap();
        assert!(confine_process(roots));
        let mut app = VectorcraftApp::new(Session::new(), crate::Services::default());
        app.updates_rt = Runtime::for_identity(LaunchIdentity::Stable);
        assert!(unconfined(|| app.updates_rt.updater().is_none()));
        let ctx = crate::unsaved::ready_for_test(&mut app);
        app.set_startup_update_check(true);
        for _ in 0..=STARTUP_CHECK_PASSES {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                tick(&mut app, ui.ctx());
                frame_drawn(&mut app, ui.ctx());
            });
            out.textures_delta.clear();
        }
        assert!(app.updates_rt.startup_done);
        assert!(app.updates_rt.updater.is_none());
        assert_eq!(app.dialogs().unwrap().with(|h| h.open_dialogs().len()), 0);

        app.updates_rt = Runtime::for_identity(LaunchIdentity::Stable);
        app.set_startup_update_check(true);
        let reason = check(&mut app).expect_err("a manual check must report why it was refused");
        assert!(!reason.is_empty());
        assert!(app.dialogs().unwrap().with(|h| h.is_open::<HostedAlert>()));
        assert!(app.updates_rt.updater.is_none());
    }

    /// Any-file automation is controlled by a saved preference, not by folder arguments. It
    /// must not suppress either updater creation or a requested update check, even after revocation.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_stable_window_with_any_file_automation_can_check_for_updates() {
        use crate::os_window::LaunchIdentity;
        use std::sync::atomic::{AtomicBool, Ordering};
        use vectorcraft_engine::file_access::{AutomationRoots, confine_process, process_confined};

        if !crate::testing::in_own_process("updates_ui::tests::a_stable_window_with_any_file_automation_can_check_for_updates") {
            return;
        }
        let on = std::sync::Arc::new(AtomicBool::new(true));
        let setting = on.clone();
        let roots = AutomationRoots::any_file(move || setting.load(Ordering::SeqCst));
        assert!(confine_process(roots.clone()));
        assert!(roots.grants_any_file());
        assert!(!process_confined());
        assert!(Runtime::for_identity(LaunchIdentity::Stable).updater().is_some());

        on.store(false, Ordering::SeqCst);
        assert!(!roots.grants_any_file());
        assert!(!process_confined(), "revoking the preference does not supply folder arguments");
        assert!(Runtime::for_identity(LaunchIdentity::Stable).updater().is_some());

        // The check fetches no real release: use the isolated source to confirm it reaches
        // the normal update check rather than opening the folder-confinement notice.
        let (mut app, signal) = app_with_signaling_check("any-file");
        let _ = crate::unsaved::ready_for_test(&mut app);
        check(&mut app).unwrap();
        assert!(!app.dialogs().unwrap().with(|h| h.is_open::<HostedAlert>()));
        signal.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
    }

    /// A nightly keeps no updater: its check points at ArtCraft Launcher, and no frame or exit
    /// hook starts a check, a download or an install.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_nightly_never_checks_downloads_or_installs_an_update() {
        use crate::os_window::LaunchIdentity;
        assert!(app_updates_allowed_for(LaunchIdentity::Stable));
        assert!(!app_updates_allowed_for(LaunchIdentity::NightlyV1));
        assert!(Runtime::for_identity(LaunchIdentity::NightlyV1).updater.is_none());
        assert!(Runtime::for_identity(LaunchIdentity::NightlyV1).updater().is_none());
        assert!(Runtime::for_identity(LaunchIdentity::Stable).allowed);

        let mut app = app_with_saved_object();
        // A nightly's runtime has no updater at all, so not even the frame that gives the app its
        // dialog host may start a check (`dialogs()` is `None` before that frame runs).
        app.updates_rt = Runtime::for_identity(LaunchIdentity::NightlyV1);
        let ctx = crate::unsaved::ready_for_test(&mut app);
        let opened = app.dialogs().expect("the frame gives the app its dialog host").with(|h| h.open_dialogs().len());
        assert_eq!(opened, 0, "the first frame opens no update dialog in a nightly");
        // Neither a frame nor the exit hook does anything at all.
        tick(&mut app, &ctx);
        pump(&mut app, &ctx);
        app.start_pending_update();
        let opened = app.dialogs().expect("the dialog host").with(|h| h.open_dialogs().len());
        assert_eq!(opened, 0, "a nightly opens no update dialog on its own");
        // Asked to check, it says who manages its updates instead of asking about a release.
        check(&mut app).unwrap();
        assert!(app.dialogs().unwrap().with(|h| h.is_open::<HostedAlert>()), "the check names ArtCraft Launcher");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn unsaved_changes_dialogs_and_running_work_hold_an_update_back() {
        use craft::ui::dialog::{Alert, HostedAlert};

        let mut app = app_with_saved_object();
        let ctx = crate::unsaved::ready_for_test(&mut app);
        assert!(safe_to_close(&app));

        app.run("shape.rectangle", json!({"x": 70, "y": 10, "width": 50, "height": 50})).unwrap();
        assert!(!safe_to_close(&app), "unsaved changes");
        app.run("file.save", json!({"path": "/docs/saved.vectorcraft"})).unwrap();
        assert!(safe_to_close(&app));

        app.dialogs().unwrap().with(|h| {
            h.open(HostedAlert::new(Alert::new("About", "A dialog")));
        });
        assert!(!safe_to_close(&app), "a dialog");
        app.dialogs().unwrap().with(|h| h.cancel::<HostedAlert>(&ctx));
        assert!(safe_to_close(&app));

        let picker = crate::tests_picks::scripted(&mut app);
        // The command goes on with the answer: until then the dialog is open.
        app.run("file.open", json!({})).unwrap();
        assert!(app.file_dialog_open());
        assert!(!safe_to_close(&app), "a file dialog");
        picker.cancel();
        crate::tests_picks::poll(&mut app, &ctx);
        assert!(!app.file_dialog_open());
        assert!(safe_to_close(&app));

        app.services.write_shared = Some(std::sync::Arc::new(|_: &str, _: &[u8]| Ok(())));
        let (release, held) = std::sync::mpsc::channel::<()>();
        let work = move |_: crate::background::Writer| {
            let _ = held.recv();
            Ok(Value::Null)
        };
        // No label: a job the status bar does not list holds the close back too.
        crate::background::run(&mut app, true, String::new(), None, work, |_, r| r).unwrap();
        assert!(!safe_to_close(&app), "a background save");
        let _ = release.send(());
        crate::background::wait_all(&mut app);
        assert!(safe_to_close(&app));

        crate::opening::start(&mut app, "/art/Wait.vectorcraft", vectorcraft_format::save(&vectorcraft_doc::Document::new(10.0, 10.0), false));
        assert!(!safe_to_close(&app), "a file opening");
        app.opening.pending.clear();
        assert!(safe_to_close(&app));

        use crate::panels::actions::tests_support::{action, push_set};
        use crate::panels::actions::{PlaybackSpeed, play};
        let step = ("object.move", json!({"dx": 1, "dy": 0}));
        app.ui.actions = craft::automation::actions::ActionList::new();
        push_set(&mut app, "Test", vec![action("Move", &[step.clone(), step])]);
        app.ui.action_playback.speed = PlaybackSpeed::Step;
        assert_eq!(play(&mut app, 0, 0).unwrap()["pending"], json!(1));
        app.run("file.save", json!({"path": "/docs/saved.vectorcraft"})).unwrap();
        crate::background::wait_all(&mut app);
        assert!(!safe_to_close(&app), "an action playing");
        app.ui.action_playing = None;
        assert!(safe_to_close(&app));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn a_gesture_or_a_tools_edit_holds_an_update_back() {
        let mut app = app_with_saved_object();
        let view = app.view_info();
        app.session.begin_interaction("Move").unwrap();
        assert!(!safe_to_close(&app), "an interaction");
        app.session.cancel_interaction().unwrap();
        assert!(safe_to_close(&app));

        app.select_tool("selection");
        app.session.pointer(&PointerEvent::new(PointerKind::Down, 150.0, 150.0), view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Drag, 180.0, 180.0), view).unwrap();
        assert!(app.session.tool_busy() && !app.session.in_interaction());
        assert!(!safe_to_close(&app), "a drag with a tool");
        app.session.pointer(&PointerEvent::new(PointerKind::Up, 180.0, 180.0), view).unwrap();
        assert!(!app.session.tool_busy());
        assert!(safe_to_close(&app));

        // Enough segments for the merge to run on another thread.
        for k in 0..40 {
            app.run("shape.rectangle", json!({"x": 10 * k, "y": 100, "width": 20, "height": 20})).unwrap();
        }
        app.run("file.save", json!({"path": "/docs/saved.vectorcraft"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.select_tool("shapeBuilder");
        app.session.pointer(&PointerEvent::new(PointerKind::Move, 15.0, 110.0), view).unwrap();
        app.session.tool_poll(view, true).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Down, 15.0, 110.0), view).unwrap();
        app.session.pointer(&PointerEvent::new(PointerKind::Up, 15.0, 110.0), view).unwrap();
        assert!(app.session.tool_editing() && !crate::unsaved::any_dirty(&app), "the click starts a merge on another thread");
        assert!(!safe_to_close(&app), "a tool's edit");
        crate::unsaved::finish_tool_edit(&mut app);
    }

    /// An Eyedropper press that the tool gets only at the release, and the screen pick that a release outside the
    /// window starts, change no document until they end.
    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_eyedropper_press_and_its_screen_pick_hold_an_update_back() {
        let mut panel = crate::tests::panel_harness::Panel::new(app_with_saved_object(), crate::canvas::show);
        panel.app().select_tool("eyedropper");
        let at = panel.app().canvas_view().unwrap().to_screen(craft_geom::Point::new(20.0, 20.0));
        assert!(safe_to_close(&panel.app()));

        panel.drag_hold_between(at, egui::pos2(-20.0, -20.0));
        assert!(!panel.app().session.tool_busy(), "the tool gets the press at the release");
        assert!(!safe_to_close(&panel.app()), "a press that waits for its release");

        panel.release();
        assert!(panel.app().screen_pick.busy());
        assert!(!safe_to_close(&panel.app()), "a color being picked on the screen");
        panel.app().screen_pick.cancel();
        assert!(safe_to_close(&panel.app()));
    }
}
