use serde_json::{Value, json};
use vectorcraft_doc::NodeId;

use super::VectorcraftApp;
use crate::edits::{self, OpenPreview};

/// The most fonts Type › Recent Fonts lists (Preferences › Type › Number of Recent Fonts).
pub const MAX_RECENT_FONTS: usize = 15;

/// How often a frame looks whether the wheel run that fonts wait for has ended.
const HELD_FONTS_POLL: std::time::Duration = std::time::Duration::from_millis(100);

/// What the live edits of fonts, such as those of the font fields, still have to tell Type › Recent Fonts.
#[derive(Default)]
pub(crate) struct LiveFonts {
    /// The fonts the last live preview set, until its interaction ends.
    previewed: Option<PreviewedFonts>,
    /// The latest run of steps through the families with a closed font family field.
    steps: Option<FontSteps>,
    /// While such a step is applied, the recent fonts before the run it belongs to.
    before_steps: Option<Vec<String>>,
}

/// The fonts a live preview set on some text, or on new type. They are recent fonts once the document keeps the preview.
struct PreviewedFonts {
    fonts: Vec<String>,
    preview: OpenPreview,
    /// [`LiveFonts::before_steps`] when the preview ran.
    before_steps: Option<Vec<String>>,
}

/// A run of steps through the families on the same type, with no other edit and no change of the selection between
/// them. It adds one recent font, the one the last step set.
struct FontSteps {
    /// The recent fonts before the run.
    before: Vec<String>,
    /// Where the last step left off.
    place: StepPlace,
}

/// The type that a step sets, and the edit before it.
#[derive(PartialEq)]
struct StepPlace {
    /// How many times another document became the active one ([`vectorcraft_engine::Session::activations`]).
    activations: u64,
    /// The document's count of selection changes ([`vectorcraft_engine::DocState::selections`]).
    selections: u64,
    /// The characters the Type tool selects.
    text: Option<(NodeId, usize, usize)>,
    /// Whether the Type tool selects a whole threaded story.
    whole_story: bool,
    /// The document's undo step ([`vectorcraft_engine::History::step`]).
    step: (u64, u64),
    /// The settings chosen for new type, without a preview on show. A change of them has no undo step
    /// ([`vectorcraft_engine::DocState::chosen_new_type_attrs`]).
    new_type: std::sync::Arc<serde_json::Map<String, Value>>,
}

/// The fonts that the command `id`, run with `params`, set on some text or on new type, as its `reply` tells: the font
/// of a font menu or field, of Compare Fonts or of Find Font's Change. The steps of a `command.batch` count in the order
/// they ran, except with `discard: true`, which undoes their edits.
fn applied_fonts(id: &str, params: &Value, reply: &Value) -> Vec<String> {
    if id == "command.batch" {
        let (Some(steps), Some(results)) = (params["commands"].as_array(), reply["results"].as_array()) else { return vec![] };
        if params["discard"] == true {
            return vec![];
        }
        let fonts = |(step, result): (&Value, &Value)| applied_fonts(step["command"].as_str().unwrap_or_default(), &step["params"], result);
        return steps.iter().zip(results).flat_map(fonts).collect();
    }
    let given = || params.get("font").and_then(Value::as_str).map(str::to_string);
    let applied = match id {
        "text.setStyle" | "text.setRangeStyle" | "text.newTypeStyle" if reply["fontChanged"] == true => given(),
        // The command reads its family without the spaces around it.
        "text.keepFont" if reply["fontChanged"] == true => given().map(|font| font.trim().to_string()),
        // The family the text now carries: any name of it is stored as its own name. The name given stands for a
        // composite font that a later step of the batch took out of use, by switching documents for one.
        "text.replaceFont" if reply["runs"].as_u64().is_some_and(|n| n > 0) => {
            let to = &params["to"];
            to["family"].as_str().map(|family| {
                let style = to["style"].as_str().unwrap_or("Regular");
                vectorcraft_text::FontDb::global().stored_family(family, style).unwrap_or_else(|| family.to_string())
            })
        }
        _ => None,
    };
    applied.into_iter().collect()
}

