//! The fonts a document opened without (`text.missingFonts`), listed once the missing linked file
//! questions are answered, one document at a time ([`open_next`]), with Find Fonts (Type › Find Font
//! on the first of them, to replace it) and Close. Neither brings the dialog back for that open.
//! Search Fonts Folder (the `Fonts` folder next to the document, as File › Package writes it) and
//! Find in Folder… look for their files (`text.findFontFiles`, on separate threads), and Add Fonts
//! copies the files the user chooses into VectorCraft's own Fonts folder (`text.addFontFiles`).
//! Type › Find Font's Find in Folder… opens it too (`ui.findFontsInFolder`), and so does
//! `ui.missingFontsDialog`.
//!
//! Fields: `document` (the document's uid), `fonts` (`text.missingFonts`'s rows),
//! `fontsNextToDocument` (or empty), `state` (empty, `searching`, `done`, `stopped` or `failed`),
//! `search` (the search's `id`), `folder`, `found` (`text.findFontFiles`'s `fonts`, with the files
//! found), `searched`, `skipped`, `unreadable`, `stopped`, `error`, `chosen` (the files to add; a
//! font's first file is chosen when it is found), `searchFolder` (the folder to search),
//! `discard` (asks for Find Fonts) and `pdfOutlines` (read only: the document is a PDF whose text opened as type, and
//! a line says that it can open with its text as outlines, which keep the shapes of the fonts it
//! embeds, and where the Import PDF Text As preference is).
//!
//! Use for This Document uses the fonts in the folder next to the document from there, while it is
//! open. See `beside` for its fields.
//!
//! On the desktop, Download gets fonts from the internet using the built-in font list. See `download` for its fields.
//!
//! A font that the page or service hosting the app supplies says where it is, with Try Again when it
//! couldn't be loaded. See `host_fonts`.
//!
//! Confirming runs Find Fonts if `discard` is set. Otherwise it handles `download` or `stopDownload`, then
//! `useForDocument`, then `searchFolder`. With none of those requests, confirming adds the chosen files if
//! Add Fonts is enabled. Starting or stopping a download or starting a search keeps the dialog open. The dialog
//! closes if no fonts are missing by the time the download would start.
//!
//! The dialog has no app, so what needs one (a search, a download, Find Font, adding or using the files) is
//! the answer it finishes with; [`open_next`] runs it, and opens the dialog again when it stays open.
// PLAN: assumed `crate::file_asks::Picked::first_path(&self) -> Option<PathBuf>` and `Owner::Document` (files-w5).

use std::collections::{HashMap, HashSet};
use std::time::Duration;

use craft::host::{PickKind, PickRequest, Picked};
use craft::ui::buttons::Button;
use craft::ui::choice::Checkbox;
use craft::ui::contract::{Bind, Props as _, Show as _, ShowContainer as _, clicked};
use craft::ui::dialog::{DialogHost, DialogId, DialogResult, DialogStack, FieldRefusal, StackDialog, dialog_id};
use craft::ui::display::{Shade, Text};
use craft::ui::layout_components::{Row, Stack};
use craft::ui::patterns::form_dialogs::FormDialog;
use craft::ui::runtime::env::Label;
use craft::ui::sections::{DialogRole, FooterButton};
use egui::{Context, Ui};
use serde_json::{Map, Value, json};
use vectorcraft_engine::file_access::{ScopeHandle, check_read};

use crate::VectorcraftApp;
use crate::caches::{FontsKey, MissingFontsCache};
use crate::file_asks::{self, Owner};

mod beside;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) mod download;
#[cfg(target_arch = "wasm32")]
#[path = "missing_fonts/no_download.rs"]
mod download;
mod host_fonts;

pub(crate) use beside::Reading;
pub(crate) use host_fonts::Failures as HostFontFailures;

/// The dialog's key and kind: the fonts a document opened without.
pub const KIND: &str = "missingFonts";

/// The error of a document that misses no font.
const NOTHING_MISSING: &str = "No fonts are missing in this document";

/// How often a running search is looked at.
const POLL: Duration = Duration::from_millis(100);

/// The keys of a search's answer the dialog keeps under `state`.
const PROGRESS_KEYS: [&str; 6] = ["state", "searched", "skipped", "unreadable", "stopped", "error"];

/// What the dialog shows and edits.
#[derive(Clone)]
struct State {
    /// The uid of the document the dialog is about.
    uid: u64,
    /// `text.missingFonts`'s rows.
    fonts: Vec<Value>,
    /// The `Fonts` folder next to the document, or empty.
    next: String,
    /// Whether a folder can be picked here (`file_asks::can`): a property of the build target, so it is read once.
    can_pick: bool,
    /// The id of the search the dialog started.
    search: Option<u64>,
    /// `text.findFontFiles`'s `fonts`, with the files found.
    found: Vec<Value>,
    /// The files to add.
    chosen: Vec<Value>,
    /// The search's `folder` and the keys of [`PROGRESS_KEYS`] its answers set.
    status: Map<String, Value>,
    /// The folder automation asked to search and the request's file access scope.
    search_folder: Option<(String, ScopeHandle)>,
    /// Automation asked for Find Fonts.
    discard: bool,
    /// The document is a PDF read from its PDF content with its text as type, so it can open with
    /// its text as outlines.
    pdf_outlines: bool,
    /// Use for This Document.
    beside: beside::Part,
    /// The fonts that can be downloaded, and their download.
    download: download::Part,
    /// The fonts a host supplies.
    host_fonts: host_fonts::Part,
}

