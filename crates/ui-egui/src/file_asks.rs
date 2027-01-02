//! What waits on a file dialog. The host's file service shows the picker and queues requests in
//! order; an ask files the continuation that handles the answer, and [`poll`] runs it once the
//! answer arrives, on the document it was asked for and under the access it was asked with.
// PLAN: this crate needs `craft-host` and `craft-dialogs` in its Cargo.toml (hub-w1 owns the manifest).

use std::path::PathBuf;
pub(crate) use vectorcraft_ui_dialogs::file_asks::{Owner, open_params};

#[cfg(not(target_arch = "wasm32"))]
use craft::dialogs::ui::UnavailableWords;
use craft::host::{FileFilter, Files, Host, PickId, PickKind, PickRequest, Picked};
use craft::ui::dialog::{DialogId, DialogResult, PromptChoice, StandardPrompt};
// PLAN: assumed re-export paths for `HostedParamDialog`, `PathRequest` and `Env`.
use craft::ui::patterns::form_dialogs::HostedParamDialog;
#[cfg(not(target_arch = "wasm32"))]
use craft::ui::runtime::env::Env;
use craft::ui::runtime::requests::PathRequest;
use serde_json::{Value, json};
use vectorcraft_engine::file_access::ScopeHandle;

use crate::VectorcraftApp;
use crate::dialogs::confirm::{ReplaceAnswer, ReplaceFiles, ReplaceFilesPrompt, ReplacePrompt};
use crate::io::own_file::{AskedFiles, PickedOwn, note_approved};
use crate::io::save::{SaveQuestion, drop_asked, run_answered};

type Then = Box<dyn FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String>>;
/// Whether the part of the app that requested a pick is still waiting for it.
type PickGuard = Box<dyn FnOnce(&VectorcraftApp) -> bool>;
/// What proceeding past a replace question runs.
type Proceed = Box<dyn FnOnce(&mut VectorcraftApp) -> Result<Value, String>>;

/// What a save panel's answer says of the file at the name it answers.
#[derive(Default)]
pub(crate) struct PanelAnswer {
    /// No file was there when the panel closed ([`craft::host::Files::take_answer_unasked`]), so nobody was asked about
    /// one that is there now.
    pub(crate) unasked: bool,
    /// The versions that were there when the app took the answer: the person agreed to replace those.
    pub(crate) own: PickedOwn,
}

/// A pick asked for and not yet handled.
struct Waiting {
    ticket: PickId,
    /// The answer, from when the app takes it ([`take_answers`]) until [`poll`] goes on with it.
    answer: Option<(Picked, PanelAnswer)>,
    reply: PickReply,
    /// The active drawing's UID and Revert counter when asked, if the request is document-owned.
    doc: Option<(u64, u64)>,
    /// The continuation runs also once that drawing was closed or reverted ([`Owner::MadeFile`]).
    outlives_doc: bool,
    /// The automation roots in force when asked: the continuation runs under them, not under the
    /// desktop's access of the frame the answer comes in.
    scope: ScopeHandle,
    /// Automation asked ([`VectorcraftApp::automation_asked`]): the continuation runs as its.
    automated: bool,
    current: Option<PickGuard>,
    then: Then,
}

#[derive(Clone, Copy)]
enum PickReply {
    Open,
    OpenWithPickerFailures,
    Save,
    SaveWithFailures,
}

/// A replace question on the dialog host, and what proceeding runs.
struct Replacing {
    dialog: DialogId,
    /// The automation roots in force when asked, as [`Waiting::scope`].
    scope: ScopeHandle,
    /// Automation asked, as [`Waiting::automated`].
    automated: bool,
    then: Proceed,
    /// The document whose queued saves wait for this question, also once `follow` is dropped.
    #[cfg(not(target_arch = "wasm32"))]
    save_doc: Option<u64>,
    /// What follows the save of a document (its uid) that proceeding goes on with ([`crate::io::save::follow`]).
    follow: Option<(u64, crate::io::save::Done)>,
}

/// The app's pending file asks ([`VectorcraftApp`]'s `file_asks`).
#[derive(Default)]
pub(crate) struct FileAsks {
    waiting: Vec<Waiting>,
    replacing: Vec<Replacing>,
    /// Numbers the replace questions so each is its own dialog.
    next_question: u64,
    automated: bool,
    /// The answer of the save panel that what runs now handles ([`as_picked`]).
    answer: PanelAnswer,
    /// The names picked in a save panel while no file was there, until [`settle_picked`].
    pub(crate) picked_free: Vec<String>,
}

