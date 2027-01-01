//! The progress window of the work that runs in the background: a Background Export (artboard by
//! artboard, file by file for Export for Screens, as a share for an exporter plug-in that reports
//! its progress, busy for one artboard and for formats made in one go), a Background Save, a
//! heavy plug-in filter, an Image Trace, a file being opened, a file being read for Place and
//! Retype's search of the installed fonts. Each
//! job table answers [`Shown`] for its first job the window shows; [`show`] draws the first
//! table's window once its job has run [`DELAY`], with Cancel and, where the job can go on without
//! it, Continue in Background.
//!
//! It waits while another dialog is open and for the first job's [`DELAY`], so a quick job doesn't
//! flash it: never two modals at once. It waits for an edit on the canvas to end too
//! ([`waits_for_edit`]).

use std::time::Duration;

use craft::ui::contract::{Politeness, announce};
use craft::ui::dialog::{JobAnswer, JobProgress};
use serde_json::json;

use crate::VectorcraftApp;

/// Seconds a job runs before the window opens.
pub const DELAY: f64 = 0.4;

/// Seconds between count announcements so the live region reads one count at a time.
const COUNT_ANNOUNCE_EVERY: f64 = 1.0;

/// What a job table shows of its first job in the progress window.
pub(crate) struct Shown {
    /// The window's title.
    pub title: String,
    /// What the job is doing now.
    pub step: String,
    /// How far it has got; `None` for work that reports no steps (an indeterminate bar).
    pub fraction: Option<f32>,
    /// The step count line ("Artboard 2 of 5").
    pub counts: Option<String>,
    /// The line naming the jobs of its kind that wait.
    pub queued: Option<String>,
    /// [`now`] when the job started.
    pub started: f64,
    /// The command Cancel runs.
    pub cancel: &'static str,
    /// The command Continue in Background runs; `None` for a job that can't go on without the window.
    pub hide: Option<&'static str>,
}

/// Seconds on the clock the jobs record their start with: the app's clock, which a test can hold
/// still.
pub(crate) fn now(app: &VectorcraftApp) -> f64 {
    app.now()
}

/// The window of the first table that has a job it shows. Opening and placing wait for the tables
/// before them, as the windows never showed together. A plug-in run that holds the documents comes
/// before every other job, since only its Cancel runs then.
fn first(app: &mut VectorcraftApp) -> Option<Shown> {
    if crate::plugin_runs::holds_documents(app) {
        return crate::plugin_runs::shown(app);
    }
    crate::background::shown(app)
        .or_else(|| crate::plugin_runs::shown(app))
        .or_else(|| crate::trace_runs::shown(app))
        .or_else(|| crate::opening::shown(app))
        .or_else(|| crate::placing::shown(app))
        .or_else(|| crate::retype_runs::shown(app))
}

/// Does the window of `shown` wait for an edit on the canvas to end (a drag, a preview, typing)?
/// The window is modal: it would take the input that ends the edit, which the results of most jobs
/// wait for. Over an edit that the Home screen covers it shows if it has Continue in Background,
/// which leads back to the document; with Cancel only, the job could not be kept. The interaction a
/// plug-in run that calls commands holds is not such an edit: that run ends it, and its window has
/// the only Cancel.
fn waits_for_edit(app: &VectorcraftApp, shown: &Shown) -> bool {
    let leads_back = crate::menus::home_covers_document(app) && shown.hide.is_some();
    crate::canvas::edit_in_progress(app) && !leads_back && !crate::plugin_runs::holds_documents(app)
}