impl State {
    fn new(uid: u64, fonts: Vec<Value>, next: String, can_pick: bool) -> Self {
        State {
            uid,
            fonts,
            next,
            can_pick,
            pdf_outlines: false,
            beside: Default::default(),
            search: None,
            found: Vec::new(),
            chosen: Vec::new(),
            status: Map::new(),
            search_folder: None,
            discard: false,
            download: Default::default(),
            host_fonts: Default::default(),
        }
    }

    /// The search's state: empty, `searching`, `done`, `stopped` or `failed`.
    fn name(&self) -> &str {
        self.status.get("state").and_then(Value::as_str).unwrap_or_default()
    }

    fn searching(&self) -> bool {
        self.name() == "searching"
    }

    fn beside_refusal(&self) -> Option<&'static str> {
        if !self.beside.offered {
            Some(beside::NOT_OFFERED)
        } else if self.download.running() {
            Some("a font download is running; stop it before using the fonts next to the document")
        } else if self.searching() {
            Some("a font folder search is running; stop it before using the fonts next to the document")
        } else {
            None
        }
    }

    /// Can Add Fonts run: files are chosen, no search is still finding more, and no download runs, which
    /// closing the dialog would stop?
    fn can_add(&self) -> bool {
        !self.searching() && !self.download.running() && !self.chosen.is_empty()
    }

    /// The fields automation sees.
    fn json(&self) -> Value {
        let mut f = json!({
            "document": self.uid,
            "fonts": self.fonts,
            "fontsNextToDocument": self.next,
            "state": "",
            "chosen": self.chosen,
            "pdfOutlines": self.pdf_outlines,
        });
        self.beside.json(&mut f);
        if let Some(id) = self.search {
            f["search"] = json!(id);
            f["found"] = json!(self.found);
        }
        for (k, v) in &self.status {
            f[k.as_str()] = v.clone();
        }
        if let Some((folder, _)) = &self.search_folder {
            f["searchFolder"] = json!(folder);
        }
        if self.discard {
            f["discard"] = json!(true);
        }
        self.download.json(&mut f);
        f
    }

    /// Set the field automation names: `searchFolder`, `discard`, `useForDocument`, `chosen` or a download's; the
    /// others are read only.
    fn set(&mut self, field: &str, value: Value) -> Result<(), String> {
        if let Some(set) = self.beside.set(field, &value).or_else(|| self.download.set(field, &value)) {
            return set;
        }
        match (field, &value) {
            ("searchFolder", Value::String(folder)) => {
                self.search_folder = (!folder.is_empty()).then(|| (folder.clone(), ScopeHandle::capture()));
            }
            ("discard", Value::Bool(on)) => self.discard = *on,
            ("chosen", Value::Array(files)) => self.chosen = files.clone(),
            ("searchFolder" | "discard" | "chosen", _) => return Err(FieldRefusal::Rejects(&value).message(field)),
            _ if self.json().get(field).is_some() => return Err(FieldRefusal::ReadOnly.message(field)),
            _ => return Err(FieldRefusal::Unknown.message(field)),
        }
        Ok(())
    }
}

/// What the user chose, which needs the app.
enum Act {
    /// Copy the chosen files into the Fonts folder and close.
    Add,
    /// Type › Find Font on the first missing font; the dialog closes.
    Find,
    /// Search the requested folder, and stay open.
    Search(String, ScopeHandle),
    /// Stop the running search, and stay open.
    Stop,
    /// Ask for a folder to search: the dialog closes, and comes back searching it.
    Pick,
    /// Use the fonts next to the document while it is open: the dialog closes, and comes back once
    /// they are read if fonts are still missing.
    Beside(ScopeHandle),
    /// Ask again for the host's font of this row, and stay open.
    RetryHostFont(Value),
    /// Download fonts, stop doing so, or allow it, and stay open.
    Download(download::Ask),
}

/// How the dialog finished: what to do, and the state to open the dialog again with.
pub(crate) struct Answer {
    act: Act,
    state: State,
}

/// The Missing Fonts dialog on the host.
pub(crate) struct MissingFontsDialog {
    id: DialogId,
    state: State,
}

impl MissingFontsDialog {
    fn new(state: State) -> Self {
        MissingFontsDialog { id: dialog_id(KIND), state }
    }
}

/// Checks an automation confirm before the host takes the dialog's answer.
pub(crate) fn check_confirm(app: &VectorcraftApp, host: &mut DialogHost, params: &Value) -> Result<(), String> {
    let Ok(id) = craft::automation::dialogs::dialog_id(host, params) else { return Ok(()) };
    let Some(dialog) = host.get_mut_by_id::<MissingFontsDialog>(id) else { return Ok(()) };
    if dialog.state.discard {
        return Ok(());
    }
    if dialog.state.download.asked().is_some() {
        return dialog.state.download.check_confirm(app);
    }
    if let Some(scope) = dialog.state.beside.asked.clone() {
        if let Some(reason) = dialog.state.beside_refusal() {
            return Err(reason.into());
        }
        let scope = scope.within_current();
        scope.clone().run(|| beside::check_folder(app, dialog.state.uid))?;
        dialog.state.beside.asked = Some(scope);
    } else if let Some((folder, scope)) = &mut dialog.state.search_folder {
        let confirmed = scope.clone().within_current();
        confirmed.clone().run(|| check_read(folder))?;
        *scope = confirmed;
    }
    Ok(())
}

impl StackDialog for MissingFontsDialog {
    type Result = Answer;

    fn id(&self) -> DialogId {
        self.id
    }

    fn key(&self) -> Option<&str> {
        Some(KIND)
    }

