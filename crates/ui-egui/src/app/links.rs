use std::sync::atomic::Ordering;

#[cfg(not(target_arch = "wasm32"))]
use super::dialogs;
use craft::ui::runtime::windows::WindowHost;

use super::{VectorcraftApp, browsable_url};

impl VectorcraftApp {
    /// Open a link in the browser (Help → Discord, website, GitHub…).
    pub fn open_url(&mut self, url: &str) {
        self.status(format!("Opened {url}"));
        self.queue_url(url);
    }

    /// Opens `url` in the browser at the next frame and leaves the message of the status bar as it is.
    pub(crate) fn queue_url(&mut self, url: &str) {
        self.pending_url = Some(url.to_string());
        // The next frame's tick opens it: one asked for in a frame needs another.
        if let Some(ctx) = &self.ui_ctx {
            ctx.request_repaint();
        }
    }

    /// Open the URL [`Self::open_url`] or [`Self::queue_url`] asked for: a `file:` URL with the host's
    /// [`Services::open_file_url`](crate::Services::open_file_url) when it has one, any other URL
    /// (and a `file:` URL without that service) as egui's `OpenUrl` in a new tab. The status bar
    /// shows the error of that service, and its hover keeps the notes of the message shown until now.
    pub(crate) fn open_pending_url(&mut self, ctx: &egui::Context, url: String) {
        let file = url.split_once(':').is_some_and(|(scheme, _)| scheme.eq_ignore_ascii_case("file"));
        if file && let Some(result) = self.open_written_url(&url) {
            if let Err(error) = result {
                log::warn!("could not open {url:?}: {error}");
                self.show_background_warnings(vec![error], true);
            }
            return;
        }
        ctx.open_url(egui::OpenUrl::new_tab(url));
    }

    /// Opens `url`, the `file:` URL of a file that the app wrote, in the browser at once and returns the answer of the
    /// host ([`Services::open_file_url`](crate::Services::open_file_url)). Returns `None` when the host has no such service.
    pub(crate) fn open_written_url(&mut self, url: &str) -> Option<Result<(), String>> {
        self.services.open_file_url.as_mut().map(|open| open(url))
    }

    /// Runs `failed` when the system reports an error for the file that the host has just handed to it
    /// ([`Services::launches`](crate::Services::launches)). The status bar shows the error that `failed` returns.
    pub(crate) fn when_launch_fails(&mut self, failed: impl FnOnce(&mut Self, String) -> Option<String> + 'static) {
        if let Some(launches) = &self.services.launches {
            self.launch_failed.insert(launches.count.load(Ordering::Relaxed), Box::new(failed));
        }
    }

    /// Takes what the system has reported since the last frame about the files and links that the host handed to it
    /// ([`Services::launches`](crate::Services::launches)). An error goes to what [`Self::when_launch_fails`] kept for
    /// that file, and the status bar shows all errors together ([`Self::show_background_warnings`]).
    pub(crate) fn report_launches(&mut self) {
        let mut errors = Vec::new();
        while let Some(end) = self.services.launches.as_ref().and_then(|launches| launches.ended.try_recv().ok()) {
            let failed = self.launch_failed.remove(&end.launch);
            let Some(error) = end.error else { continue };
            log::warn!("{error}");
            match failed {
                Some(failed) => errors.extend(failed(self, error)),
                None => errors.push(error),
            }
        }
        self.show_background_warnings(errors, true);
    }

    /// Open `url`, which came from a document (an object's URL attribute), in the browser:
    /// [`browsable_url`]s only.
    pub(crate) fn open_document_url(&mut self, url: &str) -> Result<(), String> {
        browsable_url(url)?;
        self.open_url(url);
        Ok(())
    }

    /// Refuse UI command `id`, which hands something to another app, when automation sent it (a
    /// control or MCP request, or a frame of synthetic input): the automation roots don't confine
    /// what that app does.
    pub(crate) fn refuse_automation(&self, id: &str) -> Result<(), String> {
        if self.automation_is_acting() {
            return Err(format!("{id} opens another app: only the person at the keyboard can run it"));
        }
        Ok(())
    }