/// Once per frame, after every dialog's answer has run: when nothing that was asked for is left to
/// write a picked name (its options dialog was canceled, say), the names no longer count as free
/// ([`vectorcraft_engine::cmd::fileio::expect_new`]). A modeless dialog, a script's palette say, writes
/// no picked name, and a save or an export that runs or waits in the background holds its own
/// ([`vectorcraft_engine::cmd::fileio::NewNames`]).
pub(crate) fn settle_picked(app: &mut VectorcraftApp) {
    if app.file_asks.picked_free.is_empty() || holds_picked(app) || app.background.looking_up() || app.saves.in_progress() {
        return;
    }
    for path in std::mem::take(&mut app.file_asks.picked_free) {
        vectorcraft_engine::cmd::fileio::settle_new(&path);
    }
}

/// Whether a panel, a question or a modal dialog is open whose answer can write a picked name.
pub(crate) fn holds_picked(app: &VectorcraftApp) -> bool {
    // The replace-files question can still wait to open.
    app.file_asks.asking() || !app.saves.replace_unanswered.is_empty() || app.modal_pending()
}

impl FileAsks {
    /// What runs now handles the answer of a file dialog automation opened ([`as_automated`]).
    pub(crate) fn automated(&self) -> bool {
        self.automated
    }

    /// What runs now handles a save panel's answer about whose name the panel asked nothing ([`as_picked`]).
    pub(crate) fn unasked(&self) -> bool {
        self.answer.unasked
    }

    /// What the save panel's answer that is handled now allows to replace ([`as_picked`]).
    pub(crate) fn allowed(&self) -> PickedOwn {
        self.answer.own.clone()
    }

    /// A file picker continuation has not consumed its answer yet.
    pub(crate) fn waiting_for_pick(&self) -> bool {
        !self.waiting.is_empty()
    }

    /// A file dialog or a replace question is waiting to answer.
    pub(crate) fn asking(&self) -> bool {
        self.waiting_for_pick() || !self.replacing.is_empty()
    }

    /// Runs `follow` after the save of document `uid` that proceeding past the newest replace question goes on with.
    /// Cancel drops it.
    pub(crate) fn follow_replace(&mut self, uid: u64, follow: crate::io::save::Done) {
        if let Some(asked) = self.replacing.last_mut() {
            asked.follow = Some((uid, follow));
            #[cfg(not(target_arch = "wasm32"))]
            {
                asked.save_doc = Some(uid);
            }
        }
    }

    /// Whether a replace question holds a save of document `uid` that something follows, or followed until it was
    /// dropped ([`Self::drop_follows`]).
    #[cfg(not(target_arch = "wasm32"))]
    pub(crate) fn holds_save(&self, uid: u64) -> bool {
        self.replacing.iter().any(|r| r.save_doc == Some(uid))
    }

    /// Whether something follows a save that a replace question holds.
    pub(crate) fn followed(&self) -> bool {
        self.replacing.iter().any(|r| r.follow.is_some())
    }

    /// Drops what follows the saves that replace questions hold → how many there were.
    pub(crate) fn drop_follows(&mut self) -> usize {
        self.replacing.iter_mut().filter_map(|r| r.follow.take()).count()
    }

    /// Whether the newest open replace question goes on confined to automation roots, and whether
    /// as automation.
    #[cfg(test)]
    pub(crate) fn replace_access(&self) -> Option<(bool, bool)> {
        let r = self.replacing.last()?;
        Some((r.scope.clone().run(vectorcraft_engine::file_access::current).is_some(), r.automated))
    }
}

// PLAN: callers use the function form of `BUSY` and `CLOSED`; `tl!` is a runtime lookup, so they are not consts.
/// What the status bar says when a file dialog is open and the app must not go on.
pub(crate) fn busy() -> &'static str {
    tl!("A file dialog is open: choose there first")
}

/// The English text of [`closed`].
const CLOSED: &str = tl_later!("The document was closed while its file dialog was open");

/// What the status bar says when the document a file dialog was asked for closed before it answered.
pub(crate) fn closed() -> &'static str {
    tl!(CLOSED)
}