    /// Find Fonts (`discard`): Type › Find Font on the first font the document misses, to replace it;
    /// this Missing Fonts dialog doesn't come back. Otherwise (agents), what the download's fields ask,
    /// and stay open; with `useForDocument`, Use for This Document if offered and no search or download runs; with
    /// `searchFolder`, search that folder, and stay open; else Add Fonts, which needs chosen files.
    fn confirm(&mut self, _: &Context) -> Option<Answer> {
        let state = &self.state;
        let act = if state.discard {
            Act::Find
        } else if let Some(ask) = state.download.asked() {
            Act::Download(ask)
        } else if let Some(scope) = &state.beside.asked {
            if state.beside_refusal().is_some() {
                return None;
            }
            Act::Beside(scope.clone())
        } else if let Some((folder, scope)) = &state.search_folder {
            Act::Search(folder.clone(), scope.clone())
        } else if state.can_add() {
            Act::Add
        } else {
            return None;
        };
        Some(Answer { act, state: state.clone() })
    }

    fn json_fields(&self) -> Option<Value> {
        Some(self.state.json())
    }

    fn set_json_field(&mut self, _: &Context, field: &str, value: Value) -> Result<(), String> {
        self.state.set(field, value)
    }

    /// A refused batch leaves the dialog as it was, the fields absent while unset and the file access
    /// scopes of earlier requests included.
    fn set_json_fields(&mut self, _: &Context, fields: &[(String, Value)]) -> Result<(), String> {
        let before = self.state.clone();
        let set = fields.iter().try_for_each(|(field, value)| self.state.set(field, value.clone()));
        if set.is_err() {
            self.state = before;
        }
        set
    }

    fn show(&mut self, ui: &mut Ui, _: &DialogStack) -> Option<DialogResult<Answer>> {
        let searching = self.state.searching();
        let can_add = self.state.can_add();
        let can_use_beside = self.state.beside_refusal().is_none();
        let downloading = self.state.download.running();
        let state_name = self.state.name().to_string();
        let lines = progress(&self.state.status);
        let any_found = self.state.found.iter().any(|f| f["files"].as_array().is_some_and(|files| !files.is_empty()));
        let mut act = None;
        let MissingFontsDialog { state, .. } = &mut *self;
        let State { fonts, next, found, chosen, can_pick, pdf_outlines, beside, download, .. } = state;
        let shown = FormDialog::new(tl!("Missing Fonts"), Bind::bound(chosen))
            .ok_label(tl!("Add Fonts"))
            .cancel_label(tl!("Close"))
            .ok_enabled(can_add)
            .extra_buttons([FooterButton::new(tl!("Find Fonts"), DialogRole::Other).stays_open(true)])
            .show(ui, |ui, _, chosen| {
                Stack::new().show(ui, |ui, _| {
                    Text::new(tl!("These fonts aren't available. Their text shows in another font.")).shade(Shade::Muted).show(ui);
                    if *pdf_outlines {
                        Text::new(tl!(
                            "This PDF can also open with its text as outlines, which keep the shapes of the fonts it embeds (Preferences › File Handling › Import PDF Text As)."
                        ))
                        .shade(Shade::Muted)
                        .show(ui);
                    }
                    if let Some(ask) = download::consent(ui, download) {
                        act = Some(Act::Download(ask));
                    }
                    let (found, before, downloads) = (FoundFiles::new(found), chosen.clone(), download.rows());
                    let mut checked: HashSet<&Value> = before.iter().collect();
                    let mut wanted = None;
                    for f in fonts.iter() {
                        let (note, tone) = crate::find_font::font_note(f);
                        let (family, style) = (f["family"].as_str().unwrap_or_default(), f["style"].as_str().unwrap_or_default());
                        Text::new(format!("{family} {style}{note}")).tone(tone).show(ui);
                        if host_fonts::row(ui, f) {
                            act = Some(Act::RetryHostFont(f.clone()));
                        }
                        let files = found.of(f);
                        for file in files {
                            let path = file.as_str().unwrap_or_default();
                            let label = std::path::Path::new(path).file_name().map_or_else(|| path.to_string(), |n| n.to_string_lossy().into_owned());
                            let was = checked.contains(file);
                            let mut on = was;
                            // One file can hold several of the fonts, and is then listed under each.
                            Checkbox::new(Bind::bound(&mut on)).label(label).id_salt((family, style, path)).show(ui);
                            if on != was {
                                choose(chosen, &mut checked, file, on);
                            }
                            Text::new(path.to_string()).shade(Shade::Muted).show(ui);
                        }
                        // A failed search (a folder it refuses) didn't look: the progress lines say why.
                        if files.is_empty() && !state_name.is_empty() && state_name != "failed" {
                            let note = if searching { tl!("Searching…") } else { tl!("Not found") };
                            Text::new(note).shade(Shade::Muted).show(ui);
                        }
                        if let Some(font) = download::row(ui, &downloads, f) {
                            wanted = Some(font);
                        }
                    }
                    if let Some(ask) = download.want(ui, wanted) {
                        act = Some(Act::Download(ask));
                    }
                    if let Some(ask) = download::foot(ui, download) {
                        act = Some(Act::Download(ask));
                    }
                    Row::new().show(ui, |ui, _| {
                        if beside.button(ui, can_use_beside) {
                            act = Some(Act::Beside(ScopeHandle::capture()));
                        }
                        if !next.is_empty()
                            && clicked(&Button::new(tl!("Search Fonts Folder")).id_salt("next").enabled(!searching).tooltip(next.clone()).show(ui))
                        {
                            act = Some(Act::Search(next.clone(), ScopeHandle::capture()));
                        }
                        // The app asks for the folder, as Type › Find Font's Find in Folder… does. The dialog closes
                        // for it, which would stop a download.
                        if *can_pick && clicked(&Button::new(tl!("Find in Folder…")).id_salt("pick").enabled(!searching && !downloading).show(ui)) {
                            act = Some(Act::Pick);
                        }
                        if searching && clicked(&Button::new(tl!("Stop")).id_salt("stop").show(ui)) {
                            act = Some(Act::Stop);
                        }
                    });
                    for line in &lines {
                        Text::new(line.clone()).shade(Shade::Muted).show(ui);
                    }
                    // Once files are found: what copying them means.
                    if any_found {
                        Text::new(tl!("Copy only fonts you own or are licensed to install.")).shade(Shade::Muted).show(ui);
                        if let Some(dir) = vectorcraft_text::app_font_dir() {
                            let text = crate::i18n::fmt(tl!("VectorCraft copies the fonts to {folder}."), &[("folder", &dir.to_string_lossy())]);
                            Text::new(text).shade(Shade::Muted).show(ui);
                        }
                    }
                });
                true
            });
        // Footer buttons: OK is Add Fonts; the extra button follows Reset/Cancel.
        if shown.accepted.is_some() {
            act = Some(Act::Add);
        } else if shown.picked == Some(2) {
            act = Some(Act::Find);
        }
        let closed = act.is_none() && shown.closed.is_some();
        match act {
            Some(act) => Some(DialogResult::Ok(Answer { act, state: self.state.clone() })),
            None if closed => Some(DialogResult::Cancel),
            None => None,
        }
    }
}

