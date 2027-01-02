//! Missing Fonts' Use for This Document: the fonts in the Fonts folder next to the document, used
//! from there while the document is open (`text.useDocumentFonts`). It is offered when the folder
//! can be searched and the last completed search did not cover the current folder, missing fonts,
//! or versions. The files are read off the UI thread.
//!
//! Fields: `canUseForDocument` (read only: the button is there) and `useForDocument` (set it to true
//! and confirm for the button).

use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use craft::ui::buttons::Button;
use craft::ui::contract::{Props as _, Show as _, clicked};
use craft::ui::dialog::FieldRefusal;
use egui::Ui;
use serde_json::{Value, json};
use vectorcraft_engine::DocState;
use vectorcraft_engine::cmd::documentfonts::{self, Found, Search};
use vectorcraft_engine::file_access::ScopeHandle;

use super::POLL;
use crate::VectorcraftApp;

const READING: &str = "Reading the fonts next to the document…";
/// The refusal of `useForDocument` when [`Part::offered`] is false.
pub(super) const NOT_OFFERED: &str = "there is no Fonts folder next to the document that wasn't looked in already";

/// What the dialog shows and edits for Use for This Document.
#[derive(Clone, Default)]
pub(super) struct Part {
    /// The document's Fonts folder can be searched for its missing fonts or versions.
    pub offered: bool,
    /// The file access scope of the automation request.
    pub asked: Option<ScopeHandle>,
}

impl Part {
    /// Offer the action when the current folder, fonts, or versions still need a search.
    pub fn of(st: &DocState) -> Self {
        Self { offered: documentfonts::can_search_current_folder(st), asked: None }
    }

    /// Add its fields to the dialog's `fields`.
    pub fn json(&self, fields: &mut Value) {
        fields["canUseForDocument"] = json!(self.offered);
        if self.asked.is_some() {
            fields["useForDocument"] = json!(true);
        }
    }

    /// Set `useForDocument`; `None` for another field.
    pub fn set(&mut self, field: &str, value: &Value) -> Option<Result<(), String>> {
        match (field, value) {
            ("useForDocument", Value::Bool(true)) if !self.offered => Some(Err(NOT_OFFERED.into())),
            ("useForDocument", Value::Bool(on)) => {
                self.asked = (*on).then(ScopeHandle::capture);
                Some(Ok(()))
            }
            ("useForDocument", _) => Some(Err(FieldRefusal::Rejects(value).message(field))),
            _ => None,
        }
    }

    /// The button, where it is offered → whether it was clicked.
    pub fn button(&self, ui: &mut Ui, enabled: bool) -> bool {
        self.offered
            && clicked(
                &Button::new(tl!("Use for This Document"))
                    .id_salt("beside")
                    .enabled(enabled)
                    .tooltip(tl!("Use the fonts in the Fonts folder next to the document while it is open. Nothing is copied or installed."))
                    .show(ui),
            )
    }
}

/// The fonts of a document being read off the UI thread.
pub(crate) struct Reading {
    /// The uid of the document.
    uid: u64,
    /// The document's revert count when the read started.
    reverts: u64,
    /// The status bar's update count when this read set its message.
    status_sets: u64,
    search: Arc<Search>,
    scope: ScopeHandle,
    done: Receiver<Result<Found, String>>,
    /// What the read gave, once it ended: kept while the fonts wait.
    pub(super) found: Option<Result<Found, String>>,
}

/// Check that the document's Fonts folder can be read in the current scope.
pub(super) fn check_folder(app: &VectorcraftApp, uid: u64) -> Result<(), String> {
    let st = app.session.documents().iter().find(|d| d.uid == uid).ok_or("that document is no longer open")?;
    documentfonts::folder_for(st).map(|_| ()).ok_or_else(|| "there is no readable Fonts folder next to the document".into())
}

/// Read the fonts the document `uid` lacks from the Fonts folder next to it, on a job of its own;
/// [`finish`] uses them.
pub(super) fn start(app: &mut VectorcraftApp, uid: u64) -> Result<(), String> {
    let scope = ScopeHandle::capture();
    let st = app.session.documents().iter().find(|d| d.uid == uid).ok_or("that document is no longer open")?;
    let search = Search::of(st, app.session.search_rules.clone()).ok_or("there is no Fonts folder next to the document")?;
    let reverts = st.reverts;
    read(app, uid, reverts, search, scope);
    Ok(())
}