/// Run `f` as the continuation of a dialog automation opened (`automated`), or as a person's.
pub(crate) fn as_automated<R>(app: &mut VectorcraftApp, automated: bool, f: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
    let before = std::mem::replace(&mut app.file_asks.automated, automated);
    // A panic caught further up still turns the flag back.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(app)));
    app.file_asks.automated = before;
    r.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Run `f`, which goes on with a file dialog's `answer`.
pub(crate) fn as_picked<R>(app: &mut VectorcraftApp, answer: PanelAnswer, f: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
    let before = std::mem::replace(&mut app.file_asks.answer, answer);
    // A panic caught further up still takes the answer back.
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(app)));
    app.file_asks.answer = before;
    r.unwrap_or_else(|e| std::panic::resume_unwind(e))
}

/// Run `f`, which waited for an answer, under the `scope` and `automated` it was asked with and in the scope of the caller
/// that answers: what a person asked for keeps to the automation roots when a control request answers it.
pub(crate) fn as_answered<R>(app: &mut VectorcraftApp, scope: ScopeHandle, automated: bool, f: impl FnOnce(&mut VectorcraftApp) -> R) -> R {
    scope.within_current().run(|| as_automated(app, automated, f))
}

/// Whether a dialog for `kind` can open: every kind on the desktop, only the opening ones on the web,
/// and none when the file service ([`VectorcraftApp::files_host`]) has no picker (every pick answers Cancelled).
pub(crate) fn can(app: &VectorcraftApp, kind: PickKind) -> bool {
    let host = app.files_host();
    let files = host.files();
    (files.can_pick() || files.browser_saves()) && (matches!(kind, PickKind::Open | PickKind::OpenMany) || !crate::io::is_web(app))
}

/// Show `request` and run `then` with the answer. Returns `{pending: "fileDialog"}`, or `Null` when
/// no file service is there to ask.
pub(crate) fn ask(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    start(app, owner, |files| files.pick(request), PickReply::Open, None, then)
}

/// Like [`ask`], but delivers picker failures without checking or activating the owning drawing.
/// An unavailable picker produces a localized `Picked::Failed` answer, and so does a document-owned
/// request whose drawing was closed or reverted before the answer came: the answer carries the
/// status bar's message.
pub(crate) fn ask_with_picker_failures(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    start(app, owner, |files| files.pick(request), PickReply::OpenWithPickerFailures, None, then)
}

/// Like [`ask_with_picker_failures`], but a browser picker that reads the chosen file checks its size
/// against `limit` bytes before reading it, and answers `Picked::Failed` for a larger file.
pub(crate) fn ask_reading_at_most(
    app: &mut VectorcraftApp,
    request: PickRequest,
    limit: usize,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    start(app, owner, |files| files.pick_with_read_limit(request, limit), PickReply::OpenWithPickerFailures, None, then)
}

/// Like [`ask`], but drops a reply if its requester is gone, before choosing a document or reporting a picker error.
pub(crate) fn ask_while(
    app: &mut VectorcraftApp,
    request: PickRequest,
    owner: Owner,
    current: impl FnOnce(&VectorcraftApp) -> bool + 'static,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    start(app, owner, |files| files.pick(request), PickReply::Open, Some(Box::new(current)), then)
}

/// Save `bytes` as the file service saves them (`Files::save`: the desktop asks where with `request` and
/// writes the file, the browser opens its save picker or downloads them) and run `then` with the answer.
/// Returns as [`ask`] does.
pub(crate) fn save(
    app: &mut VectorcraftApp,
    request: PickRequest,
    bytes: Vec<u8>,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    start(app, owner, |files| files.save(request, bytes), PickReply::Save, None, then)
}

/// Like [`save`], but delivers a failed save to `then` as `Picked::Failed` regardless of the original
/// document's state and without activating it, so the requester can show the error.
pub(crate) fn save_with_failures(
    app: &mut VectorcraftApp,
    request: PickRequest,
    bytes: Vec<u8>,
    owner: Owner,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    start(app, owner, |files| files.save(request, bytes), PickReply::SaveWithFailures, None, then)
}

