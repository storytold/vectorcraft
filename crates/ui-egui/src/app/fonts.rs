use serde_json::{Value, json};

use super::VectorcraftApp;

/// The most fonts Type › Recent Fonts lists (Preferences › Type › Number of Recent Fonts).
pub const MAX_RECENT_FONTS: usize = 15;

impl VectorcraftApp {
    /// Type › Recent Fonts: the fonts used last, newest first, as many as Preferences › Type ›
    /// Number of Recent Fonts says.
    pub fn recent_fonts(&self) -> &[String] {
        let n = usize::try_from(self.session.prefs.recent_fonts_count).unwrap_or(MAX_RECENT_FONTS).clamp(1, MAX_RECENT_FONTS);
        self.ui.recent_fonts.get(..n).unwrap_or(&self.ui.recent_fonts)
    }

    /// Puts `font` first in the recent fonts, dropping its earlier entry and anything past [`MAX_RECENT_FONTS`].
    pub(crate) fn note_recent_font(&mut self, font: &str) {
        let r = &mut self.ui.recent_fonts;
        r.retain(|f| !f.eq_ignore_ascii_case(font));
        r.insert(0, font.to_string());
        r.truncate(MAX_RECENT_FONTS);
    }

    /// After the command `id` ran with `params` and answered `reply`: a font it applied, with a font menu, Compare
    /// Fonts or Find Font's Change, becomes the newest recent font when some text, or new type, took it. The steps of
    /// a `command.batch` count in the order they ran, except with `discard: true`, which undoes their edits.
    pub(crate) fn note_applied_font(&mut self, id: &str, params: &Value, reply: &Value) {
        if id == "command.batch" {
            if params["discard"] != true
                && let (Some(steps), Some(results)) = (params["commands"].as_array(), reply["results"].as_array())
            {
                for (step, result) in steps.iter().zip(results) {
                    self.note_applied_font(step["command"].as_str().unwrap_or_default(), &step["params"], result);
                }
            }
            return;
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
        if let Some(font) = applied {
            self.note_recent_font(&font);
        }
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

    /// Once per frame, and before each document check that `ui.pdfSummary.save` runs: when the watch ([`Self::watch_fonts`]) found fonts installed or removed since the last look,
    /// or the Fonts panel scanned them after an install or a removal, or a font was added to the browser session
    /// ([`crate::session_fonts::changes`]),
    /// runs `text.rescanFonts`, so documents and lists take up the fonts it found. It reads no input, so a second pass
    /// of a frame changes nothing. While a script or a plug-in holds the documents, the fonts wait, so the layout stays as it is.
    /// The command is not added to an action being recorded, since nobody chose it.
    // PLAN: contract row ty.S2 keys this on the catalog's generation; that also moves when a document's own fonts are
    // added or removed and when another app in the process rescans, which production's look at the installed fonts
    // never rescanned for, so it is keyed on what the watch found.
    pub(crate) fn follow_fonts(&mut self) {
        use std::sync::atomic::Ordering;

        // Noted before the wait for a script, which can outlast the panel.
        #[cfg(not(target_arch = "wasm32"))]
        if self.fonts_panel.fonts_scanned() {
            self.fonts_changed.store(true, Ordering::Release);
        }
        if self.session.script_running() || self.session.plugin_calls_open() {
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
        app.fonts_changed.store(true, Ordering::Release);

        app.follow_fonts();
        assert!(app.fonts_changed.load(Ordering::Acquire), "the change waits for the script");

        assert!(app.session.script_abandon());
        app.follow_fonts();
        assert!(!app.fonts_changed.load(Ordering::Acquire), "the fonts are read again");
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