fn read(app: &mut VectorcraftApp, uid: u64, reverts: u64, search: Search, scope: ScopeHandle) {
    let search = Arc::new(search);
    let job_search = Arc::clone(&search);
    let (tx, done) = channel();
    // The read and any retry use the same automation roots.
    let job_scope = scope.clone();
    let ctx = app.ui_ctx.clone();
    app.jobs().spawn(
        "vectorcraft-document-fonts",
        Box::new(move || {
            let read = job_scope.run(|| vectorcraft_engine::guard::catch_panic(|| job_search.read()));
            // The app may have quit meanwhile: nothing to hand it to.
            let _ = tx.send(read.map_err(|msg| format!("internal error: {msg} (please report this bug)")));
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        }),
    );
    app.status(READING);
    app.document_fonts.push(Reading { uid, reverts, status_sets: app.ui.status_sets, search, scope, done, found: None });
}

/// Apply completed font reads and return the UIDs of the open documents whose reads finished.
/// The caller uses them to refresh the open dialog and queue documents that may still need one.
/// Keep results that arrive while [`VectorcraftApp::fonts_held`] is true.
pub(super) fn finish(app: &mut VectorcraftApp) -> Vec<u64> {
    for reading in &mut app.document_fonts {
        if reading.found.is_none() {
            reading.found = match reading.done.try_recv() {
                Ok(found) => Some(found),
                Err(TryRecvError::Empty) => None,
                Err(TryRecvError::Disconnected) => Some(Err("the document's fonts couldn't be read".into())),
            };
        }
    }
    let mut finished = vec![];
    if app.fonts_held() {
        if let Some(ctx) = app.ui_ctx.as_ref().filter(|_| !app.document_fonts.is_empty()) {
            ctx.request_repaint_after(POLL);
        }
        return finished;
    }
    for reading in std::mem::take(&mut app.document_fonts) {
        let Some(found) = reading.found else {
            app.document_fonts.push(reading);
            continue;
        };
        let st = match app.session.documents().iter().find(|d| d.uid == reading.uid) {
            Some(st) if st.reverts == reading.reverts => st,
            st => {
                if st.is_some() {
                    finished.push(reading.uid);
                }
                if app.ui.status_sets == reading.status_sets && app.ui.status == READING {
                    app.status("");
                }
                continue;
            }
        };
        let Some(search) = reading.scope.clone().run(|| Search::of(st, app.session.search_rules.clone())) else {
            app.status("There is no Fonts folder next to the document");
            finished.push(reading.uid);
            continue;
        };
        if !reading.search.same_target(&search) {
            read(app, reading.uid, reading.reverts, search, reading.scope);
            continue;
        }
        match found.and_then(|found| reading.scope.run(|| documentfonts::apply(&mut app.session, reading.uid, found).map_err(|e| e.to_string()))) {
            Ok(r) => status(app, &r),
            Err(e) => app.status(e),
        }
        finished.push(reading.uid);
    }
    if !finished.is_empty()
        && let Some(ctx) = &app.ui_ctx
    {
        ctx.request_repaint();
    }
    finished
}

/// Show the reflow warning, how many fonts are used, and the first note with the note count.
/// Keep every note for the status bar's hover.
fn status(app: &mut VectorcraftApp, r: &Value) {
    let used = r["fonts"].as_array().map_or(0, Vec::len);
    let text = if used == 0 {
        "No matching fonts were found next to the document".to_string()
    } else {
        crate::i18n::msg_n(
            used as u64,
            "{n} font next to the document is used while it is open",
            "{n} fonts next to the document are used while it is open",
            &[],
        )
    };
    let notes: Vec<String> = r["notes"].as_array().into_iter().flatten().filter_map(Value::as_str).map(str::to_string).collect();
    let status = match notes.first() {
        Some(first) => {
            crate::i18n::msg_n(notes.len() as u64, "{text}; {n} note: {first}", "{text}; {n} notes: {first}", &[("text", &text), ("first", first)])
        }
        None => text,
    };
    let status = match r["warning"].as_str().filter(|w| !w.is_empty()) {
        Some(warning) => format!("{} {status}", crate::i18n::message(crate::i18n::current(), warning)),
        None => status,
    };
    crate::io::show_with_notes(app, status, notes);
}

#[cfg(test)]
mod tests;