/// Draws the progress window of the first job that has one, once it has run [`DELAY`] seconds, no
/// other dialog is open and no edit is under way on the canvas, and runs the command of the button
/// pressed.
pub(crate) fn show(app: &mut VectorcraftApp, ui: &mut egui::Ui) {
    let Some(shown) = first(app) else { return };
    let age = now(app) - shown.started;
    if age < DELAY {
        // Nothing else wakes the frame that opens the window.
        ui.ctx().request_repaint_after(Duration::from_secs_f64(DELAY - age));
        return;
    }
    // Progress is modal for input, but the window must not block itself on its next pass.
    if app.asking_dialog_open() || waits_for_edit(app, &shown) {
        return;
    }
    let Shown { title, step, fraction, counts, queued, started, cancel, hide } = shown;
    let time = ui.ctx().input(|i| i.time);
    announce_counts(ui.ctx(), &title, started, counts.as_deref(), time);
    let mut window = JobProgress::new(title, step).fraction(fraction).can_hide(hide.is_some());
    if let Some(counts) = counts {
        window = window.counts(counts);
    }
    if let Some(queued) = queued {
        window = window.queued(queued);
    }
    let id = match window.show(ui).answer {
        Some(JobAnswer::Cancel) => cancel,
        Some(JobAnswer::Hide) => match hide {
            Some(hide) => hide,
            None => return,
        },
        _ => return,
    };
    if let Err(e) = app.run(id, json!({})) {
        app.status(e);
    }
}