/// After a document opened (`document.open`'s result `r`): its Missing Fonts dialog waits for no other
/// dialog to be open ([`open_next`]). On the web the status line shows how many fonts are missing
/// instead, unless it shows the open's notes, and follows the fonts that arrive ([`follow_notice`]);
/// the dialog opens when one of them is a host's font that couldn't be loaded.
pub fn after_open(app: &mut VectorcraftApp, r: &Value) {
    after_open_for(app, r, cfg!(target_arch = "wasm32"));
}

fn after_open_for(app: &mut VectorcraftApp, r: &Value, web: bool) {
    let Some(st) = app.session.active() else { return };
    let uid = st.uid;
    if web {
        // Read first: fonts that arrive meanwhile are counted again by the next frame.
        let generation = vectorcraft_text::FontDb::global().generation();
        let missing = vectorcraft_engine::cmd::fontfiles::missing_fonts(&st.doc);
        // A host's font that failed before asks as one that fails from now on does.
        if missing.iter().any(|f| f.host == Some(vectorcraft_text::HostFaceState::Failed)) && !app.ui.pending_fonts.contains(&uid) {
            app.ui.pending_fonts.push(uid);
        }
        let n = missing.len();
        if n > 0 && r["warnings"].as_array().is_none_or(Vec::is_empty) {
            show_notice(app, uid, n, generation);
        }
        return;
    }
    if !app.ui.pending_fonts.contains(&uid) {
        app.ui.pending_fonts.push(uid);
    }
}

/// [`after_open`] of the active document as the web build runs it.
#[cfg(test)]
pub(crate) fn after_open_on_web(app: &mut VectorcraftApp) {
    after_open_for(app, &Value::Null, true);
}

/// The web's line about the fonts a document misses, as the status bar shows it.
pub(crate) struct Notice {
    /// The uid of the document.
    uid: u64,
    text: String,
    status_sets: u64,
    /// The generation of the fonts the line counts.
    generation: u64,
}

/// Says in the status line that `n` fonts of the document `uid` are missing among the fonts of `generation`.
fn show_notice(app: &mut VectorcraftApp, uid: u64, n: usize, generation: u64) {
    let text = crate::i18n::msg_n(
        n as u64,
        "{n} font isn't available here: its text shows in another font",
        "{n} fonts aren't available here: their text shows in another font",
        &[],
    );
    app.status(text.clone());
    app.missing_fonts_notice = Some(Notice { uid, text, status_sets: app.ui.status_sets, generation });
}

/// Clears the notice when its document closes. While the document is open and the notice is still
/// showing, counts missing fonts again only after the font generation changes.
pub(crate) fn follow_notice(app: &mut VectorcraftApp) {
    host_fonts::follow_notice(app);
    let Some(notice) = &app.missing_fonts_notice else { return };
    if notice.status_sets != app.ui.status_sets || notice.text != app.ui.status {
        app.missing_fonts_notice = None;
        return;
    }
    let uid = notice.uid;
    let Some(doc) = app.session.documents().iter().find(|st| st.uid == uid) else {
        app.missing_fonts_notice = None;
        app.status("");
        return;
    };
    let generation = vectorcraft_text::FontDb::global().generation();
    if notice.generation == generation {
        return;
    }
    match vectorcraft_engine::cmd::fontfiles::missing_fonts(&doc.doc).len() {
        0 => {
            app.missing_fonts_notice = None;
            app.status("");
        }
        n => show_notice(app, uid, n, generation),
    }
}

/// The queued documents that can be asked about now: those of which it is known which fonts are
/// missing, that is, the installed fonts' first scan has ended and the document's font names have
/// been looked up in it ([`vectorcraft_doc::Document::unresolved_fonts`]). None while typing, a drag
/// or a tool's edit is under way, which a dialog would cut into.
fn askable(app: &VectorcraftApp) -> Vec<u64> {
    let queued = &app.ui.pending_fonts;
    if queued.is_empty()
        || app.session.active().is_some_and(|st| st.interaction.is_some())
        || app.session.tool_busy()
        || vectorcraft_text::FontDb::global().answers_without_installed()
    {
        return vec![];
    }
    let unresolved = |uid: u64| app.session.documents().iter().any(|st| st.uid == uid && !st.doc.unresolved_fonts.is_empty());
    queued.iter().copied().filter(|uid| !unresolved(*uid)).collect()
}

