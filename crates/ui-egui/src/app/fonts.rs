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
            let (ctx, changed) = (ctx.clone(), std::sync::Arc::clone(&self.fonts_changed));
            let watch = vectorcraft_text::FontDb::global().catalog().watch(crate::state::FONT_INSTALL_POLL, move |_| {
                changed.store(true, std::sync::atomic::Ordering::Release);
                ctx.request_repaint();
            });
            self.font_watch = Some(watch);
        }
        #[cfg(target_arch = "wasm32")]
        let _ = ctx;
    }

    /// Once per frame, and before each document check that `ui.pdfSummary.save` runs: when the watch ([`Self::watch_fonts`]) found fonts installed or removed since the last look,
    /// or the Fonts panel scanned them after an install or a removal,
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
        if self.fonts_changed.swap(false, Ordering::AcqRel) {
            let journaled = self.session.journal.len();
            // A failure shows in the status bar, as the menu item's does.
            let scanned = self.run("text.rescanFonts", json!({})).is_ok();
            self.session.take_back_journaled(journaled, "text.rescanFonts");
            #[cfg(not(target_arch = "wasm32"))]
            if scanned {
                self.fonts_panel.command_scanned();
            }
            #[cfg(target_arch = "wasm32")]
            let _ = scanned;
        }
    }

    /// Shows the font folder warnings this window has not shown yet in the status bar, once each
    /// ([`Self::show_background_warnings`]). `warnings` is the whole list,
    /// [`vectorcraft_text::font_folder_warnings`], whose earlier entries were shown before.
    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn report_font_folder_warnings(&mut self, mut warnings: Vec<String>) {
        let count = warnings.len();
        if count > self.font_folder_warnings_shown {
            drop(warnings.drain(..self.font_folder_warnings_shown));
            self.show_background_warnings(warnings);
            self.font_folder_warnings_shown = count;
        }
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::sync::atomic::Ordering;

    use super::{VectorcraftApp, json};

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
}