/// Asks the file service with `ask` and files `then` for its answer.
fn start(
    app: &mut VectorcraftApp,
    owner: Owner,
    ask: impl FnOnce(&dyn Files) -> PickId,
    reply: PickReply,
    current: Option<PickGuard>,
    then: impl FnOnce(&mut VectorcraftApp, Picked) -> Result<Value, String> + 'static,
) -> Value {
    let Some(host) = app.ui_ctx.as_ref().and_then(Host::try_of_ctx) else { return Value::Null };
    let ticket = ask(host.files());
    let doc = match owner {
        Owner::Document | Owner::MadeFile => app.session.active().map(|d| (d.uid, d.reverts)),
        Owner::Free => None,
    };
    let outlives_doc = owner == Owner::MadeFile;
    let (scope, automated) = (ScopeHandle::capture(), app.automation_asked());
    app.file_asks.waiting.push(Waiting { ticket, answer: None, reply, doc, outlives_doc, scope, automated, current, then: Box::new(then) });
    json!({ "pending": "fileDialog" })
}

/// Ask whether to replace the file `path`, which the save dialog did not ask about: it answered
/// `answered`, which the question names when it is another path, or the file was not there yet when it
/// closed. `then` runs once the user proceeds, and may replace the version that is there as they do
/// ([`ReplacePrompt`]).
/// Returns `{pending: "replaceFile"}`.
pub(crate) fn ask_replace(
    app: &mut VectorcraftApp,
    path: &str,
    answered: &str,
    then: impl FnOnce(&mut VectorcraftApp) -> Result<Value, String> + 'static,
) -> Value {
    let Some(dialogs) = app.dialogs() else { return Value::Null };
    let name = |p: &str| std::path::Path::new(p).file_name().map_or_else(|| p.to_string(), |n| n.to_string_lossy().into_owned());
    app.file_asks.next_question += 1;
    let answered = (answered != path).then(|| name(answered));
    let prompt = StandardPrompt::replace_file(name(path), answered).instance(("vectorcraft.replaceFile", app.file_asks.next_question));
    let prompt = ReplacePrompt::new(prompt, AskedFiles::of(app, &[path.to_string()]));
    let dialog = dialogs.with(|host| host.open(prompt));
    let (scope, automated) = (ScopeHandle::capture(), app.automation_asked());
    app.file_asks.replacing.push(Replacing {
        dialog,
        scope,
        automated,
        then: Box::new(then),
        #[cfg(not(target_arch = "wasm32"))]
        save_doc: None,
        follow: None,
    });
    json!({ "pending": REPLACE_FILE })
}

/// The `pending` reply of [`ask_replace`].
pub(crate) const REPLACE_FILE: &str = "replaceFile";

/// A parameter dialog's Browse button: show `pick` for `request` and give the dialog the path with
/// `then` ([`answer_path`] for a plain answer). A cancelled or unavailable dialog ends the request;
/// nothing happens once the dialog has closed.
pub(crate) fn browse(
    app: &mut VectorcraftApp,
    dialog: DialogId,
    request: PathRequest,
    pick: PickRequest,
    then: impl FnOnce(&mut VectorcraftApp, DialogId, String, PathBuf) + 'static,
) -> Value {
    let key = request.key;
    ask(app, pick, Owner::Free, move |app, picked| {
        let Some(dialogs) = app.dialogs() else { return Ok(Value::Null) };
        if dialogs.with(|host| host.get_by_id::<HostedParamDialog>(dialog).is_none()) {
            return Ok(Value::Null);
        }
        let path = match &picked {
            Picked::Paths(_) | Picked::Saved { .. } => picked.first_path(),
            _ => None,
        };
        match path {
            Some(path) => then(app, dialog, key, path),
            None => dialogs.with(|host| {
                if let Some(d) = host.get_mut_by_id::<HostedParamDialog>(dialog) {
                    d.cancel_requests();
                }
            }),
        }
        Ok(Value::Null)
    })
}

/// Give the open dialog `dialog` the path picked for its row `key`.
pub(crate) fn answer_path(app: &mut VectorcraftApp, dialog: DialogId, key: String, path: PathBuf) {
    let Some(dialogs) = app.dialogs() else { return };
    dialogs.with(|host| {
        if let Some(d) = host.get_mut_by_id::<HostedParamDialog>(dialog) {
            d.answer_path(key, path);
        }
    });
}

/// The file types of `list`, `(label, extensions)` as the engine lists them, as a picker offers them,
/// named in the interface language.
pub(crate) fn filters(list: &[(&str, &[&str])]) -> Vec<FileFilter> {
    filters_in(crate::i18n::current(), list)
}