/// Whether a Missing Fonts question waits to open or its answer waits for the frame's pump. A
/// question that can't be asked yet ([`askable`]) holds nothing up.
pub(crate) fn waiting(app: &mut VectorcraftApp) -> bool {
    let context = app.ui_ctx.as_ref().map(crate::graphics::context_tag);
    if app.ui.pending_font_answer.is_some() && app.ui.pending_font_answer == context {
        return true;
    }
    askable(app).into_iter().any(|uid| missing_rows(app, uid).is_some_and(|fonts| !fonts.is_empty()))
}

/// Whether Missing Fonts is the top dialog and an ended download with fonts or a completed document
/// font read is waiting to be applied.
/// Plug-in results can then be applied while the dialog is open ([`crate::plugin_runs::poll`]). The dialog
/// refreshes its rows after the fonts are applied so it reflects changes from those results.
pub(crate) fn fonts_wait_for_runs(app: &VectorcraftApp) -> bool {
    if download::ended(app) != Some(true) && !app.document_fonts.iter().any(|reading| reading.found.is_some()) {
        return false;
    }
    app.dialogs().is_some_and(|dialogs| dialogs.with(|host| host.openings().last().is_some_and(|dialog| dialog.id == dialog_id(KIND))))
}

/// The Missing Fonts dialog of the open document `uid`, when fonts it uses aren't available.
fn dialog_for(app: &mut VectorcraftApp, uid: u64) -> Option<MissingFontsDialog> {
    let fonts = missing_rows(app, uid).filter(|f| !f.is_empty())?.to_vec();
    let st = app.session.documents().iter().find(|d| d.uid == uid)?;
    let next = vectorcraft_engine::cmd::fontfiles::fonts_next_to_document(st, app.session.search_rules.as_ref()).unwrap_or_default();
    // A PDF read from its PDF content with its text as type can open with its text as outlines.
    let pdf_outlines = st.opened_from_pdf_content && st.opened_text_as == vectorcraft_pdf::TextAs::Text;
    let beside = beside::Part::of(st);
    let mut state = State::new(uid, fonts, next, file_asks::can(app, PickKind::Folder));
    state.pdf_outlines = pdf_outlines;
    state.beside = beside;
    Some(MissingFontsDialog::new(state))
}

