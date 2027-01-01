//! File › Reopen Closed Document: the documents a person closed last, each brought back to its tab
//! place with its view, undo steps and unsaved changes. The session keeps the documents
//! ([`vectorcraft_engine::Session::closed_documents`]); this module keeps their views, runs the
//! commands, and asks when a document's file has changed on disk.
//!
//! A document whose file is open in a tab already is not opened twice: that tab comes to the front.
//! A confined control client reaches only the documents whose files it may read.

use std::collections::HashMap;

use craft::ui::dialog::{DialogResult, PromptChoice, StandardPrompt};
use serde_json::{Value, json};
use vectorcraft_engine::file_access::{self, ScopeHandle};
use vectorcraft_engine::{ClosedDocument, ClosingAll, EngineError, MAX_CLOSED, Session};

use crate::state::View;
use crate::{VectorcraftApp, background, io};

/// Last Closed: the document closed last, or the one at `position`.
pub(crate) const LAST: &str = "file.reopenClosed";

/// The submenu's rows, the document closed last first.
pub(crate) const SLOTS: [&str; MAX_CLOSED] =
    ["file.reopenClosed1", "file.reopenClosed2", "file.reopenClosed3", "file.reopenClosed4", "file.reopenClosed5"];

/// The key of the question about a closed document whose file has changed on disk, and what the
/// reply of the command that asked it says is pending.
const CHANGED: &str = "reopenClosed";

/// The error for an empty position, or one a confined client may not read.
const NONE: &str = "no such closed document";

/// The question about a changed file: the closed version, the file as it is now, or neither.
pub(crate) struct ChangedPrompt(pub(crate) StandardPrompt);

crate::dialogs::confirm::wrapped_dialog!(ChangedPrompt, StandardPrompt, CHANGED);

/// What the interface keeps for the closed documents.
#[derive(Default)]
pub(crate) struct ClosedDocs {
    /// The view each had when it closed, by [`ClosedDocument::uid`].
    views: HashMap<u64, View>,
    /// The documents whose files are being read again.
    reading: Vec<Reading>,
    /// The document the open question is about, and the folders its caller may read.
    asking: Option<(u64, ScopeHandle)>,
    /// The request that runs now asks for a document of its own ([`opening_apart`]).
    apart: bool,
}

impl ClosedDocs {
    /// Whether the file of closed document `uid` is being read again.
    pub(crate) fn is_reading(&self, uid: u64) -> bool {
        self.reading.iter().any(|r| r.uid == uid)
    }
}

/// A closed document whose file is being read again.
struct Reading {
    uid: u64,
    path: String,
    /// The file is not the version that closed, which the status bar says once it is open.
    changed: bool,
}

/// Who asked for a close.
#[derive(Clone)]
pub(crate) enum By {
    /// A person: what it closes can be reopened. With the Close All or Quit it belongs to.
    Person(Option<ClosingAll>),
    /// A control client, a script or a saved step: what it closes is not listed.
    Other,
}

impl By {
    /// Who asks for the close that runs now. An action's steps run as saved steps; a close while it
    /// waits at a stop is the person's.
    pub(crate) fn now(app: &VectorcraftApp) -> Self {
        let played = app.session.replaying() || app.session.script_running();
        if played || app.automation_asked() || background::answers_client(app) { Self::Other } else { Self::Person(None) }
    }

    /// The same, for a Close All or Quit that begins to close documents now.
    pub(crate) fn begin_all(self, app: &mut VectorcraftApp) -> Self {
        match self {
            Self::Person(None) => Self::Person(Some(app.session.closing_all())),
            by => by,
        }
    }
}