/// [`filters`] with the names in `lang`: a label's `file-filter` row, else its plain row, else the
/// English label.
pub(crate) fn filters_in(lang: crate::i18n::Lang, list: &[(&str, &[&str])]) -> Vec<FileFilter> {
    list.iter().map(|&(name, extensions)| FileFilter::new(filter_name(lang, name), extensions)).collect()
}

/// The name a picker shows for the file type labeled `name` in `lang`.
pub(crate) fn filter_name(lang: crate::i18n::Lang, name: &str) -> &str {
    crate::i18n::tr_ctx(lang, "file-filter", name)
}

/// The English text of [`reverted`].
const REVERTED: &str = tl_later!("The drawing was reverted while its file dialog was open");

/// What the status bar says when the drawing a file dialog was asked for was reverted before it answered.
pub(crate) fn reverted() -> &'static str {
    tl!(REVERTED)
}

/// Why a request for drawing `uid` at revert count `reverts` can no longer receive its answer, in English: the
/// drawing is closed or was reverted since. `None` while it is still open at that revert count.
fn retired(app: &VectorcraftApp, uid: u64, reverts: u64) -> Option<&'static str> {
    match app.session.documents().iter().find(|d| d.uid == uid) {
        None => Some(CLOSED),
        Some(d) if d.reverts != reverts => Some(REVERTED),
        Some(_) => None,
    }
}

/// Makes drawing `uid` active again for a request made at its revert count `reverts`. The error says in English
/// why the drawing can no longer receive the answer ([`retired`]), or is that of `document.activate`.
pub(crate) fn return_to(app: &mut VectorcraftApp, (uid, reverts): (u64, u64)) -> Result<(), String> {
    match retired(app, uid, reverts) {
        Some(why) => Err(why.into()),
        None => activate(app, uid),
    }
}

/// Makes drawing `uid` active when it is open and another one is. The error is that of `document.activate`, such as
/// the refusal of commands while a plug-in runs.
fn activate(app: &mut VectorcraftApp, uid: u64) -> Result<(), String> {
    let index = app.session.documents().iter().position(|d| d.uid == uid);
    if let Some(i) = index
        && app.session.active_index() != index
    {
        app.run("document.activate", json!({ "index": i }))?;
    }
    Ok(())
}

/// Make the original drawing active before running a continuation. The status bar explains why
/// a closed drawing or a different loaded generation cannot receive the result.
fn on_document(app: &mut VectorcraftApp, uid: u64, generation: Option<u64>) -> bool {
    back_to(app, uid, generation, closed(), reverted())
}

/// Makes drawing `uid` active again, at its revert count `generation` when one is given. When the
/// drawing is closed, or was reverted since, the status bar shows `closed` or `reverted` and the
/// answer is false.
pub(crate) fn back_to(app: &mut VectorcraftApp, uid: u64, generation: Option<u64>, closed: &str, reverted: &str) -> bool {
    let Some(state) = app.session.documents().iter().find(|d| d.uid == uid) else {
        app.status(closed);
        return false;
    };
    if generation.is_some_and(|reverts| state.reverts != reverts) {
        app.status(reverted);
        return false;
    }
    if let Err(e) = activate(app, uid) {
        app.status(e);
        return false;
    }
    true
}

/// An `Err` other than "cancelled" from a continuation goes to the status line.
fn report(app: &mut VectorcraftApp, result: Result<Value, String>) {
    if let Err(e) = result
        && e != "cancelled"
    {
        app.status(e);
    }
}

/// Takes the answers that file dialogs have given since the last call, a save panel's with the versions that are there
/// now: [`poll`] goes on with an answer in a later pass, when another program can have written the file again. Returns
/// whether there was one.
pub(crate) fn take_answers(app: &mut VectorcraftApp) -> bool {
    let Some(host) = app.ui_ctx.as_ref().and_then(Host::try_of_ctx) else { return false };
    take_from(app, host.files())
}