impl VectorcraftApp {
    /// Type › Recent Fonts: the fonts used last, newest first, as many as Preferences › Type ›
    /// Number of Recent Fonts says.
    pub fn recent_fonts(&self) -> &[String] {
        let n = usize::try_from(self.session.prefs.recent_fonts_count).unwrap_or(MAX_RECENT_FONTS).clamp(1, MAX_RECENT_FONTS);
        self.ui.recent_fonts.get(..n).unwrap_or(&self.ui.recent_fonts)
    }

    /// Puts `font` first in the recent fonts, dropping its earlier entry and anything past [`MAX_RECENT_FONTS`]. A later
    /// step through the families with a closed font family field begins a new run.
    pub(crate) fn note_recent_font(&mut self, font: &str) {
        self.live_fonts.steps = None;
        if let Some(mut previewed) = self.live_fonts.previewed.take() {
            // Missing Glyph Protection can leave the first characters in their font, so the fonts of all selected
            // characters count. With no type selected it is the font of new type.
            let selected = crate::panels::character::selected_fonts(self).into_iter().map(|(family, _)| family);
            let families: Vec<String> = selected.chain(crate::panels::character::char_style(self).map(|style| style.font_family)).collect();
            previewed.fonts.retain(|font| families.iter().any(|family| family.eq_ignore_ascii_case(font)));
            previewed.before_steps = None;
            self.live_fonts.previewed = Some(previewed);
        }
        let r = &mut self.ui.recent_fonts;
        r.retain(|f| !f.eq_ignore_ascii_case(font));
        r.insert(0, font.to_string());
        r.truncate(MAX_RECENT_FONTS);
    }

    /// After the command `id` ran with `params` and answered `reply`: a font it applied becomes the newest recent font
    /// when some text, or new type, took it.
    pub(crate) fn note_applied_font(&mut self, id: &str, params: &Value, reply: &Value) {
        for font in applied_fonts(id, params, reply) {
            self.note_recent_font(&font);
        }
    }

    /// After a live edit previewed the command `id` with `params`, which answered `reply` (`None` when it failed): the
    /// fonts it applied wait until the preview ends ([`Self::settle_live_fonts`]). They take the place of an earlier
    /// preview's, which this one replaced in the document.
    pub(crate) fn note_previewed_fonts(&mut self, id: &str, params: &Value, reply: Option<&Value>) {
        let fonts = reply.map(|reply| applied_fonts(id, params, reply)).unwrap_or_default();
        let before_steps = self.live_fonts.before_steps.clone();
        let waits = !fonts.is_empty() || before_steps.is_some();
        let preview = if waits { edits::open_preview(self) } else { None };
        self.live_fonts.previewed = preview.map(|preview| PreviewedFonts { fonts, preview, before_steps });
    }

    /// Once the preview that [`Self::note_previewed_fonts`] noted has ended, its fonts become the newest recent fonts if
    /// the document keeps it, whatever committed it: the release, a press on the canvas, another field's edit or a change
    /// of document. A step through the families takes the recent font of the step before it away.
    pub(crate) fn settle_live_fonts(&mut self) {
        if self.live_fonts.previewed.as_ref().is_some_and(|previewed| edits::is_open(&previewed.preview, self)) {
            return;
        }
        let Some(previewed) = self.live_fonts.previewed.take().filter(|previewed| previewed.preview.was_kept(self)) else {
            if let Some(run) = &self.live_fonts.steps
                && self.step_place().as_ref() != Some(&run.place)
            {
                self.live_fonts.steps = None;
            }
            return;
        };
        if let Some(before) = &previewed.before_steps
            && !previewed.fonts.is_empty()
        {
            self.ui.recent_fonts.clone_from(before);
        }
        for font in &previewed.fonts {
            self.note_recent_font(font);
        }
        let before = previewed.before_steps.filter(|_| self.live_fonts.before_steps.is_some());
        self.live_fonts.steps = before.and_then(|before| Some(FontSteps { before, place: self.step_place()? }));
    }