/// Runs `close`, a close of document `index` (of every one without it) that `by` asked for, and
/// keeps the views of the documents it puts on the list.
pub(crate) fn closing<R>(app: &mut VectorcraftApp, by: &By, index: Option<usize>, close: impl FnOnce(&mut Session) -> R) -> R {
    let By::Person(all) = by else { return close(&mut app.session) };
    let closes = app.session.documents().iter().enumerate().filter(|(i, d)| index.is_none_or(|index| index == *i) && !d.is_dirty());
    let unchanged = closes.filter_map(|(_, d)| Some((d.uid, d.path.as_deref()?)));
    let other_version = unchanged.filter(|(uid, path)| app.saves.changed_on_disk(*uid, std::path::Path::new(path))).map(|(uid, _)| uid);
    let other_version = other_version.collect();
    app.session.closing_over_changed_files(other_version);
    let r = app.session.keep_closed(all.as_ref(), close);
    let closed = app.session.closed_documents();
    for (uid, view) in app.view_uids.iter().zip(&app.views) {
        if closed.iter().any(|c| c.uid() == *uid) {
            app.closed_docs.views.insert(*uid, *view);
        }
    }
    keep_reading(app, |app, r| app.session.has_closed_place(r.uid));
    r
}

/// Keeps the documents being read again that `goes_on` holds for, with what a cleared list left of them, and the views of
/// those and of the listed ones.
fn keep_reading(app: &mut VectorcraftApp, goes_on: impl Fn(&VectorcraftApp, &Reading) -> bool) {
    let mut reading = std::mem::take(&mut app.closed_docs.reading);
    reading.retain(|r| goes_on(app, r));
    let uids: Vec<u64> = reading.iter().map(|r| r.uid).collect();
    app.closed_docs.reading = reading;
    app.session.closed_reads_left(&uids);
    app.closed_docs.views.retain(|uid, _| app.session.has_closed_place(*uid));
}

/// May the request being served reopen `closed` and learn its name? A confined client may when it
/// may read the document's file, so never for a document without one.
fn readable(closed: &ClosedDocument) -> bool {
    file_access::current().is_none() || closed.path().is_some_and(|path| file_access::check_read(path).is_ok())
}

/// Whether `id` is one of the submenu's rows ([`SLOTS`]).
pub(crate) fn is_slot(id: &str) -> bool {
    SLOTS.contains(&id)
}

/// The closed document command `id` reopens without params, when there is one the request being
/// served may read.
pub(crate) fn of_command<'a>(app: &'a VectorcraftApp, id: &str) -> Option<&'a ClosedDocument> {
    let closed = app.session.closed_documents();
    if id == LAST {
        return closed.iter().find(|c| readable(c));
    }
    SLOTS.iter().position(|slot| *slot == id).and_then(|i| closed.get(i)).filter(|c| readable(c))
}

/// Empties the list. A document whose file is being read again still opens in its tab place with its view.
pub(crate) fn clear(app: &mut VectorcraftApp) {
    let reading: Vec<u64> = app.closed_docs.reading.iter().map(|r| r.uid).collect();
    app.session.clear_closed(&reading);
    keep_reading(app, |_, _| true);
}

/// Runs [`LAST`], with its optional `position`, or a row of [`SLOTS`].
pub(crate) fn run(app: &mut VectorcraftApp, id: &str, p: &Value) -> Result<Value, String> {
    let position = if id == LAST { crate::menus::opt_index(p, "position")? } else { None };
    if position.is_some_and(|n| !(1..=MAX_CLOSED).contains(&n)) {
        return Err(format!("`position` must be a whole number from 1 to {MAX_CLOSED}"));
    }
    let id = position.and_then(|n| SLOTS.get(n - 1)).copied().unwrap_or(id);
    let uid = of_command(app, id).ok_or(NONE)?.uid();
    // A running script, or a plug-in run that calls commands, works on the current document.
    if app.session.script_running() {
        return Err(EngineError::Busy.to_string());
    }
    if app.session.plugin_calls_open() {
        return Err(EngineError::PluginBusy.to_string());
    }
    crate::unsaved::refuse_while_picking(app)?;
    // A dialog acts on the current document. The notice about an update does not, so automation passes it while no edit is
    // in progress.
    let passes = app.automation_is_acting() && crate::opening::may_switch_for_automation(app);
    if app.closing.is_some() || app.closed_docs.asking.is_some() || (app.modal_pending() && !passes) {
        return Err(tl!("Answer the open question first.").into());
    }
    reopen(app, uid)
}