/// [`take_answers`] from the file service `files`.
fn take_from(app: &mut VectorcraftApp, files: &dyn Files) -> bool {
    let asked: &VectorcraftApp = app;
    let take = |w: &Waiting| {
        let (picked, unasked) = files.take_answer_unasked(w.ticket)?;
        let own = match &picked {
            Picked::Saved { path, .. } => w.scope.clone().run(|| PickedOwn::at(asked, &path.to_string_lossy(), w.automated)),
            _ => PickedOwn::default(),
        };
        Some((picked, PanelAnswer { unasked, own }))
    };
    let taken: Vec<_> = asked.file_asks.waiting.iter().map(take).collect();
    let answered = taken.iter().any(Option::is_some);
    for (w, answer) in app.file_asks.waiting.iter_mut().zip(taken) {
        if answer.is_some() {
            w.answer = answer;
        }
    }
    answered
}

/// Once per frame, before the save flow's pump: run the continuations of the answered picks.
pub(crate) fn poll(app: &mut VectorcraftApp) {
    app.file_asks.automated = false;
    let Some(ctx) = app.ui_ctx.clone() else { return };
    let Some(host) = Host::try_of_ctx(&ctx) else { return };
    take_from(app, host.files());
    let mut answered = Vec::new();
    // Taken first: a continuation may ask again.
    for mut w in std::mem::take(&mut app.file_asks.waiting) {
        match w.answer.take() {
            Some(answer) => answered.push((w, answer)),
            None => app.file_asks.waiting.push(w),
        }
    }
    for (w, (picked, answer)) in answered {
        if w.current.is_some_and(|current| !current(app)) {
            continue;
        }
        let mut picked = match picked {
            Picked::Cancelled => continue,
            Picked::Failed(error) if matches!(w.reply, PickReply::Save) => {
                // The file service already had the bytes. It can report a failure without a drawing.
                report(app, Err(error));
                continue;
            }
            Picked::Unavailable(why) => {
                // The desktop says what gives it a file dialog; the browser has none for this kind of pick.
                #[cfg(not(target_arch = "wasm32"))]
                let why = Env::of_root(&ctx).words::<UnavailableWords>().sentence(&why);
                if !matches!(w.reply, PickReply::OpenWithPickerFailures) {
                    app.status(why);
                    continue;
                }
                Picked::Failed(why)
            }
            picked => picked,
        };
        let mut report_failure = matches!((w.reply, &picked), (PickReply::OpenWithPickerFailures | PickReply::SaveWithFailures, Picked::Failed(_)));
        let mut retired_by = None;
        if !report_failure
            && matches!(w.reply, PickReply::OpenWithPickerFailures)
            && let Some(why) = w.doc.and_then(|(uid, reverts)| retired(app, uid, reverts))
        {
            // A requester that takes picker failures also hears why its drawing retired the request, so it can show it.
            // It gets the English text, which it translates where it draws it.
            picked = Picked::Failed(why.into());
            retired_by = Some(why);
            report_failure = true;
        }
        let doc = w.doc.filter(|&(uid, reverts)| !w.outlives_doc || retired(app, uid, reverts).is_none());
        if !report_failure && doc.is_some_and(|(uid, reverts)| !on_document(app, uid, Some(reverts))) {
            continue;
        }
        let Waiting { scope, automated, then, .. } = w;
        let result = scope.run(|| as_automated(app, automated, |app| as_picked(app, answer, |app| then(app, picked))));
        // The status bar has no message row for this text, so it takes the translation, as `on_document` gives it.
        let result = match retired_by {
            Some(why) => result.map_err(|error| if error == why { tl!(why).into() } else { error }),
            None => result,
        };
        report(app, result);
    }
}

/// Once per frame on the dialog host: run what the answered replace questions allow, and the
/// replace-files question's command.
pub(crate) fn pump(app: &mut VectorcraftApp, _ctx: &egui::Context) {
    let Some(dialogs) = app.dialogs() else { return };
    let mut proceed = Vec::new();
    let mut open = Vec::new();
    let previous = std::mem::take(&mut app.file_asks.replacing);
    let shows_modal = dialogs.with(|host| {
        for r in previous {
            match host.take_by_id::<ReplacePrompt>(r.dialog) {
                Some(DialogResult::Ok((answer, allowed))) if answer.choice == PromptChoice::Proceed => proceed.push((r, allowed)),
                Some(_) => {}
                None if host.get_by_id::<ReplacePrompt>(r.dialog).is_some() => open.push(r),
                // Neither open nor holding a result: closed from outside.
                None => {}
            }
        }
        host.shows_modal()
    });
    let files = take_replace_answer(app);
    let new = std::mem::take(&mut app.saves.replace_asked);
    // The frame has opened a question asked before it, unless a modal dialog is open: with none, a question left
    // without an answer went with a window's replaced graphics context.
    if files.is_none() && !shows_modal && !new {
        for (_, number) in std::mem::take(&mut app.saves.replace_unanswered) {
            drop_asked(app, SaveQuestion::ReplaceFiles(number));
        }
    }
    app.file_asks.replacing.extend(open);
    for (asked, allowed) in proceed {
        let then = asked.then;
        let then = |app: &mut VectorcraftApp| allowed.run(app, then);
        let then = |app: &mut VectorcraftApp| match asked.follow {
            Some((uid, follow)) => crate::io::save::run_followed(app, uid, follow, |app| Some(then(app))).unwrap_or(Ok(Value::Null)),
            None => then(app),
        };
        let result = as_answered(app, asked.scope, asked.automated, then);
        report(app, result);
    }
    run_replace_answer(app, files);
}