    /// Did automation send what is being handled now: a control or MCP request, or a pass that
    /// carries injected input?
    pub(crate) fn automation_is_acting(&self) -> bool {
        self.ui.answering_control || self.ui_ctx.as_ref().is_some_and(|ctx| WindowHost::of(ctx).injected_pass())
    }

    /// Did automation ask for what is being handled now: [`Self::automation_is_acting`], or the
    /// answer of a file dialog that automation opened ([`crate::file_asks::as_automated`]), even when a
    /// person picked the file in it?
    pub(crate) fn automation_asked(&self) -> bool {
        self.automation_is_acting() || self.file_asks.automated()
    }

    /// Run a Help link command and open the URL it returns.
    pub fn open_link(&mut self, id: &str) {
        if let Ok(v) = self.run(id, serde_json::json!({}))
            && let Some(u) = v["url"].as_str()
        {
            let u = u.to_string();
            self.open_url(&u);
        }
    }

    /// Linked files another app changed while their document is open: every two seconds, and as
    /// soon as the window comes back to the front, stamp the active document's linked files on a
    /// worker thread and act on the changed ones as Preferences › File Handling › Update Links
    /// says ([`vectorcraft_engine::link_watch`]). Completed scans wait and no new scan starts while a dialog or popup is
    /// open, so an Ask When Modified question never replaces another confirmation. A panel in an icon column's flyout
    /// does not count ([`Self::dialog_has_keys`]). The files to read again are read off the UI thread
    /// ([`crate::placing::update_changed`]), and no new scan of their document starts until its objects show them.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn tick_link_updates(&mut self, ctx: &egui::Context, now: f64) {
        use vectorcraft_engine::link_watch::LinkLook;
        // A scan can finish after another confirmation opens. Keep its result until that dialog or popup closes.
        if self.dialog_has_keys() {
            return;
        }
        match self.session.poll_link_look() {
            Some(LinkLook::Done(found)) => self.report_link_look(&found),
            Some(LinkLook::Update(changed)) => crate::placing::update_changed(self, changed),
            None => {}
        }
        let (last_key, focus_key) = (egui::Id::unique("linkWatch.lastScan"), egui::Id::unique("linkWatch.focused"));
        let focused = ctx.input(|i| i.focused);
        let was_focused: bool = ctx.data(|d| d.get_temp(focus_key)).unwrap_or(focused);
        ctx.data_mut(|d| d.insert_temp(focus_key, focused));
        // Applying a completed scan can itself open a question.
        if self.dialog_has_keys() || self.session.active().is_none() || crate::placing::updates_changed(self) {
            return;
        }
        let last: f64 = ctx.data(|d| d.get_temp(last_key)).unwrap_or(f64::NEG_INFINITY);
        // The active document as the last look saw it: its uid and revision.
        let (seen_key, doc) = (egui::Id::unique("linkWatch.seen"), self.session.active().map(|d| (d.uid, d.revision)));
        // View › Show Missing Links just turned on: its first scan runs on the worker now, and
        // the canvas repaints from the result (the toggle itself never reads files).
        let due = self.session.missing_link_scan_due() || self.session.link_update_due();
        if now - last >= 2.0 || (focused && !was_focused) || due {
            // Walking the document's links costs a pass over it: only when a look is due.
            // `start_link_scan` starts none for a document without links, which then doesn't
            // wake the app for looks of its own (any frame still looks once one is due).
            ctx.data_mut(|d| d.insert_temp(last_key, now));
            self.session.start_link_scan();
            let links = self.session.link_scan.is_some();
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::unique("linkWatch.links"), links);
                d.insert_temp(seen_key, doc);
            });
        }
        if self.session.link_scan.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(100));
        } else if ctx.data(|d| d.get_temp::<bool>(egui::Id::unique("linkWatch.links"))).unwrap_or(false) {
            ctx.request_repaint_after(std::time::Duration::from_millis(2000));
        } else if ctx.data(|d| d.get_temp::<Option<(u64, u64)>>(seen_key)).is_some_and(|seen| seen != doc) {
            // The document changed (a file placed into one without links) or another came to the
            // front since that look: wake for the next one even if the app sits idle until then,
            // or a file placed and changed meanwhile is first seen after the change, which is then
            // never acted on.
            ctx.request_repaint_after(std::time::Duration::from_secs_f64((last + 2.0 - now).clamp(0.0, 2.0)));
        }
    }

    /// Shows what a look at the linked files found or updated: the counts and the warnings in the status bar,
    /// and the question about the files to ask about.
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn report_link_look(&mut self, r: &serde_json::Value) {
        let n = |k: &str| r[k].as_array().map_or(0, Vec::len);
        if n("updated") > 0 {
            self.status(crate::i18n::msg_n(
                n("updated") as u64,
                "Updated {n} linked file changed on disk",
                "Updated {n} linked files changed on disk",
                &[],
            ));
        }
        if n("ask") > 0 {
            dialogs::missing_links::ask_update_changed(self, r["ask"].as_array().cloned().unwrap_or_default());
        }
        if n("modified") > 0 {
            self.status(dialogs::missing_links::changed_on_disk_status(n("modified")));
        }
        self.report_link_scan_warnings(r);
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn report_link_scan_warnings(&mut self, result: &serde_json::Value) {
        self.show_background_warnings(crate::io::save::notes_of(result), false);
    }

    /// Shows `notes`, warnings that background work found, in the status bar: the first, with
    /// " (+N)" for the others, and every one in its hover. The notes of the message shown until now
    /// follow them with `keep_shown`. Otherwise they replace the earlier notes, except the print
    /// failures that pending print batches still track, which follow them.
    pub(super) fn show_background_warnings(&mut self, mut notes: Vec<String>, keep_shown: bool) {
        use crate::io::save::show_with_notes;
        if let Some(first) = notes.first() {
            let status = match notes.len() - 1 {
                0 => first.clone(),
                more => format!("{first} (+{more})"),
            };
            // Pending print batches need the tracked failures and their submission counts.
            // Rebuild indexes after the warnings.
            let (shown, previous) = self.ui.status_notes.take().unwrap_or_default();
            let keep_all = keep_shown && shown == self.ui.status;
            let tracked = std::mem::take(&mut self.ui.script_print_failure_notes);
            let kept: std::collections::BTreeMap<_, _> = if keep_all {
                previous.into_iter().enumerate().collect()
            } else {
                tracked.iter().filter_map(|(_, index)| previous.get(*index).map(|note| (*index, note.clone()))).collect()
            };
            let positions: std::collections::BTreeMap<_, _> = kept
                .into_iter()
                .map(|(old, note)| {
                    let index = notes.len();
                    notes.push(note);
                    (old, index)
                })
                .collect();
            // Keep arrival order for the print callback's oldest-failure eviction.
            let tracked = tracked.into_iter().filter_map(|(id, index)| positions.get(&index).map(|index| (id, *index))).collect();
            // The kept startup notes keep the script names and errors that are shown as they are.
            let mut previous_text = std::mem::take(&mut self.ui.status_startup_note_text);
            let mut startup_text = vec![None; notes.len()];
            for (old, index) in positions {
                startup_text[index] = previous_text.get_mut(old).and_then(Option::take);
            }
            show_with_notes(self, status, notes);
            self.ui.status_startup_note_text = startup_text;
            self.ui.script_print_failure_notes = tracked;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::VectorcraftApp;

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn automatic_link_scan_keeps_every_warning_in_status_notes() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let warnings = ["one.tif: The plate names changed", "two.tif: The plate names changed"];

        app.report_link_scan_warnings(&serde_json::json!({ "warnings": warnings }));

        assert_eq!(app.ui.status, "one.tif: The plate names changed (+1)");
        assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), warnings.map(str::to_owned).to_vec())));
    }

    /// A scan must not consume failures reported after a pending batch was submitted.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn link_scan_warnings_preserve_pending_print_failures_until_a_later_batch() {
        struct Spool;
        impl crate::print::PrintService for Spool {
            fn printers(&mut self) -> Vec<crate::print::Printer> {
                Vec::new()
            }
            fn print(&mut self, _: &crate::print::PrintJob) -> Result<String, String> {
                panic!("jobs use the background submission")
            }
            fn scripts_may_print(&self) -> bool {
                true
            }
            fn shared_print(&self) -> Option<crate::print::SharedPrintFn> {
                Some(std::sync::Arc::new(|_| Ok("Sent".into())))
            }
        }
        let services = crate::Services { print: Some(Box::new(Spool)), write_shared: Some(std::sync::Arc::new(|_, _| Ok(()))), ..Default::default() };
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), services);
        crate::print::send_script_prints(&mut app, Vec::new()).unwrap();
        // These failures arrived after the successful batch was submitted. An unrelated note
        // separates them, so preserving the old indexes cannot accidentally pass this test.
        let failures = ["Printing from a script failed: offline", "Printing from a script failed: stopped"].map(str::to_owned);
        app.ui.script_print_failures = 2;
        app.ui.script_print_failure_notes = vec![(1, 2), (2, 0)];
        app.ui.status_notes = Some(("Earlier".into(), vec![failures[1].clone(), "Old note".into(), failures[0].clone()]));
        let warnings = serde_json::json!({"warnings": ["one.tif: changed", "two.tif: changed"]});
        for _ in 0..2 {
            app.report_link_scan_warnings(&warnings);
            let notes = &app.ui.status_notes.as_ref().unwrap().1;
            assert_eq!(&notes[..2], &["one.tif: changed", "two.tif: changed"]);
            assert_eq!(notes.len(), 4, "repeated scans replace earlier warnings");
            for (id, index) in &app.ui.script_print_failure_notes {
                assert_eq!(notes[*index], failures[*id as usize - 1]);
            }
            assert_eq!(app.ui.script_print_failure_notes.iter().map(|(id, _)| *id).collect::<Vec<_>>(), [1, 2]);
            assert_eq!(&notes[2..], &[failures[1].clone(), failures[0].clone()], "the failure display order stays intact");
        }
        crate::background::wait_all(&mut app);
        assert!(failures.contains(&app.ui.status), "a pending success restores the failure");
        assert_eq!(app.ui.script_print_failure_notes.len(), 2);
        // A batch submitted after those failures can still clear both, keeping the scan notes.
        crate::print::send_script_prints(&mut app, Vec::new()).unwrap();
        crate::background::wait_all(&mut app);
        assert!(app.ui.script_print_failure_notes.is_empty());
        assert_eq!(app.ui.status_notes.as_ref().unwrap().1, ["one.tif: changed", "two.tif: changed"]);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn link_scan_without_warnings_keeps_the_current_status_and_notes() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        app.status("Current");
        app.ui.status_notes = Some((app.ui.status.clone(), vec!["Detail".into()]));
        for result in [serde_json::json!({}), serde_json::json!({"warnings": []}), serde_json::json!({"warnings": [null, 7]})] {
            app.report_link_scan_warnings(&result);
            assert_eq!(app.ui.status, "Current");
            assert_eq!(app.ui.status_notes.as_ref().unwrap().1, ["Detail"]);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn link_scan_warning_discards_missing_failure_slots_and_unrelated_notes() {
        let mut app = VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        for previous in [None, Some(("Earlier".into(), vec!["Old note".into()]))] {
            app.ui.status_notes = previous;
            app.ui.script_print_failure_notes = vec![(1, 3)];
            app.report_link_scan_warnings(&serde_json::json!({"warnings": ["one.tif: changed"]}));
            assert_eq!(app.ui.status, "one.tif: changed");
            assert_eq!(app.ui.status_notes, Some((app.ui.status.clone(), vec!["one.tif: changed".into()])));
            assert!(app.ui.script_print_failure_notes.is_empty());
        }
    }
}