/// Reopens the closed document `uid`, or asks which version to open when its file has changed.
fn reopen(app: &mut VectorcraftApp, uid: u64) -> Result<Value, String> {
    let closed = find(app, uid).ok_or(NONE)?;
    let (kept, name) = (closed.is_kept(), closed.title().to_owned());
    let Some(path) = closed.path().map(str::to_owned) else { return bring_back(app, uid) };
    if let Some(r) = show_open(app, uid, &path)? {
        return Ok(r);
    }
    if io::being_opened(app, &path) {
        app.status(crate::i18n::fmt("“{name}” is being opened.", &[("name", &name)]));
        return Ok(Value::Null);
    }
    let changed = app.saves.changed_on_disk(uid, std::path::Path::new(&path));
    if !kept {
        return read_again(app, uid, &path, changed);
    }
    if changed {
        let Some(dialogs) = app.dialogs() else {
            let r = bring_back(app, uid)?;
            app.status(crate::i18n::fmt("“{name}” is open as you closed it. Its file has changed on disk.", &[("name", &name)]));
            return Ok(r);
        };
        let prompt = StandardPrompt::custom(crate::i18n::fmt(tl!("The file of “{name}” has changed on disk."), &[("name", &name)]))
            .paragraph(tl!("Reopen the version you closed, or open the file as it is now? If you open the file, the closed version is discarded."))
            .button(PromptChoice::Proceed, tl!("Reopen Closed Version"))
            .button(PromptChoice::Alternate, tl!("Open File"))
            .button(PromptChoice::Cancel, tl!("Cancel"));
        dialogs.with(|h| h.open(ChangedPrompt(prompt)));
        app.closed_docs.asking = Some((uid, ScopeHandle::capture()));
        return Ok(json!({ "pending": CHANGED }));
    }
    let missing = !io::is_web(app) && !std::path::Path::new(&path).exists();
    let r = bring_back(app, uid)?;
    if missing {
        app.status(crate::i18n::fmt("“{name}” is open as you closed it. Its file is no longer there.", &[("name", &name)]));
    }
    Ok(r)
}

fn find(app: &VectorcraftApp, uid: u64) -> Option<&ClosedDocument> {
    app.session.closed_documents().iter().find(|c| c.uid() == uid)
}

/// Brings the tab that has the file `path` open to the front, when there is one, after a running save to that file. The
/// closed document stays on the list while what is kept of it is not what the file holds: it has unsaved
/// changes, or the file has changed. On the web `path` is only a name, which two files can share.
fn show_open(app: &mut VectorcraftApp, uid: u64, path: &str) -> Result<Option<Value>, String> {
    io::wait_for_save_of(app, path)?;
    let canonical = std::fs::canonicalize(path).ok();
    let Some(index) = io::document_index_for_path(app, path, canonical.as_deref(), &Value::Null) else { return Ok(None) };
    let Some(r) = app.session.activated_reply(index) else { return Ok(None) };
    let differs = |c: &&ClosedDocument| c.is_dirty() || io::is_web(app) || app.saves.changed_on_disk(uid, std::path::Path::new(path));
    let stays = find(app, uid).filter(|c| c.is_kept()).filter(differs).map(|c| c.title().to_owned());
    app.run("document.activate", json!({ "index": index }))?;
    crate::opening::drop_waiting(app, path, canonical.as_deref());
    app.sync_views();
    app.ui.home = None;
    if let Some(name) = stays {
        let text = tl!("“{name}” is open already. To reopen the version you closed, close this tab first.");
        app.status(crate::i18n::fmt(text, &[("name", &name)]));
    } else {
        app.session.forget_closed(uid);
        app.closed_docs.views.remove(&uid);
    }
    Ok(Some(r))
}