/// The answer of the replace-files question, once, with that question; it then no longer counts as unanswered. The
/// questions open in the order asked, so one asked before the question answered or open now went with a window's
/// replaced graphics context: it is dropped with what follows its save.
fn take_replace_answer(app: &mut VectorcraftApp) -> Option<(DialogResult<ReplaceAnswer>, Option<SaveQuestion>)> {
    let dialogs = app.dialogs()?;
    let unanswered = &mut app.saves.replace_unanswered;
    let (question, files, open) = dialogs.with(|host| {
        let answered = unanswered.iter().find_map(|&(_, number)| {
            let files = host.take_by_id::<ReplaceFilesPrompt>(ReplaceFilesPrompt::id_of(number))?;
            Some((number, files))
        });
        // An answer to a question that no longer counts as unanswered still runs its command.
        let (question, files) = match answered {
            Some((number, files)) => (Some(number), Some(files)),
            None => (None, host.take_keyed::<ReplaceFilesPrompt>().map(|(files, _)| files)),
        };
        (question, files, host.get::<ReplaceFilesPrompt>().map(ReplaceFilesPrompt::number))
    });
    let first = question.or(open).unwrap_or(0);
    let mut lost = Vec::new();
    unanswered.retain(|(_, number)| {
        let left = Some(*number) != question;
        if left && *number < first {
            lost.push(*number);
        }
        left && *number >= first
    });
    for number in lost {
        drop_asked(app, SaveQuestion::ReplaceFiles(number));
    }
    Some((files?, question.map(SaveQuestion::ReplaceFiles)))
}

/// Settles the replace-files question that was answered since the last frame, for a command that reads
/// whether one is open before the next frame does.
pub(crate) fn settle_replace_answer(app: &mut VectorcraftApp) {
    let files = take_replace_answer(app);
    run_replace_answer(app, files);
}