#[cfg(test)]
thread_local! {
    /// How many times [`missing_rows`] worked out a document's missing fonts.
    static ROW_SCANS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// What the rows of the document `st` are worked out from: its content, the fonts and where the
/// fonts a host supplies are. Neither count goes down, so their sum is new when one changes.
fn rows_key(st: &vectorcraft_engine::DocState) -> FontsKey {
    let db = vectorcraft_text::FontDb::global();
    let generation = db.generation().wrapping_add(db.host_face_changes());
    FontsKey { uid: st.uid, doc: std::sync::Arc::downgrade(&st.doc), generation }
}

/// The `text.missingFonts` rows of the open document `uid` (`None` when it is closed), kept in
/// [`crate::CanvasCache::missing_fonts`] and worked out again only for another version of its
/// content or another font generation.
fn missing_rows(app: &mut VectorcraftApp, uid: u64) -> Option<&[Value]> {
    let st = app.session.documents().iter().find(|d| d.uid == uid)?;
    // The generation is read first: fonts loaded while the rows are worked out leave the entry
    // under the older generation, so the next look works them out again.
    let key = rows_key(st);
    let cache = &mut app.canvas.missing_fonts;
    if let Some(i) = cache.iter().position(|c| c.key == key) {
        return Some(&cache[i].fonts);
    }
    #[cfg(test)]
    ROW_SCANS.set(ROW_SCANS.get() + 1);
    let fonts = vectorcraft_engine::cmd::fontfiles::missing_font_rows(&st.doc);
    cache.retain(|c| c.key.uid != uid);
    cache.push(MissingFontsCache { key, fonts });
    cache.last().map(|c| c.fonts.as_slice())
}

/// Once per frame: run what the finished dialog left to do, follow a running search, stop the search
/// of a dialog that is gone, and with no modal dialog or popup open ([`VectorcraftApp::dialog_has_keys`]:
/// a panel in an icon column's flyout does not count) open the dialog of the first queued document
/// that can be asked about ([`askable`]), is still open and still misses fonts.
/// When a document font read finishes, refresh the open dialog and queue the other finished documents.
pub(crate) fn open_next(app: &mut VectorcraftApp) {
    let answered = app.dialogs().and_then(|d| d.with(|h| h.take::<MissingFontsDialog>()));
    if answered.is_some()
        && app.ui.pending_font_answer.take().is_some()
        && let Some(ctx) = &app.ui_ctx
    {
        // Releasing a canceled question must wake reads even when it changed no document.
        ctx.request_repaint();
    }
    match answered.map(DialogResult::ok) {
        Some(Some(answer)) => settle(app, answer),
        Some(None) => host_fonts::dismissed(app),
        None => {}
    }
    let finished = beside::finish(app);
    if !finished.is_empty() {
        let open = refresh_open(app);
        let mut asked: HashSet<u64> = app.ui.pending_fonts.iter().copied().chain(open).collect();
        app.ui.pending_fonts.extend(finished.into_iter().filter(|uid| asked.insert(*uid)));
    }
    download::finish(app);
    follow_open(app);
    host_fonts::follow(app);
    stop_when_closed(app);
    while !app.dialog_has_keys()
        && let Some(uid) = askable(app).first().copied()
    {
        app.ui.pending_fonts.retain(|queued| *queued != uid);
        let Some(dialog) = dialog_for(app, uid) else { continue };
        let Some(dialogs) = app.dialogs() else { return };
        // One dialog at a time: a document that asks while another's is open waits its turn.
        if dialogs.with(|h| h.open_unless_open(dialog).is_err()) {
            queue_first(app, uid);
        } else {
            app.ui.pending_font_answer = app.ui_ctx.as_ref().map(crate::graphics::context_tag);
            host_fonts::shown(app, uid);
        }
        break;
    }
    download::follow(app);
    // Only the documents that still wait keep their rows.
    let queued = &app.ui.pending_fonts;
    app.canvas.missing_fonts.retain(|c| queued.contains(&c.key.uid));
}

/// Update the open dialog's missing fonts and folder search availability while keeping its pending request.
/// Close it if no fonts are missing. Return the document UID if a dialog was open.
fn refresh_open(app: &mut VectorcraftApp) -> Option<u64> {
    let dialogs = app.dialogs()?;
    let uid = dialogs.with(|h| h.get::<MissingFontsDialog>().map(|d| d.state.uid))?;
    let left = missing_rows(app, uid).map(<[Value]>::to_vec).unwrap_or_default();
    let offered = app.session.documents().iter().find(|d| d.uid == uid).is_some_and(|d| beside::Part::of(d).offered);
    let empty = left.is_empty();
    dialogs.with(|h| {
        if let Some(dialog) = h.get_mut::<MissingFontsDialog>() {
            download::set_fonts(&mut dialog.state, left);
            dialog.state.beside.offered = offered;
        }
    });
    if empty {
        close_open(app);
    }
    Some(uid)
}

/// Close the open dialog without an answer. It is taken here: the next document's dialog may open in this frame.
fn close_open(app: &mut VectorcraftApp) {
    let (Some(dialogs), Some(ctx)) = (app.dialogs(), &app.ui_ctx) else { return };
    dialogs.with(|h| {
        h.cancel_by_id(ctx, dialog_id(KIND));
        let _ = h.take::<MissingFontsDialog>();
    });
    app.ui.pending_font_answer = None;
}

/// Run what `answer` asks, and open the dialog again when it stays open (a search or a download
/// starts or stops, or the action failed: the status bar says why).
fn settle(app: &mut VectorcraftApp, Answer { act, mut state }: Answer) {
    let search_folder = state.search_folder.take();
    state.discard = false;
    state.beside.asked = None;
    let done = match act {
        Act::Add => add_fonts(app, &state.chosen).map(|_| false),
        Act::Find => {
            host_fonts::dismissed(app);
            find_fonts(app, state.uid).map(|()| false)
        }
        Act::Beside(scope) => scope.run(|| beside::start(app, state.uid)).map(|()| false),
        // The folder is searched once: one that doesn't start leaves the dialog without it.
        Act::Search(folder, scope) => scope.run(|| start_search(app, &mut state, &folder)).map(|()| true),
        // The app asks for the folder, as Type › Find Font's Find in Folder… does; the dialog comes back
        // searching it. A question that is cancelled leaves the dialog closed.
        Act::Pick => find_in_folder_for(app, state.uid, None).map(|_| false),
        Act::RetryHostFont(f) => host_fonts::retry(app, &mut state, &f),
        Act::Stop => app.run("text.findFontFiles", json!({ "stop": true })).map(|_| {
            if let Ok(r) = app.session.execute("text.findFontFiles", &json!({})) {
                let error = follow(&mut state, &r);
                if let Some(e) = error {
                    app.status(e);
                }
            }
            true
        }),
        // A folder set and not searched yet waits for the next confirm.
        Act::Download(ask) => {
            state.search_folder = search_folder;
            download::settle(app, &mut state, ask)
        }
    };
    let reopen = done.unwrap_or_else(|e| {
        app.status(e);
        true
    });
    if reopen {
        show_for(app, state.uid, MissingFontsDialog::new(state));
    }
}

/// Put the document `uid` at the front of the queue.
fn queue_first(app: &mut VectorcraftApp, uid: u64) {
    app.ui.pending_fonts.retain(|u| *u != uid);
    app.ui.pending_fonts.insert(0, uid);
}

/// While the open dialog's search runs: its progress into the dialog, and a frame again soon. A search
/// started elsewhere since stopped this one.
fn follow_open(app: &mut VectorcraftApp) {
    let Some(dialogs) = app.dialogs() else { return };
    if !dialogs.with(|h| h.get::<MissingFontsDialog>().is_some_and(|d| d.state.searching())) {
        return;
    }
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint_after(POLL);
    }
    // Polled through `session.execute`.
    let Ok(r) = app.session.execute("text.findFontFiles", &json!({})) else { return };
    let error = dialogs.with(|h| h.get_mut::<MissingFontsDialog>().and_then(|d| follow(&mut d.state, &r)));
    if let Some(e) = error {
        app.status(e);
    }
}

/// A search's answer `r` into `state`; the search's error, when it has one, to show.
fn follow(state: &mut State, r: &Value) -> Option<String> {
    if state.search != r["id"].as_u64() {
        state.status.insert("state".into(), json!("stopped"));
        return None;
    }
    update(state, r);
    r["error"].as_str().map(str::to_string)
}

/// Stop the search the dialog started once the dialog is gone.
fn stop_when_closed(app: &mut VectorcraftApp) {
    let Some(id) = app.ui.dialog_search else { return };
    let open = app.dialogs().is_some_and(|d| d.with(|h| h.get::<MissingFontsDialog>().is_some_and(|d| d.state.search == Some(id))));
    if !open {
        app.ui.dialog_search = None;
        vectorcraft_engine::cmd::fontfiles::stop(&mut app.session, id);
    }
}

/// `ui.missingFontsDialog`: the dialog for the active document; with `folder`, searching it.
pub(crate) fn open_command(app: &mut VectorcraftApp, folder: Option<String>) -> Result<Value, String> {
    let uid = app.session.active().map(|d| d.uid).ok_or("no document open")?;
    match folder {
        Some(folder) => open_searching(app, uid, &folder),
        None => {
            let dialog = dialog_for(app, uid).ok_or(NOTHING_MISSING)?;
            show_for(app, uid, dialog);
            Ok(Value::Null)
        }
    }
}