/// Opens the closed document `uid` from what the session keeps of it, or from its file when the
/// edit this ends in the current document left no memory for it. Says so when it no longer saves to
/// the library item it was opened from.
fn bring_back(app: &mut VectorcraftApp, uid: u64) -> Result<Value, String> {
    let item_lost = app.session.closed_item_lost(uid);
    let Some(index) = app.session.reopen_closed(uid) else {
        let path = find(app, uid).and_then(ClosedDocument::path).map(str::to_owned).ok_or(NONE)?;
        return read_again(app, uid, &path, false);
    };
    app.sync_views();
    restore_view(app, uid, index);
    app.ui.home = None;
    // Fonts that are still missing are asked about, as when a file opens.
    crate::dialogs::missing_fonts::after_open(app, &Value::Null);
    let title = app.session.documents().get(index).map(|d| d.title());
    let mut r = json!({ "index": index, "title": title });
    if item_lost && let Some(name) = &title {
        let text = tl!(
            "“{name}” no longer saves to its library item: the item was deleted, or another document has it open or has changed it. Save the document to a file to keep it."
        );
        let text = crate::i18n::fmt(text, &[("name", name)]);
        r["warnings"] = json!([text]);
        app.status(text);
    }
    Ok(r)
}

/// Gives tab `index` the view the closed document `uid` had.
fn restore_view(app: &mut VectorcraftApp, uid: u64, index: usize) {
    let Some(view) = app.closed_docs.views.remove(&uid) else { return };
    let boards = app.session.documents().get(index).map_or(0, |d| d.doc.artboards.len());
    if let Some(now) = app.views.get_mut(index) {
        let artboard = view.artboard.min(boards.saturating_sub(1));
        *now = View { artboard, request: None, moved: None, pan_rest: None, ..view.copy_for_window() };
    }
}

/// Reads the closed document `uid` from its file `path`. [`opened`] gives it its place and view,
/// in a later frame when the file is read in the background, and says so when it has `changed`.
fn read_again(app: &mut VectorcraftApp, uid: u64, path: &str, changed: bool) -> Result<Value, String> {
    let forget = |app: &mut VectorcraftApp| keep_reading(app, |_, r| r.uid != uid);
    forget(app);
    app.closed_docs.reading.push(Reading { uid, path: path.to_owned(), changed });
    let mut r = io::open_reporting(app, path);
    if r.is_err() {
        forget(app);
    }
    // The document opened at the end of the strip and has moved to its place since.
    if let (Ok(r), Some(index)) = (&mut r, app.session.active_index().filter(|_| find(app, uid).is_none()))
        && r.get("index").is_some()
    {
        r["index"] = json!(index);
    }
    r
}

/// Runs `open`, a step of a request to open a file. With `apart`, the request asks for a document of its own, such as
/// one with import options: a document that opens meanwhile is no closed document being read again. What outlasts `open`,
/// such as a question or a read on a job, keeps [`is_apart`] and continues through this function.
pub(crate) fn opening_apart<T>(app: &mut VectorcraftApp, apart: bool, open: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
    let previous = std::mem::replace(&mut app.closed_docs.apart, apart);
    let result = open(app);
    app.closed_docs.apart = previous;
    result
}

/// Whether the request that runs now asks for a document of its own ([`opening_apart`]).
pub(crate) fn is_apart(app: &VectorcraftApp) -> bool {
    app.closed_docs.apart
}

/// A document has opened from a file in tab `index`: when it is a closed document being read again,
/// it goes to that one's tab place and takes its view. A document that a request of its own opens
/// ([`opening_apart`]) stays where it is, and so does one that opens while the file is still being read to open.
pub(crate) fn opened(app: &mut VectorcraftApp, index: usize) {
    if app.closed_docs.apart || app.closed_docs.reading.is_empty() {
        return;
    }
    // A file that Save can't write back to, such as a .ai file another app wrote, is not the document's own.
    let Some(path) = app.session.documents().get(index).and_then(|d| d.path.clone().or_else(|| d.links_from.clone())) else { return };
    let Some(i) = app.closed_docs.reading.iter().position(|r| r.path == path) else { return };
    if crate::opening::reading_to_open(app, &path) {
        return;
    }
    let Reading { uid, changed, .. } = app.closed_docs.reading.remove(i);
    let index = app.session.place_reopened(uid, index);
    app.sync_views();
    restore_view(app, uid, index);
    if changed && let Some(name) = app.session.documents().get(index).map(|d| d.title()) {
        app.status(crate::i18n::fmt("“{name}” has changed on disk since you closed it. It is open as the file is now.", &[("name", &name)]));
    }
}