/// Announces the first count of a job and changed counts at most once per second.
fn announce_counts(ctx: &egui::Context, title: &str, started: f64, counts: Option<&str>, time: f64) {
    #[derive(Clone)]
    struct Announcement {
        title: String,
        started: u64,
        counts: String,
        time: f64,
    }

    let Some(counts) = counts else { return };
    let id = egui::Id::unique("vectorcraft-job-progress-counts");
    let started = started.to_bits();
    let due = ctx.data_mut(|d| {
        let last = d.get_temp_mut_or_default::<Option<Announcement>>(id);
        let due = last
            .as_ref()
            .is_none_or(|last| last.title != title || last.started != started || (last.counts != counts && time - last.time >= COUNT_ANNOUNCE_EVERY));
        if due {
            *last = Some(Announcement { title: title.to_string(), started, counts: counts.to_string(), time });
        }
        due
    });
    if due {
        announce(ctx, counts, Politeness::Polite);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use serde_json::json;
    use vectorcraft_engine::Session;
    use vectorcraft_engine::cmd::fileio::progress::Progress;

    use super::DELAY;
    use crate::{Services, VectorcraftApp, background};

    #[test]
    fn announce_counts_limits_changes_to_one_per_second() {
        let ctx = crate::testing::ui_context();
        let frame = |time, title, started, count| {
            let raw = egui::RawInput { time: Some(time), ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| super::announce_counts(ui.ctx(), title, started, Some(count), time));
            out.textures_delta.clear();
            craft::ui::runtime::frame::take_output(&ctx).announcements
        };
        assert_eq!(frame(0.0, "Opening Pages.pdf", 0.0, "Page 2 of 40"), ["Page 2 of 40"]);
        assert!(frame(0.125, "Opening Pages.pdf", 0.0, "Page 3 of 40").is_empty());
        assert!(frame(0.5, "Opening Pages.pdf", 0.0, "Page 4 of 40").is_empty());
        assert_eq!(frame(1.0, "Opening Pages.pdf", 0.0, "Page 5 of 40"), ["Page 5 of 40"]);
        assert!(frame(2.0, "Opening Pages.pdf", 0.0, "Page 5 of 40").is_empty());
        assert_eq!(frame(2.125, "Opening Other.pdf", 0.0, "Page 5 of 40"), ["Page 5 of 40"]);
        assert_eq!(frame(2.25, "Opening Other.pdf", 2.0, "Page 5 of 40"), ["Page 5 of 40"]);
    }

    /// An app whose background writer waits until `go` is set. Its clock stands still: a job is only
    /// old enough for its window after [`age`].
    fn app(go: Arc<std::sync::atomic::AtomicBool>) -> VectorcraftApp {
        let services = Services {
            write_shared: Some(Arc::new(move |_: &str, _: &[u8]| {
                while !go.load(std::sync::atomic::Ordering::SeqCst) {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                }
                Ok(())
            })),
            ..Default::default()
        };
        let mut app = VectorcraftApp::new(Session::new(), services);
        crate::tests_background::threaded(&mut app);
        app.now_override = Some(0.0);
        app
    }

    /// Makes every job old enough for its window.
    fn age(app: &mut VectorcraftApp) {
        for job in &mut app.background.jobs {
            job.started -= 2.0 * DELAY;
        }
    }

    /// Draws one frame of the dialog → the texts it drew.
    fn frame(app: &mut VectorcraftApp, ctx: &egui::Context) -> String {
        let mut out = ctx.run_ui(egui::RawInput::default(), |ui| super::show(app, ui));
        out.textures_delta.clear();
        let mut texts = String::new();
        for (t, _) in crate::tests_labels::text_shapes(&out) {
            texts.push_str(t.galley.text());
            texts.push('\n');
        }
        texts
    }

    #[test]
    fn opens_after_the_delay_and_cancel_closes_it() {
        let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app(go.clone());
        let p = Progress::new();
        let r = background::run_with_progress(
            &mut app,
            true,
            "Exporting a.png".into(),
            None,
            Some(p.clone()),
            |w| w("/a.png", b"x").map(|()| json!({})),
            |_, r| r,
        );
        assert_eq!(r.unwrap()["background"], true);
        let ctx = crate::testing::ui_context();
        assert!(!frame(&mut app, &ctx).contains("Exporting a.png"), "not before the delay");
        age(&mut app);
        frame(&mut app, &ctx); // a new window measures itself unseen first
        let shown = frame(&mut app, &ctx);
        assert!(shown.contains("Exporting a.png") && shown.contains("Cancel") && shown.contains("Continue in Background"), "{shown}");
        app.run("file.cancelExport", json!({})).unwrap();
        assert!(p.cancelled());
        assert_eq!(app.ui.status, crate::io::EXPORT_CANCELLED);
        assert!(!frame(&mut app, &ctx).contains("Exporting a.png"), "a cancelled export isn't shown");
        go.store(true, std::sync::atomic::Ordering::SeqCst);
        background::wait_all(&mut app);
    }

    #[test]
    fn continue_in_background_hides_it_and_the_export_goes_on() {
        let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app(go.clone());
        let p = Progress::new();
        background::run_with_progress(
            &mut app,
            true,
            "Exporting b.png".into(),
            None,
            Some(p.clone()),
            |w| w("/b.png", b"x").map(|()| json!({})),
            |_, r| r,
        )
        .unwrap();
        let ctx = crate::testing::ui_context();
        age(&mut app);
        frame(&mut app, &ctx);
        assert!(frame(&mut app, &ctx).contains("Exporting b.png"));
        assert_eq!(app.run("file.exportInBackground", json!({})).unwrap()["hidden"], 1);
        assert!(!frame(&mut app, &ctx).contains("Exporting b.png"));
        assert!(!p.cancelled());
        go.store(true, std::sync::atomic::Ordering::SeqCst);
        background::wait_all(&mut app);
        assert!(app.background.jobs.is_empty());
    }

    /// The window of an export in progress is headed by the whole file name in another language too, also a name
    /// that holds " failed: ".
    #[test]
    fn the_translated_title_does_not_read_a_file_name_as_a_failure() {
        use crate::i18n::LangExt as _;
        let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app(go.clone());
        let file = "Scan failed: not found";
        background::run_with_progress(&mut app, true, format!("Exporting {file}"), None, Some(Progress::new()), |_| Ok(json!({})), |_, r| r).unwrap();
        let german = crate::i18n::Lang::from_code("de").unwrap();
        let title = crate::i18n::in_language(german, || background::shown(&app).map(|shown| shown.title)).unwrap_or_default();
        go.store(true, std::sync::atomic::Ordering::SeqCst);
        background::wait_all(&mut app);
        assert!(title.contains(file) && !title.contains("Exporting"), "{title}");
    }

    /// A Background Save shows in the window after the delay, with how many more saves wait;
    /// Continue in Background hides it and the saves go on. With Background Save off the save is
    /// written at once and no window shows.
    #[test]
    fn a_background_save_shows_in_the_window_and_continue_hides_it() {
        let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app(go.clone());
        for name in ["a", "b"] {
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            let r = app.run("file.save", json!({"path": format!("/docs/{name}.vectorcraft")})).unwrap();
            assert_eq!(r["background"], true, "{r}");
        }
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        assert!(!frame(&mut app, &ctx).contains("Saving a.vectorcraft"), "not before the delay");
        age(&mut app);
        frame(&mut app, &ctx);
        let visible: Vec<_> = (0..6).map(|_| (frame(&mut app, &ctx), app.any_dialog_open())).collect();
        assert_eq!(app.run("file.saveInBackground", json!({})).unwrap()["hidden"], 2);
        assert!(!frame(&mut app, &ctx).contains("Saving"), "hidden saves aren't shown");
        assert!(crate::menus::enabled(&app, "file.cancelSave"), "they can still be canceled");
        go.store(true, std::sync::atomic::Ordering::SeqCst);
        background::wait_all(&mut app);
        for (shown, modal) in visible {
            assert!(shown.contains("Saving a.vectorcraft…") && shown.contains("waiting"), "{shown}");
            assert!(shown.contains("Cancel") && shown.contains("Continue in Background") && !shown.contains("export"), "{shown}");
            assert!(modal, "progress remains modal for input");
        }
        assert!(app.background.jobs.is_empty());
        assert_eq!(app.session.active().unwrap().path.as_deref(), Some("/docs/b.vectorcraft"));
        app.session.execute("prefs.set", &json!({"values": {"backgroundSave": false}})).unwrap();
        app.services.write = Some(Box::new(|_: &str, _: &[u8]| Ok(())));
        app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
        let r = app.run("file.save", json!({"path": "/docs/c.vectorcraft"}));
        assert!(r.as_ref().is_ok_and(|r| r.get("background").is_none()), "{r:?}");
        assert!(app.background.jobs.is_empty() && !frame(&mut app, &ctx).contains("Saving"));
    }

    /// The window of a save stays away while an edit is under way: a tool pressed with no
    /// interaction open (the Dimension tool's second point), then its preview. It shows between
    /// the two, while the tool waits for its next click, and once the preview ends.
    #[test]
    fn the_window_waits_for_an_edit_on_the_canvas_to_end() {
        use vectorcraft_tools::{PointerEvent, PointerKind};
        let go = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut app = app(go.clone());
        let ctx = crate::testing::ui_context();
        app.adopt_context(&ctx);
        app.run("file.new", json!({"width": 400, "height": 300})).unwrap();
        app.run("file.save", json!({"path": "/docs/a.vectorcraft"})).unwrap();
        age(&mut app);
        app.select_tool("dimension");
        let view = vectorcraft_engine::ViewInfo::default();
        let pointer = |app: &mut VectorcraftApp, kind, x, y| crate::canvas::dispatch(app, &PointerEvent::new(kind, x, y), view);
        // A new window measures itself unseen first.
        let shows = |app: &mut VectorcraftApp| {
            frame(app, &ctx);
            frame(app, &ctx).contains("Saving a.vectorcraft")
        };
        pointer(&mut app, PointerKind::Down, 20.0, 20.0);
        pointer(&mut app, PointerKind::Up, 20.0, 20.0);
        pointer(&mut app, PointerKind::Down, 80.0, 20.0);
        let pressed = (app.session.tool_busy(), app.session.pointer_held(), app.session.in_interaction());
        let during_press = shows(&mut app);
        pointer(&mut app, PointerKind::Up, 80.0, 20.0);
        let between_clicks = shows(&mut app);
        pointer(&mut app, PointerKind::Move, 50.0, 60.0);
        let previewing = app.session.in_interaction();
        let during_preview = shows(&mut app);
        crate::menus::invoke(&mut app, "app.home", json!({}));
        let covered = (crate::menus::home_covers_document(&app), app.session.in_interaction());
        let on_home = shows(&mut app);
        app.ui.home = None;
        app.session.cancel_interaction().unwrap();
        let after = shows(&mut app);
        go.store(true, std::sync::atomic::Ordering::SeqCst);
        background::wait_all(&mut app);
        assert_eq!(pressed, (true, true, false), "the press opens no interaction");
        assert!(previewing);
        assert_eq!((during_press, during_preview), (false, false), "the window would block the input that ends the edit");
        assert_eq!((between_clicks, after), (true, true), "it shows once no edit is under way");
        assert_eq!(covered, (true, true), "Home covers the document with its preview open");
        assert!(on_home, "Continue in Background leads back to the edit");
    }
}