/// The dialog of the document `uid`, searching `folder`.
fn open_searching(app: &mut VectorcraftApp, uid: u64, folder: &str) -> Result<Value, String> {
    let mut dialog = dialog_for(app, uid).ok_or(NOTHING_MISSING)?;
    start_search(app, &mut dialog.state, folder)?;
    show_for(app, uid, dialog);
    Ok(Value::Null)
}

/// Show `dialog`, the dialog of the document `uid`, unless one is open: another document's Missing
/// Fonts dialog asks first, and this one waits at the front of the queue.
fn show_for(app: &mut VectorcraftApp, uid: u64, dialog: MissingFontsDialog) {
    app.ui.pending_fonts.retain(|u| *u != uid);
    let Some(dialogs) = app.dialogs() else { return };
    if dialogs.with(|h| h.open_unless_open(dialog).is_err()) {
        queue_first(app, uid);
    } else {
        app.ui.pending_font_answer = app.ui_ctx.as_ref().map(crate::graphics::context_tag);
        host_fonts::shown(app, uid);
    }
}

/// `ui.findFontsInFolder` (Type › Find Font's Find in Folder…): ask for a folder (or take
/// `folder`), then open the dialog for the active document, searching it.
pub(crate) fn find_in_folder_command(app: &mut VectorcraftApp, folder: Option<String>) -> Result<Value, String> {
    let uid = app.session.active().map(|d| d.uid).ok_or("no document open")?;
    find_in_folder_for(app, uid, folder)
}

/// [`find_in_folder_command`] for the document `uid`, which a dialog left open may not be the
/// active one.
fn find_in_folder_for(app: &mut VectorcraftApp, uid: u64, folder: Option<String>) -> Result<Value, String> {
    // Nothing to look for: no folder is asked for.
    dialog_for(app, uid).ok_or(NOTHING_MISSING)?;
    match folder {
        Some(folder) => open_searching(app, uid, &folder),
        None => Ok(file_asks::ask(app, PickRequest::folder("fonts"), Owner::Document, move |app, picked| {
            if let Picked::Failed(error) = picked {
                return Err(error);
            }
            let folder = picked.first_path().ok_or("cancelled")?.to_string_lossy().into_owned();
            open_searching(app, uid, &folder)
        })),
    }
}

/// Start looking in `folder` for the files of the dialog's fonts; what an earlier search found is
/// dropped.
fn start_search(app: &mut VectorcraftApp, state: &mut State, folder: &str) -> Result<(), String> {
    let fonts: Vec<Value> = state.fonts.iter().map(|f| json!({ "family": f["family"], "style": f["style"] })).collect();
    let r = app.run("text.findFontFiles", json!({ "folder": folder, "fonts": fonts }))?;
    for k in ["found", "searched", "skipped", "unreadable", "stopped", "error"] {
        state.status.remove(k);
    }
    state.found.clear();
    state.chosen.clear();
    state.search = r["id"].as_u64();
    state.status.insert("folder".into(), json!(folder));
    update(state, &r);
    app.ui.dialog_search = state.search;
    Ok(())
}

/// The family and style of the font row `row` (`{family, style}`).
fn font_key(row: &Value) -> (&Value, &Value) {
    (&row["family"], &row["style"])
}

#[cfg(test)]
thread_local! {
    /// How many rows of a search's answer [`FoundFiles::new`] read.
    static FOUND_ROWS_READ: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The files a search found (its answer's `fonts`), by the font they were found for ([`font_key`]).
struct FoundFiles<'a>(HashMap<(&'a Value, &'a Value), &'a [Value]>);

impl<'a> FoundFiles<'a> {
    fn new(found: &'a [Value]) -> Self {
        #[cfg(test)]
        FOUND_ROWS_READ.set(FOUND_ROWS_READ.get() + found.len());
        let mut by_font = HashMap::with_capacity(found.len());
        for r in found {
            by_font.entry(font_key(r)).or_insert_with(|| r["files"].as_array().map_or(&[][..], Vec::as_slice));
        }
        Self(by_font)
    }

    /// The files found for the font `f` (`{family, style}`): those of the first answer row with the
    /// same family and style.
    fn of(&self, f: &Value) -> &'a [Value] {
        self.0.get(&font_key(f)).copied().unwrap_or_default()
    }
}

/// Checks or unchecks `file` in `chosen`, the files to add, and in `checked`, the same files as a
/// set: a file listed under several fonts shows the same state under each.
fn choose<'a>(chosen: &mut Vec<Value>, checked: &mut HashSet<&'a Value>, file: &'a Value, on: bool) {
    if !on {
        checked.remove(file);
        chosen.retain(|c| c != file);
    } else if checked.insert(file) {
        chosen.push(file.clone());
    }
}

/// A search's answer `r` into the dialog. A font that gets its first file has that file chosen; a
/// file the user unchecked stays unchecked. A font that was downloaded since the search started is left out.
fn update(state: &mut State, r: &Value) {
    let listed: HashSet<_> = state.fonts.iter().map(font_key).collect();
    let found: Vec<Value> = r["fonts"].as_array().into_iter().flatten().filter(|row| listed.contains(&font_key(row))).cloned().collect();
    let before = FoundFiles::new(&state.found);
    let mut known: HashSet<&Value> = state.chosen.iter().collect();
    let mut added = Vec::new();
    for font in found.iter().filter(|font| before.of(font).is_empty()) {
        if let Some(first) = font["files"].as_array().and_then(|f| f.first())
            && known.insert(first)
        {
            added.push(first.clone());
        }
    }
    state.chosen.extend(added);
    state.found = found;
    for k in PROGRESS_KEYS {
        match r.get(k) {
            Some(v) => state.status.insert(k.into(), v.clone()),
            None => state.status.remove(k),
        };
    }
}