/// The reads of the files `paths` were canceled: a file opened from one of them later is not its closed document's.
pub(crate) fn reads_canceled(app: &mut VectorcraftApp, paths: &[&str]) {
    keep_reading(app, |_, r| !paths.contains(&r.path.as_str()));
}

/// The file that was read from the paths `replaced` is read again from `path`: the closed documents that wait for one of
/// those reads wait for the new one → their uids, each with the path from before, for [`restore_read_paths`].
pub(crate) fn follow_replacement(app: &mut VectorcraftApp, path: &str, replaced: &[&str]) -> Vec<(u64, String)> {
    app.closed_docs
        .reading
        .iter_mut()
        .filter(|r| r.path != path && replaced.contains(&r.path.as_str()))
        .map(|r| (r.uid, std::mem::replace(&mut r.path, path.to_owned())))
        .collect()
}

/// The reads from before go on ([`follow_replacement`]): the closed documents in `paths` wait for theirs again.
pub(crate) fn restore_read_paths(app: &mut VectorcraftApp, paths: Vec<(u64, String)>) {
    for (uid, path) in paths {
        if let Some(read) = app.closed_docs.reading.iter_mut().find(|r| r.uid == uid) {
            read.path = path;
        }
    }
}

/// Each frame, once the answers are in: a file whose open was canceled or failed is no longer read
/// for its closed document, so opening it later leaves that one on the list.
pub(crate) fn forget_canceled(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    if app.closed_docs.reading.is_empty() {
        return;
    }
    // Another question may be one about a file being read. The import options that are open say which file they are for.
    let asks = app.dialog_stops_automation() || !app.import_opens.is_empty();
    if asks && !crate::dialogs::import_opens::one_asks(app) {
        return;
    }
    keep_reading(app, |app, r| io::being_opened(app, &r.path));
}

/// Each frame: acts on the answer about a changed file. Cancel leaves the document on the list.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    // A script holds the documents until it ends.
    if app.closed_docs.asking.is_none() || app.session.script_running() {
        return;
    }
    let Some((result, open)) = app.dialogs().map(|d| d.with(|h| (h.take::<ChangedPrompt>(), h.is_open::<ChangedPrompt>()))) else { return };
    if result.is_none() && open {
        return;
    }
    let Some((uid, scope)) = app.closed_docs.asking.take() else { return };
    let Some(DialogResult::Ok(answer)) = result else { return };
    // Within the folders of the caller that asked and of the one that answered.
    let r = scope.within_current().run(|| match answer.choice {
        PromptChoice::Proceed | PromptChoice::Alternate => {
            let path = find(app, uid).filter(|c| readable(c)).and_then(ClosedDocument::path).map(str::to_owned).ok_or(NONE)?;
            // A request may have opened the file while the question was open.
            match show_open(app, uid, &path)? {
                Some(r) => Ok(r),
                None if answer.choice == PromptChoice::Proceed => bring_back(app, uid),
                None => read_again(app, uid, &path, false),
            }
        }
        _ => Ok(Value::Null),
    });
    if let Err(e) = r {
        app.status(e);
    }
}

/// The label of the tab strip's Reopen item: the name of the document closed last.
pub(crate) fn tab_menu_label(app: &VectorcraftApp) -> String {
    match of_command(app, LAST) {
        Some(closed) => crate::i18n::fmt(tl!("Reopen “{name}”"), &[("name", closed.title())]),
        None => tl!("Reopen Closed Document").to_owned(),
    }
}

/// What the menus show of the list, for the key that says when they are built again.
pub(crate) fn menu_key(app: &VectorcraftApp) -> impl Iterator<Item = u64> + '_ {
    app.session.closed_documents().iter().map(ClosedDocument::uid)
}