    /// Applies with `apply` an event of a closed font family field: a step through the families by an arrow key or the
    /// wheel. A run of steps on the same type adds one recent font. An edit that is still in progress in another field
    /// ends the run.
    pub(crate) fn font_step(&mut self, apply: impl FnOnce(&mut Self)) {
        let place = self.step_place().filter(|_| !self.other_edit_open());
        let run = self.live_fonts.steps.as_ref().filter(|run| Some(&run.place) == place.as_ref());
        let before = run.map_or_else(|| self.ui.recent_fonts.clone(), |run| run.before.clone());
        self.live_fonts.before_steps = Some(before);
        apply(self);
        self.live_fonts.before_steps = None;
    }

    /// Whether the document's open interaction is another edit than a step through the families.
    fn other_edit_open(&self) -> bool {
        let steps = self.live_fonts.previewed.as_ref().filter(|previewed| previewed.before_steps.is_some());
        self.session.in_interaction() && !steps.is_some_and(|step| edits::is_open(&step.preview, self))
    }

    /// The [`StepPlace`] of a step taken now. `None` without a document.
    fn step_place(&self) -> Option<StepPlace> {
        let state = self.session.active()?;
        Some(StepPlace {
            activations: self.session.activations(),
            selections: state.selections,
            text: crate::panels::character::text_editing_for_preview(self),
            whole_story: crate::panels::character::text_story(self).is_some(),
            step: state.history.step(),
            new_type: state.chosen_new_type_attrs().clone(),
        })
    }
}

// PLAN: hub-w1 calls `watch_fonts` once in `VectorcraftApp::new` (beside `scan_in_background`, app.rs:49) and `follow_fonts` once per frame in `tick` (app.rs:354-359), adds the fields `font_watch: Option<craft::font_catalog::Watch>` and `fonts_seen: u64` (lib.rs:280-285), makes `FONT_INSTALL_POLL` a `Duration` (state.rs:1585) and drops the `WindowFocused` refresh (app/input.rs:210).
impl VectorcraftApp {
    /// Fonts installed or removed while the app runs are listed without Refresh Font List: the
    /// font catalog looks at the font folders, and on Windows the registry's font list, every
    /// [`FONT_INSTALL_POLL`] on a thread of its own (asking the platform for the fonts font services
    /// loaded meanwhile takes tens of milliseconds on Windows, #579), rescans only when they
    /// changed, and wakes the app for
    /// [`Self::follow_fonts`]. Called once, at start; the watch stops with the app. Not on wasm,
    /// which has no installed fonts.
    ///
    /// [`FONT_INSTALL_POLL`]: crate::state::FONT_INSTALL_POLL
    pub(super) fn watch_fonts(&mut self, ctx: &egui::Context) {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (repaint, changed) = (ctx.clone(), std::sync::Arc::clone(&self.fonts_changed));
            let watch = vectorcraft_text::FontDb::global().catalog().watch(crate::state::FONT_INSTALL_POLL, move |_| {
                changed.store(true, std::sync::atomic::Ordering::Release);
                repaint.request_repaint();
            });
            self.font_watch = Some(watch);
            // Type laid out before the first scan ended is laid out again by the next frame, which
            // an idle window wouldn't draw. So is the frame that sets when to scan again after a scan
            // that failed.
            let (ready, failed) = (ctx.clone(), ctx.clone());
            let catalog = vectorcraft_text::FontDb::global().catalog();
            catalog.notify_when_ready(move || ready.request_repaint());
            self.scan_retry.follow(catalog, move || failed.request_repaint());
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
    }

    /// Once per frame (`now`: app time in seconds): scan the installed fonts again when the wait after
    /// a scan that failed is over ([`ScanRetry`]), and draw the frame that does.
    pub(super) fn retry_font_scan(&mut self, ctx: &egui::Context, now: f64) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(wait) = self.scan_retry.frame(vectorcraft_text::FontDb::global().catalog(), now) {
            ctx.request_repaint_after(wait);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = (ctx, now);
    }

    /// A font was downloaded and registered for documents: the next frame that nothing holds the fonts in lays the open
    /// documents out again. It does not ask for that frame; the caller does.
    pub fn note_document_fonts_changed(&self) {
        self.fonts_changed.store(true, std::sync::atomic::Ordering::Release);
    }