/// A folder search's progress under the dialog's buttons, from its `state` object (keys `state`,
/// `folder`, `searched`, `skipped`, `unreadable`, `stopped` and `error`), in Find Linked Files too.
pub(crate) fn progress(state: &Map<String, Value>) -> Vec<Label> {
    let mut lines: Vec<Label> = Vec::new();
    if state.get("state").and_then(Value::as_str) == Some("searching") {
        lines.push(state.get("folder").and_then(Value::as_str).unwrap_or_default().to_string().into());
    }
    if let Some(e) = state.get("error").and_then(Value::as_str) {
        lines.push(crate::i18n::message(crate::i18n::current(), e).into());
    }
    if let Some(s) = state.get("searched") {
        let folders = crate::i18n::tn(s["folders"].as_u64().unwrap_or(0), "{n} folder", "{n} folders");
        let files = crate::i18n::tn(s["files"].as_u64().unwrap_or(0), "{n} file", "{n} files");
        lines.push(crate::i18n::fmt(tl!("{folders} and {files} searched"), &[("folders", &folders), ("files", &files)]).into());
    }
    let count = |k: &str| state.get(k).and_then(Value::as_u64).filter(|n| *n > 0);
    if let Some(n) = count("skipped") {
        lines.push(
            crate::i18n::tn(
                n,
                "{n} folder skipped, such as another app's or the system's folder or a hidden one",
                "{n} folders skipped, such as other apps' and the system's folders and hidden ones",
            )
            .into(),
        );
    }
    if let Some(n) = count("unreadable") {
        lines.push(crate::i18n::tn(n, "{n} folder or file couldn't be read", "{n} folders or files couldn't be read").into());
    }
    if matches!(state.get("stopped").and_then(Value::as_str), Some("time" | "limit")) {
        lines.push(tl!("The search stopped at its limit: search a smaller folder.").into());
    }
    lines
}

/// Find Fonts: Type › Find Font on the first font the document misses, to replace it. Find Font
/// works on the active document; the dialog's may be another tab.
fn find_fonts(app: &mut VectorcraftApp, uid: u64) -> Result<(), String> {
    let index = app.session.documents().iter().position(|doc| doc.uid == uid).ok_or("that document is no longer open")?;
    app.run("document.activate", json!({ "index": index }))?;
    crate::find_font::open_on_missing(app);
    Ok(())
}

/// Add Fonts: copy the chosen files into VectorCraft's Fonts folder.
fn add_fonts(app: &mut VectorcraftApp, chosen: &[Value]) -> Result<Value, String> {
    if chosen.is_empty() {
        return Err("choose the font files to add".into());
    }
    let r = app.run("text.addFontFiles", json!({ "files": chosen }))?;
    if let Some(status) = add_fonts_status(&r) {
        app.status(status);
    }
    Ok(r)
}

/// Leave the warning that `app.run` reported visible, including it in the status when files were skipped.
fn add_fonts_status(r: &Value) -> Option<String> {
    let warning = r["warning"].as_str().filter(|w| !w.is_empty());
    let len = |k: &str| r[k].as_array().map_or(0, Vec::len);
    let n = len("copied") + len("kept");
    let folder = r["folder"].as_str().unwrap_or_default();
    match r["skipped"].as_array().and_then(|s| s.first()) {
        None if warning.is_some() => None,
        None => Some(
            crate::i18n::msg_n(n as u64, "{n} font file is now in {folder}", "{n} font files are now in {folder}", &[("folder", folder)]).to_string(),
        ),
        Some(first) => {
            let failed = len("skipped");
            let file =
                first["file"].as_str().map(std::path::Path::new).and_then(std::path::Path::file_name).map(|f| f.to_string_lossy().into_owned());
            let reason = format!("{}: {}", file.unwrap_or_default(), first["reason"].as_str().unwrap_or_default());
            let status = crate::i18n::msg_n(
                n as u64,
                "{n} font file is now in {folder}; {failed} couldn't be added: {reason}",
                "{n} font files are now in {folder}; {failed} couldn't be added: {reason}",
                &[("failed", &failed.to_string()), ("folder", folder), ("reason", &reason)],
            );
            Some(match warning {
                Some(w) => format!("{} {status}", crate::i18n::message(crate::i18n::current(), w)),
                None => status.to_string(),
            })
        }
    }
}

#[cfg(test)]
#[test]
fn add_fonts_status_preserves_the_warning_and_skipped_file_details() {
    let warning = "The selected characters moved to another frame when the type was laid out again. Select them again.";
    let mut result = json!({"folder": "Fonts", "copied": [{}], "kept": [], "skipped": []});
    assert!(add_fonts_status(&result).is_some());
    result["warning"] = json!("");
    assert!(add_fonts_status(&result).is_some());
    result["warning"] = json!(warning);
    assert!(add_fonts_status(&result).is_none(), "keep the status already set by app.run");

    result["skipped"] = json!([{"file": "B.ttf", "reason": "not a file"}]);
    let status = add_fonts_status(&result).unwrap();
    let translated = crate::i18n::message(crate::i18n::current(), warning);
    assert_eq!(status.matches(&*translated).count(), 1);
    assert!(status.contains("B.ttf: not a file"));
    result["warning"] = Value::Null;
    assert!(add_fonts_status(&result).unwrap().contains("B.ttf: not a file"));
}

#[cfg(test)]
mod tests;