/// Runs the replace-files question's command, and what follows the save that asked it, when `answered` allows it.
fn run_replace_answer(app: &mut VectorcraftApp, answered: Option<(DialogResult<ReplaceAnswer>, Option<SaveQuestion>)>) {
    let Some((files, question)) = answered else { return };
    if let DialogResult::Ok((mut answer, agreed)) = files
        && answer.choice == PromptChoice::Proceed
        && let Some(r) = answer.take_tag::<ReplaceFiles>()
        && on_document(app, r.doc, None)
    {
        let all: Vec<String> = r.files.iter().chain(&r.allowed).cloned().collect();
        crate::io::save::allow_replacing(app, &all);
        note_approved(app, &r.files, &agreed);
        let ReplaceFiles { scope, automated, picked, then, .. } = r;
        let then = |app: &mut VectorcraftApp| picked.and(&agreed).run(app, then);
        let result = as_answered(app, scope, automated, |app| match question {
            Some(question) => run_answered(app, question, false, then),
            None => then(app),
        });
        report(app, result);
    } else if let Some(question) = question {
        drop_asked(app, question);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use vectorcraft_engine::Session;

    #[test]
    fn no_dialog_can_open_where_the_file_service_has_no_picker() {
        const KINDS: [PickKind; 4] = [PickKind::Open, PickKind::OpenMany, PickKind::Save, PickKind::Folder];
        let can_each = |app: &VectorcraftApp| KINDS.map(|kind| can(app, kind));
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        assert!(!app.host.files().can_pick() && !app.host.files().browser_saves(), "the default service has no picker");
        assert_eq!(can_each(&app), [false; 4], "every pick would answer Cancelled");
        crate::tests::picks::scripted(&mut app);
        assert_eq!(can_each(&app), [true; 4], "a desktop picker opens every kind");
        let mut web = VectorcraftApp::new(Session::new(), Default::default());
        web.services.download = Some(Box::new(|_, _| Ok(())));
        crate::tests::picks::scripted_browser(&mut web);
        assert_eq!(can_each(&web), [true, true, false, false], "a browser picker only opens files");
    }

    #[test]
    fn the_web_shells_browser_picker_in_the_window_opens_files() {
        let mut web = VectorcraftApp::new(Session::new(), Default::default());
        web.services.download = Some(Box::new(|_, _| Ok(())));
        crate::tests::picks::scripted_web(&mut web);
        assert!(!web.host.files().can_pick() && !web.host.files().browser_saves(), "the app's own host keeps the default service");
        assert_eq!([can(&web, PickKind::Open), can(&web, PickKind::OpenMany)], [true; 2], "the window's browser picker opens files");
        assert_eq!([can(&web, PickKind::Save), can(&web, PickKind::Folder)], [false; 2], "the web opens no save or folder dialog");
    }

    #[test]
    fn the_desktop_picker_opens_every_kind_before_and_after_the_window_installs_it() {
        const KINDS: [PickKind; 4] = [PickKind::Open, PickKind::OpenMany, PickKind::Save, PickKind::Folder];
        let mut app = VectorcraftApp::new(Session::new(), Default::default());
        let files: Arc<dyn Files> = Arc::new(craft::host::ScriptedFiles::held());
        app.host = Arc::new(app.host.with_files(files));
        let ctx = crate::testing::ui_context();
        app.ui_ctx = Some(ctx.clone());
        assert!(Host::try_of_ctx(&ctx).is_none(), "the window has no host yet");
        assert_eq!(KINDS.map(|kind| can(&app, kind)), [true; 4], "the app's own host answers until the window has one");
        Host::clone(&app.host).install(&ctx);
        assert_eq!(KINDS.map(|kind| can(&app, kind)), [true; 4], "the window's host is the app's own on the desktop");
    }

    #[test]
    fn an_svg_picker_returns_to_its_opening_tab_only_if_that_drawing_was_not_reverted() {
        const SVG: &[u8] = br#"<svg xmlns="http://www.w3.org/2000/svg"><filter id="Shadow"><feOffset dx="2"/></filter></svg>"#;
        for revert in [true, false] {
            let mut app = crate::testing::windowed(VectorcraftApp::new(Session::new(), Default::default()));
            let picker = crate::tests::picks::scripted(&mut app);
            app.services.read = Some(Box::new(|path| std::fs::read(path).map_err(|e| e.to_string())));
            app.services.write = Some(Box::new(|path, bytes| std::fs::write(path, bytes).map_err(|e| e.to_string())));
            let dir = vectorcraft_testkit::TempDir::new("svg-picker-original-drawing");
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            app.run("file.saveAs", json!({"path": dir.join("filters.vectorcraft")})).unwrap();
            app.run("shape.rectangle", json!({"x": 10, "y": 10, "width": 20, "height": 20})).unwrap();
            let original = app.session.active().unwrap();
            let version = (original.uid, original.reverts);
            let pending = app.run("ui.importSvgFilter", json!({})).unwrap();
            assert_eq!(pending["pending"], json!("fileDialog"));
            if revert {
                app.run("file.revert", json!({"confirmed": true})).unwrap();
                let doc = app.session.active().unwrap();
                assert_eq!(doc.uid, version.0);
                assert_ne!(doc.reverts, version.1);
            }
            app.run("file.new", json!({"width": 100, "height": 100})).unwrap();
            picker.answer_contents(&[("shadow.svg", SVG)]);
            poll(&mut app);
            let docs = app.session.documents();
            assert!(docs[1].doc.svg_filters.is_empty());
            if revert {
                assert!(docs[0].doc.svg_filters.is_empty());
                assert_eq!(app.session.active_index(), Some(1));
            } else {
                assert_eq!(docs[0].doc.svg_filters[0].name, "Shadow");
                assert_eq!(app.session.active_index(), Some(0));
            }
        }
    }
}