    /// Once per frame, and before each document check that `ui.pdfSummary.save` runs: when the watch
    /// ([`Self::watch_fonts`]) found fonts installed or removed since the last look, or the Fonts panel scanned them after
    /// an install or a removal, or a font was added to the browser session ([`crate::session_fonts::changes`]) or
    /// downloaded for documents ([`Self::note_document_fonts_changed`]), runs `text.rescanFonts`, so documents and lists
    /// take up the fonts. It reads no input, so a second pass of a frame changes nothing. The fonts wait while
    /// [`Self::fonts_held`].
    /// The command is not added to an action being recorded, since nobody chose it.
    // PLAN: contract row ty.S2 keys this on the catalog's generation; that also moves when a document's own fonts are
    // added or removed and when another app in the process rescans, which production's look at the installed fonts
    // never rescanned for, so it is keyed on what the watch found.
    pub(crate) fn follow_fonts(&mut self) {
        use std::sync::atomic::Ordering;

        // A script or filter may outlast the panel. Leave both sources pending until the result is applied.
        #[cfg(not(target_arch = "wasm32"))]
        if self.fonts_panel.fonts_scanned() {
            self.fonts_changed.store(true, Ordering::Release);
        }
        if self.fonts_held() {
            // A wheel run ends in several places, none of which asks for the frame that takes up the fonts.
            if self.fonts_waiting()
                && crate::font_menu::wheel_previews(self)
                && let Some(ctx) = &self.ui_ctx
            {
                ctx.request_repaint_after(HELD_FONTS_POLL);
            }
            return;
        }
        // Fonts added in the browser: picked, kept from an earlier visit, or given by the page.
        let supplied = crate::session_fonts::changes();
        let supplied_changed = std::mem::replace(&mut self.session_fonts_seen, supplied) != supplied;
        if self.fonts_changed.swap(false, Ordering::AcqRel) || supplied_changed {
            // A failure shows in the status bar, as the menu item's does.
            let _ = self.run_for_download("text.rescanFonts", json!({}));
        }
    }

    /// Whether new fonts wait, so that the layout stays as it is: while a script or a plug-in holds the documents, a filter
    /// runs, or a font menu or a wheel run over a font field shows its preview on the selected type. A filter that still
    /// waits for the fonts itself ([`crate::plugin_runs`]) does not hold them.
    pub(crate) fn fonts_held(&self) -> bool {
        self.session.script_running()
            || self.session.plugin_calls_open()
            || crate::plugin_runs::any_computing(self)
            || crate::font_menu::owns_preview(self)
            || crate::font_menu::wheel_previews(self)
    }

    /// Whether fonts arrived that the documents have not taken up.
    fn fonts_waiting(&self) -> bool {
        self.fonts_changed.load(std::sync::atomic::Ordering::Acquire) || self.session_fonts_seen != crate::session_fonts::changes()
    }

    /// Asks for the frame that takes up the fonts that waited, once nothing holds them.
    pub(crate) fn wake_waiting_fonts(&self, ctx: &egui::Context) {
        if self.fonts_waiting() && !self.fonts_held() {
            ctx.request_repaint();
        }
    }

    /// [`Self::wake_waiting_fonts`] when the last filter ended in this frame: the progress timer asks for no more frames.
    pub(super) fn wake_deferred_fonts(&self, ctx: &egui::Context, filter_was_running: bool) {
        if filter_was_running {
            self.wake_waiting_fonts(ctx);
        }
    }

    /// Shows the font folder warnings this window has not shown yet in the status bar, once each
    /// ([`Self::show_background_warnings`]). `warnings` is the whole list,
    /// [`vectorcraft_text::font_folder_warnings`], whose earlier entries were shown before. The notes
    /// of a save, an export or a startup script that the status bar shows stay after them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn report_font_folder_warnings(&mut self, mut warnings: Vec<String>) {
        let count = warnings.len();
        if count > self.font_folder_warnings_shown {
            let earlier: Vec<String> = warnings.drain(..self.font_folder_warnings_shown).collect();
            let others = self.ui.status_notes.as_ref().is_some_and(|(_, notes)| notes.iter().any(|note| !earlier.contains(note)));
            self.show_background_warnings(warnings, others);
            self.font_folder_warnings_shown = count;
        }
    }
}

/// How long after the first font scan that failed the app starts another. Each failure after it
/// doubles the time, up to [`FAILED_SCAN_RETRY_MAX`].
#[cfg(not(target_arch = "wasm32"))]
const FAILED_SCAN_RETRY: std::time::Duration = std::time::Duration::from_secs(1);

/// The longest the app waits after a font scan that failed.
#[cfg(not(target_arch = "wasm32"))]
const FAILED_SCAN_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(30);

/// When the app scans the installed fonts again after a scan that failed. Lookups that don't wait for
/// the fonts leave that to it.
#[cfg(not(target_arch = "wasm32"))]
#[derive(Default)]
pub(crate) struct ScanRetry {
    /// How long to wait, after a scan that failed since the last frame.
    failed: std::sync::Arc<std::sync::Mutex<Option<std::time::Duration>>>,
    /// When to scan again (app time, s).
    due: Option<f64>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ScanRetry {
    /// Hear of each scan of `catalog` that fails, until one succeeds, and call `wake` for the next
    /// [`Self::frame`]. A first scan that failed before this is started again now.
    fn follow(&self, catalog: &std::sync::Arc<craft::font_catalog::Catalog>, wake: impl Fn() + Clone + Send + 'static) {
        let failed = std::sync::Arc::clone(&self.failed);
        after_failed_scans(catalog, FAILED_SCAN_RETRY, move |wait| {
            *failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(wait);
            wake();
        });
        catalog.scan_in_background();
    }

    /// Start the scan of `catalog` that is due at `now` (app time, s) → how long until the next one
    /// is, while there is one to wait for.
    fn frame(&mut self, catalog: &std::sync::Arc<craft::font_catalog::Catalog>, now: f64) -> Option<std::time::Duration> {
        if let Some(wait) = self.failed.lock().unwrap_or_else(std::sync::PoisonError::into_inner).take() {
            self.due = Some(now + wait.as_secs_f64());
        }
        let left = self.due? - now;
        if left > 0.0 {
            return Some(std::time::Duration::from_secs_f64(left));
        }
        self.due = None;
        catalog.scan_in_background();
        None
    }
}

/// Calls `wake` after each scan of `catalog` that fails, until one succeeds, with how long to wait
/// before the next: `wait` after this one. The catalog tells of one failure for each time it is
/// asked.
#[cfg(not(target_arch = "wasm32"))]
fn after_failed_scans(
    catalog: &std::sync::Arc<craft::font_catalog::Catalog>,
    wait: std::time::Duration,
    wake: impl Fn(std::time::Duration) + Clone + Send + 'static,
) {
    // Held weakly: the catalog keeps this until a scan ends.
    let next = std::sync::Arc::downgrade(catalog);
    catalog.notify_scan_failure(move || {
        if let Some(catalog) = next.upgrade() {
            after_failed_scans(&catalog, wait.saturating_mul(2).min(FAILED_SCAN_RETRY_MAX), wake.clone());
        }
        wake(wait);
    });
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::Ordering;

    use craft::font_catalog::{Catalog, FontEnv, Os};

    use super::{FAILED_SCAN_RETRY, FAILED_SCAN_RETRY_MAX, ScanRetry, VectorcraftApp, after_failed_scans, json};

    /// Frames drawn meanwhile start no scan before the wait after a failed one is over.
    #[test]
    fn a_failed_font_scan_is_repeated_once_its_wait_is_over() {
        let catalog = Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() })
            .with_font_service(false)
            .with_lister(Arc::new(|| -> Vec<std::path::PathBuf> { panic!("this scan fails, as the test wants") }));
        let catalog = Arc::new(catalog);
        let mut retry = ScanRetry::default();
        assert_eq!(retry.frame(&catalog, 9.0), None, "no scan has failed");
        let (woken, wakes) = std::sync::mpsc::channel();
        // Starts the first scan.
        retry.follow(&catalog, move || woken.send(()).unwrap());
        assert_eq!(wakes.recv(), Ok(()));
        assert_eq!(retry.frame(&catalog, 10.0), Some(FAILED_SCAN_RETRY));
        assert_eq!(retry.frame(&catalog, 10.5), Some(FAILED_SCAN_RETRY / 2));
        assert_eq!(retry.frame(&catalog, 11.0), None, "the wait is over");
        assert_eq!(wakes.recv(), Ok(()), "the scan was started, and failed");
        assert_eq!(retry.frame(&catalog, 12.0), Some(FAILED_SCAN_RETRY * 2));
    }

    /// An idle window draws no frame by itself, so each failed scan has to ask for one, later each
    /// time.
    #[test]
    fn every_failed_font_scan_wakes_the_app() {
        let catalog = Catalog::new(FontEnv { os: Os::None, ..FontEnv::default() })
            .with_font_service(false)
            .with_lister(Arc::new(|| -> Vec<std::path::PathBuf> { panic!("this scan fails, as the test wants") }));
        let catalog = Arc::new(catalog);
        let (woken, wakes) = std::sync::mpsc::channel();
        after_failed_scans(&catalog, FAILED_SCAN_RETRY_MAX / 3, move |wait| woken.send(wait).unwrap());
        for wait in [FAILED_SCAN_RETRY_MAX / 3, FAILED_SCAN_RETRY_MAX * 2 / 3, FAILED_SCAN_RETRY_MAX, FAILED_SCAN_RETRY_MAX] {
            catalog.scan_in_background();
            assert_eq!(wakes.recv(), Ok(wait));
        }
        assert!(!catalog.is_ready());
    }

    #[test]
    fn fonts_found_during_a_script_are_taken_up_after_it() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.session.script_frames = true;
        app.run("script.run", json!({"source": "$.writeln('running')", "name": "fonts.js"})).unwrap();
        assert!(app.session.script_running());
        app.note_document_fonts_changed();

        app.follow_fonts();
        assert!(app.fonts_changed.load(Ordering::Acquire), "the change waits for the script");

        assert!(app.session.script_abandon());
        app.follow_fonts();
        assert!(!app.fonts_changed.load(Ordering::Acquire), "the fonts are read again");
    }

    #[test]
    fn only_the_last_filter_with_waiting_fonts_needs_a_frame() {
        use craft::behavior::Preview;

        if !crate::testing::in_own_process("app::fonts::tests::only_the_last_filter_with_waiting_fonts_needs_a_frame") {
            return;
        }

        let (mut app, jobs) = crate::tests::plugin_runs::filter_waiting_for_fonts();
        let ctx = crate::testing::ui_context();
        app.ui_ctx = Some(ctx.clone());
        // Preview in a second document so the filter can end without closing the preview.
        app.run("file.new", json!({})).unwrap();
        let text = app.run("text.create", json!({"x": 20, "y": 50, "text": "Preview", "font": "Inter"})).unwrap();
        app.run("select.set", json!({"ids": [text["id"]]})).unwrap();
        let picker = egui::Id::unique("waiting-fonts-test");
        crate::font_menu::apply_preview(&mut app, picker, Preview::Shows("Source Serif 4".into()), None);
        assert!(crate::font_menu::owns_preview(&app));
        let wake = |app: &VectorcraftApp, was_running| {
            let mut frame = ctx.run_ui(Default::default(), |ui| app.wake_deferred_fonts(ui.ctx(), was_running));
            frame.textures_delta.clear();
            frame.viewport_output[&egui::ViewportId::ROOT].repaint_delay.is_zero()
        };
        // Drain egui's startup repaints without ticking the app or polling the held filter.
        assert!((0..8).any(|_| !wake(&app, true)), "the viewport must settle");
        app.note_document_fonts_changed();
        assert!(!wake(&app, true), "the filter still owns the result");
        assert!(crate::plugin_runs::any_running(&app));
        jobs.run_all();
        crate::plugin_runs::poll(&mut app);
        assert!(!crate::plugin_runs::any_running(&app));
        assert!(crate::font_menu::owns_preview(&app));
        assert!(!wake(&app, true), "the preview still holds the fonts");
        crate::font_menu::apply_preview(&mut app, picker, Preview::Ended, None);
        assert!(ctx.has_requested_repaint(), "ending the preview wakes the window");
        app.follow_fonts();
        assert!(!app.fonts_changed.load(Ordering::Acquire));

        assert!((0..8).any(|_| !wake(&app, false)), "the viewport must settle");
        assert!(!wake(&app, true), "completion alone needs no font frame");
        let supplied = crate::session_fonts::changes();
        app.session_fonts_seen = supplied.wrapping_sub(1);
        assert!(!wake(&app, false), "no filter ended this frame");
        assert!(wake(&app, true), "a session font change alone needs a frame");
        app.follow_fonts();
        assert_eq!(app.session_fonts_seen, supplied, "the app takes up the session font change");
    }

    #[test]
    fn a_font_arriving_during_a_filter_waits_for_its_result() {
        if !crate::testing::in_own_process("app::fonts::tests::a_font_arriving_during_a_filter_waits_for_its_result") {
            return;
        }

        let (mut app, jobs) = crate::tests::plugin_runs::filter_waiting_for_fonts();
        assert!(crate::plugin_runs::any_running(&app));
        assert!(!app.session.plugin_calls_open(), "the filter works without holding a command open");
        let before = app.session.doc().unwrap().history.undo.len();
        app.note_document_fonts_changed();
        app.follow_fonts();
        assert!(app.fonts_changed.load(Ordering::Acquire), "the rescan waits for the filter");

        jobs.run_all();
        let ctx = crate::testing::ui_context();
        // The host checks for fonts before polling the result. A finished job is still a run until then.
        let tick = |app: &mut VectorcraftApp| crate::testing::part_frame(app, &ctx, Default::default(), |app, ui| app.tick(ui.ctx()));
        let _ = tick(&mut app);
        assert!(!crate::plugin_runs::any_pending(&app));
        let history = &app.session.doc().unwrap().history.undo;
        assert_eq!(history.len(), before + 1, "{}", app.ui.status);
        assert_eq!(history.last().unwrap().label, "Test test.ui.heavy.fonts");
        let _ = tick(&mut app);
        assert!(!app.fonts_changed.load(Ordering::Acquire), "the next frame consumes the change");
        assert_eq!(app.session.doc().unwrap().history.undo.len(), before + 1, "rescanning is not an edit");
    }

    #[test]
    fn a_late_document_font_remeasures_korean_point_type_and_linked_frames() {
        if !crate::testing::in_own_process("app::fonts::tests::a_late_document_font_remeasures_korean_point_type_and_linked_frames") {
            return;
        }

        use craft_geom::kurbo::Shape as _;
        use vectorcraft_text::{FileFontInfo, FileGlyph, FontDb, build_file_font};

        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.run("file.new", json!({"width": 800, "height": 600})).unwrap();
        let family = "Late Hangul Reflow 12677";
        let fonts = FontDb::global();
        assert!(fonts.styles(family).is_empty(), "the named face is unavailable when type is created");
        let point = app.run("text.create", json!({"x": 10, "y": 200, "text": "한한한", "font": family, "size": 12})).unwrap()["id"].as_u64().unwrap();
        let story = "한 ".repeat(48);
        let first = app
            .run(
                "text.create",
                json!({"x": 10, "y": 10, "text": story, "font": family, "size": 12, "area": {"width": 120, "height": 36, "fit": "none"}}),
            )
            .unwrap()["id"]
            .as_u64()
            .unwrap();
        let last = app.run("text.thread.add", json!({"from": first, "rect": [300, 10, 150, 500]})).unwrap()["id"].as_u64().unwrap();
        let point_width =
            |app: &VectorcraftApp| app.session.doc().unwrap().doc.node(vectorcraft_doc::NodeId(point)).unwrap().geometric_bounds().unwrap().width();
        let object_range = |app: &mut VectorcraftApp, id| app.run("text.getRange", json!({"id": id})).unwrap();
        let width_before = point_width(&app);
        let point_range = object_range(&mut app, point);
        let first_range = object_range(&mut app, first);
        let last_range = object_range(&mut app, last);
        assert_eq!(point_range["runs"][0]["style"]["font_family"], family);
        assert_eq!(first_range["runs"][0]["style"]["font_family"], family);
        let first_before = first_range["text"].as_str().unwrap();
        let last_before = last_range["text"].as_str().unwrap();
        assert!(!first_before.is_empty() && !last_before.is_empty(), "the story already spans both frames");
        assert_eq!(format!("{first_before}{last_before}"), story);

        let info = FileFontInfo {
            family: family.into(),
            style: "Regular".into(),
            postscript: "LateHangulReflow12677-Regular".into(),
            ascent: 800.0,
            descent: -200.0,
            ..Default::default()
        };
        let glyphs = [FileGlyph { ch: '한', outline: craft_geom::Rect::new(0.0, 0.0, 2000.0, 700.0).to_path(0.1), advance: 2200.0 }];
        assert_eq!(fonts.add_font(build_file_font(&info, &glyphs).unwrap()), 1);
        assert_eq!(point_width(&app), width_before);

        app.note_document_fonts_changed();
        app.follow_fonts();

        assert!(point_width(&app) > width_before, "point type takes up the wider face");
        let first_range = object_range(&mut app, first);
        let last_range = object_range(&mut app, last);
        let first_after = first_range["text"].as_str().unwrap();
        let last_after = last_range["text"].as_str().unwrap();
        assert!(first_after.len() < first_before.len(), "some text flows from the first frame into the second");
        assert!(last_after.len() > last_before.len(), "the second frame takes up the overflow");
        assert_eq!(format!("{first_after}{last_after}"), story, "reflow preserves the whole story");
    }

    #[test]
    fn font_folder_warnings_show_once_as_they_arrive() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let mut warnings = ["First font folder warning", "Second font folder warning"].map(str::to_owned).to_vec();
        app.report_font_folder_warnings(warnings.clone());
        assert_eq!(app.ui.status, "First font folder warning (+1)");
        assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), warnings.clone())));

        let sets = app.ui.status_sets;
        app.report_font_folder_warnings(warnings.clone());
        assert_eq!(app.ui.status_sets, sets);

        let later = "Third font folder warning";
        warnings.push(later.to_owned());
        app.report_font_folder_warnings(warnings);
        assert_eq!(app.ui.status, later);
        assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), vec![later.to_owned()])));
    }

    /// The warnings of a save shown when a font folder warning arrives stay in the hover after it, and a print failure
    /// among them keeps its place in the list.
    #[test]
    fn a_font_folder_warning_keeps_the_notes_of_the_save_shown_before_it() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let saved = ["One gradient was changed", "Printing from a script failed: offline"].map(str::to_owned);
        crate::io::save::show_with_notes(&mut app, "Saved art.svg".into(), saved.to_vec());
        app.ui.script_print_failure_notes = vec![(1, 1)];

        let warning = "A font folder warning".to_owned();
        app.report_font_folder_warnings(vec![warning.clone()]);
        assert_eq!(app.ui.status, warning);
        let [first, second] = saved;
        assert_eq!(app.ui.status_notes, Some((warning.clone(), vec![warning, first, second])));
        assert_eq!(app.ui.script_print_failure_notes, [(1, 2)]);
    }

    /// Startup script notes that stay after a font folder warning are translated as before it: the script's name in them
    /// stays as it is.
    #[test]
    fn a_font_folder_warning_keeps_the_script_names_of_the_startup_notes() {
        use crate::i18n::{Lang, LangExt as _, message};

        let swedish = Lang::from_code("sv").expect("Swedish is bundled");
        let translated = |app: &VectorcraftApp| -> Vec<String> {
            let (_, notes) = app.ui.status_notes.as_ref().expect("the status bar has notes");
            let text = |i: usize| app.ui.status_startup_note_text.get(i).and_then(Option::as_ref);
            notes.iter().enumerate().map(|(i, note)| text(i).map_or_else(|| message(swedish, note), |text| text.localized(swedish, note))).collect()
        };
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let failed = serde_json::json!({"name": "script file read refused: demo.js", "error": "line 1, column 1: SyntaxError (syntax)"});
        crate::script_runs::reply_notes(&mut app, &serde_json::json!({"failed": [failed], "truncated": true}));
        let before = translated(&app);
        assert_eq!(before.len(), 2);
        assert_ne!(before[0], message(swedish, &app.ui.status), "the name is not translated");

        let warning = "A font folder warning";
        app.report_font_folder_warnings(vec![warning.to_owned()]);
        let kept: Vec<bool> = app.ui.status_startup_note_text.iter().map(Option::is_some).collect();
        assert_eq!(kept, [false, true, false]);
        assert_eq!(translated(&app), [vec![message(swedish, warning)], before].concat());
    }
}
