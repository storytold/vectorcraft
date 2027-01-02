//! Closing documents with unsaved changes. File → Close / Close All, a tab's ×, Close Others, Close to
//! the Right ([`tabs`]), Quit and the window's close button first ask Save / Don't Save / Cancel for
//! each document with unsaved edits (one question per document); Cancel stops the whole operation and a
//! cancelled Save As keeps the document open.
//!
//! The question is the framework's `HostedUnsavedChangesDialog` on the dialog host, and a `CloseGuard`
//! (`VectorcraftApp::closing`) decides what comes next. Agents answer it like any other dialog:
//! `ui.dialog.set {field: "choice", value: "dontSave"}` then `ui.dialog.confirm`, or
//! `ui.dialog.cancel`. [`pump`] reads the answer each frame.
//!
//! A close of a document whose file is still being written, and a Quit while any file is, is put off
//! ([`Waiting`]): the interface keeps drawing, and [`pump_waiting`] goes on with the close once the
//! writing is done. Work that has run [`export_progress::DELAY`] shows a prompt ([`WAITS`]) with
//! Cancel, which keeps the document open; Quit's can also quit without waiting. A question that the
//! writing ends with (whether to replace files) is answered before the close goes on. A control
//! client's close waits for the files before it replies. Quit also waits for a font that is being
//! installed or removed ([`background::look_up_to_the_end`]).

use std::sync::Arc;

use craft::quit::{CloseAnswer, CloseGuard, CloseScope, GuardStep};
use craft::ui::dialog::{DialogResult, HostedUnsavedChangesDialog, PromptChoice, StandardPrompt, UnsavedChangesDialog, dialog_id};
use serde_json::{Value, json};
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_engine::{ClosingAll, DocState};

use crate::closed_docs::{self, By};
use crate::{VectorcraftApp, background, export_progress, io};

mod tabs;
use tabs::Tabs;
pub(crate) use tabs::{CloseBeside, close_beside};

/// The `pending` value of the reply to a close that asks first (`{"pending": "saveChanges"}`); it
/// is not a dialog kind.
pub const KIND: &str = "saveChanges";

/// The `pending` value of the reply to a close that waits for files still being written.
const SAVING: &str = "saving";

/// The key of the prompt shown while a close or Quit waits for files still being written.
const WAITS: &str = "closeWaits";

/// How long the recovery copies made before the app closes wait for one being written in the background, and how long
/// Quit Without Waiting gives a font being installed or removed until it is written to the font store
/// ([`background::wait_awaited_within`]).
fn copy_wait() -> std::time::Duration {
    std::time::Duration::from_millis(if crate::under_test() { 100 } else { 2000 })
}

/// The prompt of a close that waits: Continue in Background hides it and the close still follows,
/// Quit Without Waiting quits now, and Cancel gives up the close.
pub(crate) struct WaitPrompt(pub(crate) StandardPrompt);

crate::dialogs::confirm::wrapped_dialog!(WaitPrompt, StandardPrompt, WAITS);

/// What continues after the asked document is answered.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Then {
    /// File → Close or a tab's ×: only the asked document.
    Close,
    /// Close Others or Close to the Right: these tabs, and the documents that have no other.
    CloseTabs(Arc<Tabs>),
    /// File → Close All.
    CloseAll,
    /// Quit or the window's close button.
    Quit,
    /// Quit Without Waiting: a document whose changes are all in the save being written and in a
    /// recovery copy is not asked about, and the recovery copies stay for the next launch.
    QuitNow,
}

impl Then {
    fn scope(&self) -> CloseScope {
        match self {
            Then::Close | Then::CloseTabs(_) | Then::CloseAll => CloseScope::Close,
            Then::Quit | Then::QuitNow => CloseScope::Quit,
        }
    }

    /// Whether the operation closes document `uid`, when it is not one of a single document.
    fn takes(&self, app: &VectorcraftApp, uid: u64) -> bool {
        match self {
            Then::CloseTabs(tabs) => tabs.closes(app, uid),
            _ => true,
        }
    }
}

/// The closes that wait for files still being written.
#[derive(Default)]
pub(crate) struct Waiting {
    /// The documents (by [`DocState::uid`]) File › Close or a tab's × closes once their files are written.
    docs: Vec<u64>,
    /// The tabs each Close Others or Close to the Right closes once the files of their documents are written, and who
    /// asked for it.
    tabs: Vec<(Arc<Tabs>, By)>,
    /// Close All or Quit, once every file it waits for is written.
    all: Option<Then>,
    /// The documents as they were when a person asked for the Close All or Quit in `all`, so that those of them that a
    /// close of their own closes first are listed for reopening with the rest.
    began: Option<ClosingAll>,
    /// Those of them that no person asked for ([`By::Other`]).
    by_others: Vec<Subject>,
    /// What the open prompt is about.
    prompt: Option<Subject>,
    /// The open prompt is about a font being installed or removed, and no file.
    prompt_font: bool,
    /// What Continue in Background hid the prompt of.
    hidden: Option<Subject>,
    /// Quit Without Waiting: the window closes at the host's next request.
    quit_now: bool,
    /// Quit went through in this frame, whatever the status bar shows since.
    finished: bool,
    /// The window was asked to close and can't show a question ([`close_unseen`]).
    unseen: bool,
}

/// What a waiting close is for, and the one document it closes, if one.
type Subject = (Then, Option<u64>);

impl Waiting {
    /// Is a close put off?
    pub(crate) fn any(&self) -> bool {
        self.all.is_some() || !self.docs.is_empty() || !self.tabs.is_empty()
    }

    /// Puts the close of `tabs` that `by` asked for off. When it waits already, it is the person's once a person asks.
    fn add_tabs(&mut self, tabs: &Arc<Tabs>, by: By) {
        match self.tabs.iter_mut().find(|(waiting, _)| waiting == tabs) {
            Some((_, asked)) if matches!(asked, By::Other) => *asked = by,
            Some(_) => {}
            None => self.tabs.push((Arc::clone(tabs), by)),
        }
    }

    /// Does a Close All or Quit wait that a person asked for?
    fn all_by_person(&self) -> bool {
        self.all.is_some() && self.by_others.iter().all(|other| other.1.is_some())
    }

    /// Does a File › Close or a tab's × of document `uid` wait that a person asked for?
    fn one_by_person(&self, uid: u64) -> bool {
        self.docs.contains(&uid) && self.by_others.iter().all(|other| other.1 != Some(uid))
    }

    /// Who asked for the waiting close of document `doc`, or of all of them, which goes on now. A Close All or Quit that
    /// a person still waits for closes `doc` too, so it is theirs.
    fn take_by(&mut self, doc: Option<u64>) -> By {
        let all_by_person = self.all_by_person();
        let waiting = self.by_others.len();
        self.by_others.retain(|other| other.1 != doc);
        if all_by_person {
            By::Person(self.began.clone())
        } else if self.by_others.len() < waiting {
            By::Other
        } else {
            By::Person(self.began.take().filter(|_| doc.is_none()))
        }
    }

    /// Does the window close without asking?
    pub(crate) fn quit_now(&self) -> bool {
        self.quit_now
    }

    /// Has a Quit gone through, so that the host closes the window?
    pub(crate) fn quits(&self) -> bool {
        self.quit_now || self.finished
    }

    /// Does the window, which can't show a question, close once every file is written?
    pub(crate) fn unseen(&self) -> bool {
        self.unseen
    }
}

/// A close operation that is asking: the guard over documents with unsaved edits (by [`DocState::uid`])
/// and what the operation does once they are answered.
pub(crate) struct Closing {
    guard: CloseGuard<u64>,
    /// For [`Then::Close`] and [`Then::CloseTabs`], the uid of the document that was in front before
    /// the question showed the asked one: once the asked document closes, that document is in front
    /// again while it is still open. None when its window closes too.
    front: Option<u64>,
    then: Then,
    /// Who asked for the operation, whoever answers its questions.
    by: By,
    /// The documents that a person asked to close one by one while an operation on more than one, which no person asked
    /// for, was closing them.
    by_person: Vec<u64>,
    /// The document whose save ends in a later frame (its Save As, a replace question or its write).
    saving: Option<u64>,
    /// That save has written its file ([`save_written`]).
    written: bool,
    /// The file-access scope and automation flag of the caller that gave the last answer, or asked to close before one
    /// came: what goes on in a later frame ([`finish_save`]) runs under them. The save it waits for narrows them
    /// ([`save_goes_on`]).
    answered: (ScopeHandle, bool),
}

impl Closing {
    /// Who document `uid` closes for when the operation closes it now: a person who asked for that document or whose waiting
    /// close closes it too ([`closes_now`]), or else who asked for the operation.
    fn by_of(&self, app: &mut VectorcraftApp, uid: u64) -> By {
        let by = if self.by_person.contains(&uid) { By::Person(None) } else { self.by.clone() };
        closes_now(app, by, &(Then::Close, Some(uid)))
    }

    /// The index of document `uid`, while it is open and the operation closes it: Close Others and Close to the Right
    /// leave one that got another window since.
    fn position(&self, app: &VectorcraftApp, uid: u64) -> Option<usize> {
        position(app, uid).filter(|_| self.then.takes(app, uid))
    }

    /// The operation goes on after a wait: its Close All or Quit takes the documents and the tabs as they are now.
    fn goes_on(&mut self, app: &VectorcraftApp) {
        if let By::Person(Some(began)) = &mut self.by {
            app.session.closing_all_goes_on(began);
        }
    }
}

/// `by` asks for the close `subject`. When that is a person and the close in progress has it `covered`, what they asked
/// for closes for them. A Close Others or Close to the Right waits in any case, and [`closes_now`] finds it there.
fn join_closing(app: &mut VectorcraftApp, subject: &Subject, by: &By, covered: bool) {
    let By::Person(all) = by else { return };
    let Some(closing) = app.closing.as_mut().filter(|closing| covered && matches!(closing.by, By::Other)) else { return };
    match subject {
        (Then::CloseTabs(_), None) => {}
        (_, None) => {
            closing.by = By::Person(Some(all.clone().unwrap_or_else(|| app.session.closing_all())));
            closing.by_person.clear();
        }
        (_, Some(_)) if closing.then == Then::Close => closing.by = By::Person(None),
        (_, Some(uid)) if !closing.by_person.contains(uid) => closing.by_person.push(*uid),
        (_, Some(_)) => {}
    }
}

/// The file-access scope and automation flag of the caller.
fn access(app: &VectorcraftApp) -> (ScopeHandle, bool) {
    (ScopeHandle::capture(), app.automation_asked())
}

/// Nothing closes while a file dialog's sheet is on the window (macOS): what asked for it runs
/// again when it answers. (Elsewhere the dialog is a window of its own, and closing goes on.)
pub(crate) fn refuse_while_picking(app: &VectorcraftApp) -> Result<(), String> {
    if app.file_sheet_open() { Err(crate::file_asks::busy().into()) } else { Ok(()) }
}

/// Finishes an edit the active tool is computing on another thread (a Shape Builder merge) and
/// applies it, before a close decides whether there is anything left to save and before a menu
/// command runs.
pub(crate) fn finish_tool_edit(app: &mut VectorcraftApp) {
    let r = app.session.finish_tool_edit();
    crate::canvas::apply_requests(app, r);
}

/// Waits for the files being written in the background, then [`finish_tool_edit`]: for a caller that
/// has to answer at once ([`crate::apple_events`]). A queued save that opens a question brings its
/// document to the front; otherwise the front document stays in front.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish_pending(app: &mut VectorcraftApp) {
    background::wait_all(app);
    finish_tool_edit(app);
}

/// [`finish_pending`] before document `uid` closes, which waits only when a file of that document is being
/// written or queued ([`background::wait_for_files_of`]).
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn finish_pending_of(app: &mut VectorcraftApp, uid: u64) {
    background::wait_for_files_of(app, uid);
    finish_tool_edit(app);
}

/// Whether the close `subject` closes the open document `uid`.
fn closes(app: &VectorcraftApp, subject: &Subject, uid: u64) -> bool {
    subject.1.map_or_else(|| subject.0.takes(app, uid), |doc| doc == uid)
}

/// Whether the files a close follows are still being written: those of the documents it closes, and every one for
/// Quit, which also follows a font being installed or removed. Quit Without Waiting follows none.
fn writing(app: &VectorcraftApp, subject: &Subject) -> bool {
    let bg = &app.background;
    match subject {
        (_, Some(uid)) => bg.writes_for(*uid),
        (Then::QuitNow, None) => false,
        (Then::Quit, None) => !bg.idle(),
        (then, None) => app.session.documents().iter().any(|d| bg.writes_for(d.uid) && then.takes(app, d.uid)),
    }
}

/// The document whose Save answer the close in progress waits for while its file is being compared, asked about or written.
fn answer_writing(app: &VectorcraftApp) -> Option<u64> {
    let saving = app.closing.as_ref().and_then(|c| c.saving);
    saving.filter(|uid| app.background.writes_for(*uid) || io::save::checking(app, *uid) || io::save::asks(app, *uid))
}

/// Whether the prompt's close waits: its files are being written, or its Save answer's file is being compared.
fn waits_for(app: &VectorcraftApp, about: &Subject) -> bool {
    writing(app, about) || about.1.is_some() && about.1 == answer_writing(app)
}

/// When what the prompt's close waits for started. A comparison whose save could not go on under the prompt is left out:
/// that of a document behind another one, or of one with a drag or a preview in it ([`io::save::held`]).
fn waiting_since(app: &VectorcraftApp, about: &Subject) -> Option<f64> {
    let front = app.session.active().map(|d| d.uid);
    let compared = about.1.filter(|uid| front == Some(*uid) && !io::save::held(app, *uid));
    compared.and_then(|uid| io::save::checking_since(app, uid)).or_else(|| app.background.oldest())
}

/// Whether the close in progress, which waits for a save of document `doc` or asks about it, already
/// closes what `subject` closes.
fn covered(app: &VectorcraftApp, subject: &Subject, doc: Option<u64>) -> bool {
    app.closing.as_ref().is_some_and(|c| {
        doc.is_some()
            && match &c.then {
                Then::Quit | Then::QuitNow => true,
                Then::CloseAll => subject.0.scope() == CloseScope::Close,
                Then::CloseTabs(tabs) => tabs.cover(app, subject),
                Then::Close => subject.1 == doc,
            }
    })
}

/// The document that an open question about unsaved changes is about, for a Close Others or Close to the Right, which
/// follows the answer. Any other close takes the place of the one that asks.
fn question_before(app: &VectorcraftApp, subject: &Subject) -> Option<u64> {
    let asking = app.closing.as_ref().filter(|closing| closing.saving.is_none() && matches!(subject.0, Then::CloseTabs(_)))?;
    asking.guard.current().copied()
}

/// Puts the close `subject` off while the files it follows, or the Save answer of a close before it,
/// are still being written, or while a question comes before it ([`question_before`]) → its reply. A
/// control client waits for the files first, and the close before it goes on. When that one then asks
/// about unsaved changes, this one follows the answer. While a save or export of a document it closes
/// asks about replacing files, or any does while the close before it still waits, that one is not
/// written yet: the client's close is given up and the reply is `{pending: "replaceFiles"}`.
fn put_off(app: &mut VectorcraftApp, subject: Subject, by: &By) -> Option<Value> {
    let mut asked = question_before(app, &subject);
    if background::answers_client(app) {
        // Its answer to a replace question may be younger than the last frame.
        crate::file_asks::settle_replace_answer(app);
        let answered = answer_writing(app);
        if let Some(uid) = answered {
            io::save::finish_check(app, uid);
        }
        if writing(app, &subject) || answered.is_some() {
            if subject.0 == Then::Quit {
                background::wait_before_quit(app);
            } else {
                background::wait_all(app);
            }
        }
        if let Some(uid) = answered {
            finish_save(app, uid);
            // The document was edited since, or Close All or Quit goes on with the next one.
            asked = app.closing.as_ref().is_some_and(|closing| closing.saving.is_none()).then_some(uid);
        }
        // A close before it that still waits for its Save answer is not replaced by this one.
        let saving = app.closing.as_ref().is_some_and(|closing| closing.saving.is_some());
        let follows = |(doc, _): &(u64, u64)| saving || closes(app, &subject, *doc);
        if asked.is_none() && app.saves.replace_unanswered.iter().any(follows) {
            return Some(json!({ "pending": crate::dialogs::confirm::REPLACE_FILES }));
        }
        if asked.is_none() && !writing(app, &subject) && answer_writing(app).is_none() {
            return None;
        }
    }
    if asked.is_none() && !writing(app, &subject) && (subject.0 == Then::QuitNow || answer_writing(app).is_none()) {
        return None;
    }
    let doc = asked.or_else(|| app.closing.as_ref().and_then(|closing| closing.saving));
    let covered = covered(app, &subject, doc);
    join_closing(app, &subject, by, covered);
    match subject {
        (Then::CloseTabs(tabs), None) => {
            // A covered close still waits because the earlier close may stop at a document this one keeps.
            let by = by.clone().begin_all(app);
            app.close_waits.add_tabs(&tabs, by);
        }
        subject => wait(app, subject, by, covered),
    }
    // Closing again shows the prompt that Continue in Background hid.
    app.close_waits.hidden = None;
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    let pending = match asked {
        Some(_) => KIND,
        None if answer_writing(app).is_some_and(|uid| io::save::asks(app, uid)) => io::save::CHANGED_ON_DISK,
        None => SAVING,
    };
    Some(json!({ "pending": pending }))
}

/// Puts the close `subject` that `by` asked for, of one document or of all, on the list of those that wait, unless the
/// close in progress has it `covered`.
fn wait(app: &mut VectorcraftApp, subject: Subject, by: &By, covered: bool) {
    let waiting = &mut app.close_waits;
    let waits_already = subject.1.map_or(waiting.all.is_some(), |uid| waiting.docs.contains(&uid));
    match by {
        // A person's close of the same documents counts, whoever asked first.
        By::Person(_) => waiting.by_others.retain(|other| other.1 != subject.1),
        By::Other if !covered && !waits_already => waiting.by_others.push(subject.clone()),
        By::Other => {}
    }
    if subject.1.is_none() && !covered {
        if waiting.all.is_none() {
            waiting.began = None;
        }
        if let By::Person(all) = by
            && waiting.began.is_none()
        {
            waiting.began = Some(all.clone().unwrap_or_else(|| app.session.closing_all()));
        }
    }
    match subject {
        _ if covered => {}
        (_, Some(uid)) if waiting.docs.contains(&uid) => {}
        (_, Some(uid)) => waiting.docs.push(uid),
        // Quit closes everything Close All would.
        (then, None) if waiting.all != Some(Then::Quit) => waiting.all = Some(then),
        _ => {}
    }
}

/// Whether the window's close waits for files still being written: Quit goes on once they are.
pub(crate) fn quit_waits(app: &mut VectorcraftApp) -> bool {
    let by = By::now(app);
    put_off(app, (Then::Quit, None), &by).is_some()
}

/// What the prompt is about now: a close whose Save answer is being written, else Close All or
/// Quit, else the first document that waits to close, else the first Close Others or Close to the
/// Right that waits. A Quit asked for during the close whose answer is being written shows its own
/// choices.
fn subject(app: &VectorcraftApp) -> Option<Subject> {
    let waiting = &app.close_waits;
    if let Some(closing) = &app.closing {
        let then = waiting.all.as_ref().filter(|then| **then == Then::Quit).unwrap_or(&closing.then);
        return closing.saving.map(|uid| (then.clone(), Some(uid)));
    }
    let doc = || waiting.docs.first().map(|uid| (Then::Close, Some(*uid)));
    let tabs = || waiting.tabs.first().map(|(tabs, _)| (Then::CloseTabs(Arc::clone(tabs)), None));
    waiting.all.clone().map(|then| (then, None)).or_else(doc).or_else(tabs)
}

/// Goes on with the closes that wait for files once those are written, and shows, reads and
/// dismisses their prompt. It runs once per frame, also while the window is hidden.
pub(crate) fn pump_waiting(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.session.script_running() {
        return;
    }
    app.close_waits.finished = false;
    read_prompt(app);
    // Continue in Background also hides the write that starts once the comparison ends.
    if let (Some((_, Some(uid))), Some(saving)) = (&app.close_waits.hidden, answer_writing(app))
        && *uid == saving
    {
        app.background.hide_saves_of(saving);
    }
    let waits = subject(app).filter(|s| waits_for(app, s));
    // Queued work starts only while no dialog is open over its document, so the prompt goes once no job is left before it.
    let now = waits.as_ref().filter(|s| waiting_since(app, s).is_some());
    // Queued work of another document does not cut into typing either, and a close ends the typing.
    // A comparison is not queued work: it leaves the typing alone.
    let queued = now.is_none() && waits.as_ref().is_some_and(|s| writing(app, s));
    if queued && app.session.active().is_some_and(|d| d.interaction.as_ref().is_some_and(|it| it.label == "Typing")) {
        crate::panels::character::end_typing(app);
        ctx.request_repaint();
    }
    // Once only a font is left, the prompt opens again to say so.
    let font = app.background.only_awaits();
    if app.close_waits.prompt.as_ref().is_some_and(|shown| now != Some(shown) || app.close_waits.prompt_font != font) {
        app.close_waits.prompt = None;
        if let Some(dialogs) = app.dialogs() {
            dialogs.with(|h| {
                h.cancel_by_id(ctx, dialog_id(WAITS));
                let _ = h.take::<WaitPrompt>();
            });
        }
    }
    if app.close_waits.unseen && app.background.idle() {
        quit_unseen(app);
    }
    if go_on(app) {
        ctx.request_repaint();
    }
    show_prompt(app, ctx);
}

/// Whether a question, a menu, a file dialog or a drag keeps a document from closing under it. A
/// dialog that waited behind another one, such as the message about an export that failed under the
/// prompt of a waiting close, counts too: it opens in the next frame drawn. The question whether to
/// replace the files of a save or export counts until it is answered, also beside a script's palette.
fn interrupted(app: &VectorcraftApp) -> bool {
    let dragging = app.canvas.grab.is_some() || app.session.active().is_some_and(|d| d.interaction.as_ref().is_some_and(|it| it.label != "Typing"));
    let queued = || app.dialogs().is_some_and(|d| d.with(|h| !h.is_empty() && h.open_dialogs().is_empty()));
    dragging || app.file_dialog_open() || app.asking_dialog_open() || !app.saves.replace_unanswered.is_empty() || queued()
}

/// Starts one close that no longer waits → whether there was one. It waits while it would be
/// [`interrupted`], and while a save of its document compares the file.
fn go_on(app: &mut VectorcraftApp) -> bool {
    if !app.close_waits.any() || app.closing.is_some() || interrupted(app) {
        return false;
    }
    let ready = |app: &VectorcraftApp, s: &Subject| {
        let comparing = app.session.documents().iter().any(|d| io::save::checking(app, d.uid) && closes(app, s, d.uid));
        !comparing && !writing(app, s)
    };
    let at = app.close_waits.docs.iter().position(|uid| ready(app, &(Then::Close, Some(*uid))));
    let tabs_at = app.close_waits.tabs.iter().position(|(tabs, _)| ready(app, &(Then::CloseTabs(Arc::clone(tabs)), None)));
    if let Some(began) = &mut app.close_waits.began {
        app.session.closing_all_goes_on(began);
    }
    let r = if let Some(at) = at {
        let uid = app.close_waits.docs.remove(at);
        let by = app.close_waits.take_by(Some(uid));
        position(app, uid).map_or(Ok(Value::Null), |i| close_by(app, i, by))
    } else if let Some(at) = tabs_at {
        let (tabs, mut by) = app.close_waits.tabs.remove(at);
        if let By::Person(Some(began)) = &mut by {
            app.session.closing_all_goes_on(began);
        }
        close_all_then(app, Then::CloseTabs(tabs), by)
    } else if let Some(then) = app.close_waits.all.clone().filter(|then| ready(app, &(then.clone(), None))) {
        app.close_waits.all = None;
        let by = app.close_waits.take_by(None);
        close_all_then(app, then, by)
    } else {
        return false;
    };
    app.close_waits.hidden = None;
    if let Err(e) = r {
        app.status(e);
    }
    true
}

/// Shows the prompt of the first waiting close once the work it waits for has run
/// [`export_progress::DELAY`] seconds and nothing else asks.
fn show_prompt(app: &mut VectorcraftApp, ctx: &egui::Context) {
    let Some(about) = subject(app).filter(|s| waits_for(app, s)) else { return };
    let waiting = &app.close_waits;
    if waiting.prompt.is_some() || waiting.hidden.as_ref() == Some(&about) || app.asking_dialog_open() || app.file_dialog_open() {
        return;
    }
    let Some(started) = waiting_since(app, &about) else { return };
    let age = export_progress::now(app) - started;
    if age < export_progress::DELAY {
        ctx.request_repaint_after(std::time::Duration::from_secs_f64(export_progress::DELAY - age));
        return;
    }
    let Some(dialogs) = app.dialogs() else { return };
    let prompt = wait_prompt(app, &about);
    dialogs.with(|h| h.open(WaitPrompt(prompt)));
    app.close_waits.prompt = Some(about);
    app.close_waits.prompt_font = app.background.only_awaits();
    ctx.request_repaint();
}

/// The prompt of the waiting close `about`, naming the first document it waits for, or a font when that is all.
fn wait_prompt(app: &VectorcraftApp, about: &Subject) -> StandardPrompt {
    let waits = |d: &&DocState| (about.1.is_some() || app.background.writes_for(d.uid)) && closes(app, about, d.uid);
    let font = app.background.only_awaits();
    let message = match app.session.documents().iter().find(waits) {
        Some(doc) => crate::i18n::fmt(tl!("“{name}” is still being saved or exported."), &[("name", &doc.title())]),
        None if font => tl!("A font is still being installed or removed.").to_owned(),
        None => tl!("Files are still being written.").to_owned(),
    };
    let quits = about.0.scope() == CloseScope::Quit;
    let what = match about.0 {
        Then::Close => tl!("The document closes once its file is written."),
        Then::CloseTabs(_) | Then::CloseAll => tl!("The documents close once their files are written."),
        Then::Quit | Then::QuitNow if font => {
            tl!("The app quits once that is done. If you quit without waiting, the font may not be installed or removed.")
        }
        Then::Quit | Then::QuitNow => {
            tl!("The app quits once the files are written. If you quit without waiting, changes that are not written yet may be lost.")
        }
    };
    let prompt = StandardPrompt::custom(message).paragraph(what).button(PromptChoice::Proceed, tl!("Continue in Background"));
    let prompt = if quits { prompt.button(PromptChoice::Alternate, tl!("Quit Without Waiting")) } else { prompt };
    prompt.button(PromptChoice::Cancel, tl!("Cancel"))
}

/// Gives up the waiting closes that would close document `uid`, which stays open: Close All or Quit, and each Close Others
/// or Close to the Right that closes the document. Without a document all of these are given up.
fn give_up_several(app: &mut VectorcraftApp, uid: Option<u64>) {
    app.close_waits.all = None;
    give_up_tabs(app, uid);
}

/// The part of [`give_up_several`] for Close Others and Close to the Right.
fn give_up_tabs(app: &mut VectorcraftApp, uid: Option<u64>) {
    let tabs = std::mem::take(&mut app.close_waits.tabs);
    let left = tabs.into_iter().filter(|(tabs, _)| uid.is_some_and(|uid| !tabs.closes(app, uid))).collect();
    app.close_waits.tabs = left;
}

/// Does what the button pressed in the prompt says; closing the prompt counts as Cancel. The save or
/// export goes on whatever the answer.
fn read_prompt(app: &mut VectorcraftApp) {
    let Some(about) = app.close_waits.prompt.clone() else { return };
    let Some(dialogs) = app.dialogs() else { return };
    let (result, open) = dialogs.with(|h| (h.take::<WaitPrompt>(), h.is_open::<WaitPrompt>()));
    let Some(result) = result else {
        if !open {
            // It went with a window's replaced graphics context: it shows again.
            app.close_waits.prompt = None;
        }
        return;
    };
    app.close_waits.prompt = None;
    match result {
        DialogResult::Ok(answer) if answer.choice == PromptChoice::Proceed => {
            app.close_waits.hidden = Some(about);
            app.background.hide_saves();
            app.background.hide_exports();
        }
        DialogResult::Ok(answer) if answer.choice == PromptChoice::Alternate => {
            app.closing = None;
            app.close_waits = Waiting::default();
            let by = By::now(app);
            if let Err(e) = close_all_then(app, Then::QuitNow, by) {
                app.status(e);
            }
        }
        _ => match about {
            (then, Some(uid)) => {
                if app.closing.as_ref().is_some_and(|c| c.saving == Some(uid)) {
                    app.closing = None;
                    if then != Then::Close {
                        app.close_waits.all = None;
                    }
                } else {
                    app.close_waits.docs.retain(|d| *d != uid);
                }
                give_up_tabs(app, Some(uid));
            }
            (Then::CloseTabs(tabs), None) => app.close_waits.tabs.retain(|(waiting, _)| *waiting != tabs),
            (_, None) => app.close_waits.all = None,
        },
    }
}

/// The window can't show a question any more ([`VectorcraftApp::graphics_lost`]) and was asked to
/// close: it closes once every file is written, or at once when it is asked again.
pub(crate) fn close_unseen(app: &mut VectorcraftApp) {
    if app.close_waits.unseen || app.background.idle() {
        quit_unseen(app);
    } else {
        app.close_waits.unseen = true;
    }
}

fn quit_unseen(app: &mut VectorcraftApp) {
    if !any_dirty(app) && app.background.idle() {
        // Nothing unsaved is left: no recovery copies either.
        vectorcraft_engine::cmd::recovery::forget_all(&mut app.session);
    } else {
        copy_changes(app);
        background::wait_awaited_within(app, copy_wait());
    }
    app.close_waits.quit_now = true;
    app.status("quit");
}

/// Writes recovery copies of the changes made since the last ones, before the app closes without a
/// question about them. A copy still being written in the background may never end: they wait for it
/// for [`copy_wait`] at most.
fn copy_changes(app: &mut VectorcraftApp) {
    if let Err(e) = vectorcraft_engine::cmd::recovery::save_within(&mut app.session, copy_wait()) {
        log::warn!("vectorcraft: no recovery copies before quitting: {e}");
    }
}

/// The drawing or its SVG Source editor has edits that still need saving.
pub(crate) fn has_unsaved_changes(app: &VectorcraftApp, doc: &DocState) -> bool {
    doc.is_dirty() || app.ui.svg_source_editor.dirty_for(doc.uid)
}

/// File → Close (or a tab's ×) for document `i`. While its file is being written the document stays
/// and closes in a later frame: the reply is `{pending: "saving"}`. A document a person closes can be
/// reopened ([`closed_docs`]).
pub fn close(app: &mut VectorcraftApp, i: usize) -> Result<Value, String> {
    let by = By::now(app);
    close_by(app, i, by)
}

/// Who closes what the close `subject` closes, when `by` asks for it and nothing holds it: the person, while their Close
/// All or Quit waits, or a Close Others or Close to the Right of theirs that closes all of it too, or their close of that
/// one document. A close of one document that the person asks for then belongs to the one of more that waits as well.
fn closes_now(app: &mut VectorcraftApp, by: By, subject: &Subject) -> By {
    if matches!(by, By::Person(Some(_))) {
        return by;
    }
    let theirs = |(tabs, by): &(Arc<Tabs>, By)| matches!(by, By::Person(_)) && tabs.cover(app, subject);
    let tabs_at = app.close_waits.tabs.iter().position(theirs);
    let waiting = &mut app.close_waits;
    let began = if waiting.all_by_person() {
        waiting.began.as_mut()
    } else {
        tabs_at.and_then(|at| waiting.tabs.get_mut(at)).and_then(|(_, by)| match by {
            By::Person(began) => began.as_mut(),
            By::Other => None,
        })
    };
    let Some(began) = began else {
        let waits = matches!(by, By::Other) && subject.1.is_some_and(|uid| app.close_waits.one_by_person(uid));
        return if waits { By::Person(Some(app.session.closing_all().before_step())) } else { by };
    };
    app.session.closing_all_goes_on(began);
    By::Person(Some(began.before_step()))
}

fn close_by(app: &mut VectorcraftApp, i: usize, by: By) -> Result<Value, String> {
    refuse_while_picking(app)?;
    let uid = app.session.documents().get(i).ok_or("no such document")?.uid;
    let subject = (Then::Close, Some(uid));
    if let Some(waits) = put_off(app, subject.clone(), &by) {
        return Ok(waits);
    }
    let by = closes_now(app, by, &subject);
    finish_tool_edit(app);
    let i = position(app, uid).ok_or("no such document")?;
    let doc = app.session.documents().get(i).ok_or("no such document")?;
    if !has_unsaved_changes(app, doc) {
        return close_now(app, i, None, &by);
    }
    let front = app.session.active().map(|d| d.uid).filter(|front| *front != uid);
    ask(app, i, Then::Close, by, front)
}

/// Closes document `i` without asking and without any unsaved edits it has, as Don't Save does, for a
/// caller that already has that answer ([`crate::apple_events`]). The front document stays in front, and
/// a close the person started for other documents goes on. A document with a file that is queued and
/// cannot be written yet stays open. The closed document is not listed for reopening.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn close_discarding(app: &mut VectorcraftApp, i: usize) -> Result<Value, String> {
    refuse_while_picking(app)?;
    let uid = app.session.documents().get(i).ok_or("no such document")?.uid;
    finish_pending_of(app, uid);
    if app.background.writes_for(uid) {
        return Err("Not closed: a file of the document waits to be written.".into());
    }
    let i = position(app, uid).ok_or("no such document")?;
    let front = app.session.active().map(|d| d.uid);
    close_now(app, i, front, &By::Other)
}

/// File → Close All (`then` = `closeAll`) or Quit (`quit`): ask about documents with unsaved edits, or
/// finish once none is left. While files are being written it goes on in a later frame: the reply is
/// `{pending: "saving"}`.
pub fn close_all(app: &mut VectorcraftApp, then: &str) -> Result<Value, String> {
    let by = By::now(app);
    close_all_then(app, if then == "quit" { Then::Quit } else { Then::CloseAll }, by)
}

/// Must document `d` be asked about before `then` closes it? Quit Without Waiting asks about every modified
/// document but one whose changes are all in the save being written, or comparing its file, and in a recovery copy.
fn must_ask(app: &VectorcraftApp, d: &DocState, then: &Then) -> bool {
    let kept = || {
        (app.background.saves_content(d) || io::save::checking(app, d.uid))
            && d.recovery.as_ref().is_some_and(|copy| d.same_content(&copy.doc))
            && !app.ui.svg_source_editor.dirty_for(d.uid)
    };
    has_unsaved_changes(app, d) && then.takes(app, d.uid) && !(*then == Then::QuitNow && kept())
}

fn close_all_then(app: &mut VectorcraftApp, then: Then, by: By) -> Result<Value, String> {
    close_several(app, then, by, None)
}

/// [`close_all_then`], for the operation `started` when it starts over.
fn close_several(app: &mut VectorcraftApp, then: Then, by: By, started: Option<&Closing>) -> Result<Value, String> {
    refuse_while_picking(app)?;
    let subject = (then.clone(), None);
    if let Some(waits) = put_off(app, subject.clone(), &by) {
        return Ok(waits);
    }
    finish_tool_edit(app);
    let by = closes_now(app, by, &subject).begin_all(app);
    // The questions show the documents they are about, so what was in front is known before the first one.
    let front = match (started, &then) {
        (Some(started), _) => started.front,
        (None, Then::CloseTabs(tabs)) => crate::doc_windows::current(app).filter(|w| !tabs.has(app, *w)).and(app.session.active()).map(|d| d.uid),
        (None, _) => None,
    };
    // The save that is not waited for may never end.
    if then == Then::QuitNow {
        copy_changes(app);
    }
    if let Some(i) = app.session.documents().iter().position(|d| must_ask(app, d, &then)) {
        return ask(app, i, then, by, front);
    }
    if let Then::CloseTabs(tabs) = &then {
        return tabs::close_tabs(app, tabs, front, &by);
    }
    if then == Then::QuitNow {
        background::wait_awaited_within(app, copy_wait());
        // What is still being written may not end up saved: its recovery copies stay.
        app.close_waits.quit_now = true;
        app.status("quit");
        return Ok(Value::Null);
    }
    if then == Then::Quit {
        // Nothing unsaved is left: no recovery copies either.
        vectorcraft_engine::cmd::recovery::forget_all(&mut app.session);
        // The host closes the window, and no tab closes before it does.
        app.close_waits.tabs.clear();
        app.close_waits.finished = true;
        app.status("quit");
        return Ok(Value::Null);
    }
    let documents: Vec<usize> = (0..app.session.documents().len()).collect();
    close_documents(app, &documents, Some(("file.closeAll", json!({}))), &by)?;
    Ok(json!({ "closed": documents.len() }))
}

/// Does any open document have unsaved edits, including SVG Source drafts?
pub fn any_dirty(app: &VectorcraftApp) -> bool {
    app.session.documents().iter().any(|d| has_unsaved_changes(app, d))
}

/// The index of the open document with `uid`: documents may close while a question is open.
fn position(app: &VectorcraftApp, uid: u64) -> Option<usize> {
    app.session.documents().iter().position(|d| d.uid == uid)
}

/// Starts the operation at document `i` and asks about it. A single close asks only about `i`;
/// the others ask about every document they close that has unsaved edits, from `i` on. Document
/// `front` is in front again afterwards ([`Closing::front`]).
fn ask(app: &mut VectorcraftApp, i: usize, then: Then, by: By, front: Option<u64>) -> Result<Value, String> {
    let docs = app.session.documents();
    let uid = docs.get(i).ok_or("no such document")?.uid;
    let uids = if then == Then::Close { vec![uid] } else { docs.iter().skip(i).filter(|d| must_ask(app, d, &then)).map(|d| d.uid).collect() };
    let guard = CloseGuard::new(then.scope(), uids);
    show_question(app, &guard, uid)?;
    app.closing = Some(Closing { guard, front, then, by, by_person: vec![], saving: None, written: false, answered: access(app) });
    // Continue in Background was the answer about an earlier close of the document.
    if app.close_waits.hidden.as_ref().is_some_and(|(_, hidden)| *hidden == Some(uid)) {
        app.close_waits.hidden = None;
    }
    Ok(json!({ "pending": KIND }))
}

/// Shows document `uid` and opens the question about it on the dialog host.
fn show_question(app: &mut VectorcraftApp, guard: &CloseGuard<u64>, uid: u64) -> Result<(), String> {
    let i = position(app, uid).ok_or("no such document")?;
    app.session.set_active(i);
    let name = app.session.documents().get(i).map(|d| d.title()).ok_or("no such document")?;
    let (scope, remaining) = (guard.scope(), guard.remaining());
    // PLAN: assumed `VectorcraftApp::dialogs() -> Option<handle>` whose `with(|host: &mut DialogHost| ..)` runs on the host (wg.S1).
    let dialogs = app.dialogs().ok_or("no window")?;
    dialogs.with(|h| {
        h.open(HostedUnsavedChangesDialog::new(UnsavedChangesDialog::new(scope, name).remaining(remaining)));
    });
    Ok(())
}

/// Close document `i` through the engine command; [`VectorcraftApp::sync_views`] drops its view.
/// When `front` names a document that is still open, that document is in front afterwards.
fn close_now(app: &mut VectorcraftApp, i: usize, front: Option<u64>, by: &By) -> Result<Value, String> {
    let r = closed_docs::closing(app, by, Some(i), |session| session.execute("file.close", &json!({ "index": i }))).map_err(|e| e.to_string())?;
    if let Some(j) = front.and_then(|uid| position(app, uid)) {
        app.session.set_active(j);
    }
    app.sync_views();
    if app.session.tool_id() == "artboard"
        && let Some(n) = app.session.active().map(|d| d.doc.artboards.len())
    {
        // Closing recreates the tool; restore the surviving document's displayed board.
        let selected = crate::panels::artboards::selected(app, n);
        crate::panels::artboards::select(app, selected);
    }
    Ok(r)
}

/// Closes `documents`, which are in tab order, without asking, for `by` or for the person whose waiting close closes a
/// document too ([`closes_now`]). `command` is the engine's command that closes the same ones, if there is one, with its
/// params: it runs when they all close for `by`, so the journal and an action that is being recorded get the one step that
/// was asked for. Otherwise each document closes in a step of its own. Without documents there is no step.
fn close_documents(app: &mut VectorcraftApp, documents: &[usize], command: Option<(&str, Value)>, by: &By) -> Result<(), String> {
    if documents.is_empty() {
        return Ok(());
    }
    let by_of = |app: &mut VectorcraftApp, i: usize| {
        let uid = app.session.documents().get(i).map(|d| d.uid);
        closes_now(app, by.clone(), &(Then::Close, uid))
    };
    let apart = matches!(by, By::Other) && documents.iter().any(|i| matches!(by_of(app, *i), By::Person(_)));
    if let Some((id, params)) = command.filter(|_| !apart) {
        let r = closed_docs::closing(app, by, None, |session| session.execute(id, &params));
        app.sync_views();
        return r.map(drop).map_err(|e| e.to_string());
    }
    for i in documents.iter().rev() {
        let by = by_of(app, *i);
        close_now(app, *i, None, &by)?;
    }
    Ok(())
}

/// Saves document `i` and closes it. `false` when the save asked first (replacing a file that
/// would lose what opening it left out, or that another app changed), compares its file or is still
/// being written: the document stays open and the guard waits.
fn save_then_close(app: &mut VectorcraftApp, i: usize, front: Option<u64>, by: &By) -> Result<bool, String> {
    app.session.set_active(i);
    let r = io::save::save_before_close(app)?;
    close_if_saved(app, i, front, by, &r)
}

/// Closes document `i` after the save that replied `r`, once its file is written. `false` while the
/// save waits on a dialog or is written in the background. If drawing edits or a source draft remain
/// unsaved, the document stays open and this returns an error.
fn close_if_saved(app: &mut VectorcraftApp, i: usize, front: Option<u64>, by: &By, r: &Value) -> Result<bool, String> {
    if r.get("pending").is_some() || r["background"] == true {
        return Ok(false);
    }
    if let Some(doc) = app.session.documents().get(i).filter(|d| has_unsaved_changes(app, d)) {
        return Err(unsaved_close_status(app, doc));
    }
    close_now(app, i, front, by)?;
    Ok(true)
}

fn unsaved_close_status(app: &VectorcraftApp, doc: &DocState) -> String {
    if app.ui.svg_source_editor.dirty_for(doc.uid) {
        return tl!("The document is still open because its SVG Source draft is unsaved. Open SVG Source to review the draft.").to_owned();
    }
    format!("{}: not saved, so not closed", doc.title())
}

/// Reads the answer to the open question and carries the operation on. An error stops the
/// operation (the document stays open) and is reported in the status line.
pub(crate) fn pump(app: &mut VectorcraftApp, ctx: &egui::Context) {
    if app.closing.is_none() {
        return;
    }
    if let Some(uid) = app.closing.as_ref().and_then(|c| c.saving) {
        finish_save(app, uid);
        ctx.request_repaint();
        return;
    }
    let Some(result) = app.dialogs().and_then(|d| d.with(|h| h.take::<HostedUnsavedChangesDialog>())) else { return };
    let Some(mut closing) = app.closing.take() else { return };
    closing.goes_on(app);
    closing.answered = access(app);
    // Closed from outside: the same as Cancel.
    let (answer, all) = result.ok().map_or((CloseAnswer::Cancel, false), |a| (a.answer, a.apply_to_all));
    let asked = closing.guard.current().copied();
    let step = if all { closing.guard.answer_all(answer) } else { closing.guard.answer(answer) };
    if answer == CloseAnswer::Cancel {
        give_up_several(app, asked);
    }
    advance(app, closing, asked, step);
    ctx.request_repaint();
}

/// Notes that document `uid` was saved under the file-access scope in force, `automated` for a control request, for the
/// close that waits for its save: when a request saved it, or answered what its save asked, the documents the close goes
/// on to keep to the request's file access as well. A save that was refused changes nothing.
pub(crate) fn save_goes_on(app: &mut VectorcraftApp, uid: u64, automated: bool) {
    if let Some(closing) = app.closing.as_mut().filter(|c| c.saving == Some(uid)) {
        let (scope, was_automated) = &mut closing.answered;
        *scope = scope.clone().within_current();
        *was_automated |= automated;
    }
}

/// Notes that a save of document `uid` to its own file is written, for the close that waits for it.
pub(crate) fn save_written(app: &mut VectorcraftApp, uid: u64) {
    if let Some(closing) = app.closing.as_mut().filter(|c| c.saving == Some(uid)) {
        closing.written = true;
    }
}

/// The operation `closing`, which closes more than one document, starts over with the documents still open. Unless it is
/// Quit, it closes the unchanged ones that a person asked for one by one, for that person.
fn close_the_rest(app: &mut VectorcraftApp, closing: &Closing) -> Result<Value, String> {
    for uid in closing.by_person.iter().filter(|_| closing.then.scope() == CloseScope::Close) {
        if let Some(i) = closing.position(app, *uid)
            && app.session.documents().get(i).is_some_and(|d| !has_unsaved_changes(app, d))
        {
            close_by(app, i, By::Person(None))?;
        }
    }
    let r = close_several(app, closing.then.clone(), closing.by.clone(), Some(closing))?;
    let waits = match &closing.then {
        Then::CloseTabs(tabs) => app.close_waits.tabs.iter().any(|(waiting, _)| waiting == tabs),
        _ => app.close_waits.all == Some(Then::CloseAll),
    };
    if let Some(asked) = &mut app.closing {
        asked.by_person.clone_from(&closing.by_person);
    } else if waits {
        // It waits for another file: what the person asked for waits as a close of its own, which goes first.
        let waits = |uid: &&u64| !app.close_waits.docs.contains(uid) && closing.position(app, **uid).is_some();
        let theirs: Vec<u64> = closing.by_person.iter().filter(waits).copied().collect();
        app.close_waits.docs.extend(theirs);
    }
    Ok(r)
}

/// Asks about document `uid` again: it was edited while the file of its Save answer was written.
fn ask_again(app: &mut VectorcraftApp, uid: u64, closing: &Closing) {
    let r = match (&closing.then, position(app, uid)) {
        (Then::Close, Some(i)) => ask(app, i, Then::Close, closing.by.clone(), closing.front),
        (Then::Close, None) => return,
        _ => close_the_rest(app, closing),
    };
    if let Err(e) = r {
        app.status(e);
    }
}

/// The save of document `uid` that a Save answer started and that waited on a later frame: once the
/// document is saved it closes and the operation goes on; while its dialog, the comparison of its
/// file or its write is still running, or a dialog or a drag is in the way, it waits; edited since, it
/// is asked about again; given up (its Save As cancelled) the document stays open and the operation
/// stops.
fn finish_save(app: &mut VectorcraftApp, uid: u64) {
    if app.background.writes_for(uid) || interrupted(app) {
        return;
    }
    finish_tool_edit(app);
    let doc = app.session.documents().iter().find(|d| d.uid == uid);
    let unsaved = doc.filter(|d| has_unsaved_changes(app, d));
    let asking = app.dialogs().is_some_and(|d| d.with(|h| !h.open_dialogs().is_empty()));
    if unsaved.is_some() && (asking || io::save::checking(app, uid)) {
        return;
    }
    let edited = unsaved.is_some() && !app.ui.svg_source_editor.dirty_for(uid);
    let failure = unsaved.map(|d| unsaved_close_status(app, d));
    let Some(mut closing) = app.closing.take() else { return };
    closing.goes_on(app);
    let (scope, automated) = closing.answered.clone();
    if closing.written && edited {
        scope.run(|| app.after_reply(automated, |app| ask_again(app, uid, &closing)));
        return;
    }
    closing.saving = None;
    scope.run(|| app.after_reply(automated, |app| after_save(app, uid, closing, failure)));
}

/// Closes document `uid`, whose save ended with `failure` or none, and carries the operation on.
fn after_save(app: &mut VectorcraftApp, uid: u64, mut closing: Closing, failure: Option<String>) {
    let by = closing.by_of(app, uid);
    let step = match (closing.position(app, uid), failure) {
        (Some(i), None) => match close_now(app, i, closing.front, &by) {
            Ok(_) => closing.guard.saved(),
            Err(e) => {
                app.status(e);
                return;
            }
        },
        (None, _) => closing.guard.saved(),
        (Some(_), Some(status)) => {
            app.status(status);
            closing.guard.save_failed()
        }
    };
    advance(app, closing, Some(uid), step);
}

/// Acts on `step`, which followed from the answer about document `uid` or its save, until the guard asks a question
/// again, waits, or stops. A close of more than one document that stops also ends those asked for while its Save answer
/// was being written that close the document it stopped at ([`give_up_several`]).
fn advance(app: &mut VectorcraftApp, closing: Closing, uid: Option<u64>, step: GuardStep<u64>) {
    let several = closing.then != Then::Close;
    if let Err(Stopped(at)) = carry_on(app, closing, uid, step)
        && several
    {
        give_up_several(app, at);
    }
}

/// A close was canceled or failed at this document, or as it closed the rest.
struct Stopped(Option<u64>);

/// Does what [`advance`] says.
fn carry_on(app: &mut VectorcraftApp, mut closing: Closing, uid: Option<u64>, mut step: GuardStep<u64>) -> Result<(), Stopped> {
    loop {
        step = match step {
            GuardStep::Cancelled => return Err(Stopped(uid)),
            GuardStep::Finished => {
                if closing.then != Then::Close
                    && let Err(e) = close_the_rest(app, &closing)
                {
                    app.status(e);
                    return Err(Stopped(None));
                }
                return Ok(());
            }
            GuardStep::Ask(uid) => match closing.position(app, uid) {
                // Closed meanwhile: there is nothing to ask about.
                None => closing.guard.discarded(),
                Some(_) => {
                    if let Err(e) = show_question(app, &closing.guard, uid) {
                        app.status(e);
                        return Err(Stopped(Some(uid)));
                    }
                    app.closing = Some(closing);
                    return Ok(());
                }
            },
            GuardStep::Discard(uid) => {
                let by = closing.by_of(app, uid);
                if let Some(i) = closing.position(app, uid)
                    && let Err(e) = close_now(app, i, closing.front, &by)
                {
                    app.status(e);
                    return Err(Stopped(Some(uid)));
                }
                closing.guard.discarded()
            }
            GuardStep::Save(uid) => {
                let by = closing.by_of(app, uid);
                match closing.position(app, uid).map(|i| save_then_close(app, i, closing.front, &by)) {
                    None | Some(Ok(true)) => closing.guard.saved(),
                    // Save As or the replace-file question is open, or the file is being written: the
                    // guard stays in `saving`.
                    Some(Ok(false)) => {
                        closing.saving = Some(uid);
                        closing.written = false;
                        app.closing = Some(closing);
                        return Ok(());
                    }
                    Some(Err(e)) => {
                        app.status(e);
                        return Err(Stopped(Some(uid)));
                    }
                }
            }
        };
    }
}

/// One frame of the app, so it has its dialog host.
#[cfg(test)]
pub(crate) fn ready_for_test(app: &mut VectorcraftApp) -> egui::Context {
    let ctx = crate::testing::ui_context();
    crate::testing::app_frame(app, &ctx, egui::RawInput::default());
    ctx
}

/// Close of document `uid` answered with Save, and the save already started on its own (as the OK
/// of the import-loss question starts it): the operation waits for that save.
#[cfg(test)]
pub(crate) fn saving_for_test(app: &mut VectorcraftApp, uid: u64) {
    let mut guard = CloseGuard::new(Then::Close.scope(), vec![uid]);
    let _ = guard.answer(CloseAnswer::Save);
    let by = By::Person(None);
    let answered = access(app);
    app.closing = Some(Closing { guard, front: None, then: Then::Close, by, by_person: vec![], saving: Some(uid), written: false, answered });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::panels::svg_source::stage_draft_for_test;
    use crate::tests_picks::{Picker, poll, scripted};
    use vectorcraft_engine::Session;

    include!("tests/support/unsaved/tests.rs");

    /// The window's first frame, then a file service whose picks the test answers and a writer that
    /// records the paths written.
    fn ready_with_picks(app: &mut VectorcraftApp) -> (egui::Context, Picker) {
        let ctx = ready_for_test(app);
        let picker = scripted(app);
        (ctx, picker)
    }

    /// Save As picks `out.vectorcraft`, and what it asked runs.
    fn save_as_out(app: &mut VectorcraftApp, ctx: &egui::Context, picker: &Picker) {
        picker.answer_saved("out.vectorcraft", None);
        poll(app, ctx);
        pump(app, ctx);
    }

    fn docs(app: &VectorcraftApp) -> usize {
        app.session.documents().len()
    }

    /// The index of the document the open question asks about.
    fn pending(app: &VectorcraftApp) -> Option<usize> {
        let uid = *app.closing.as_ref()?.guard.current()?;
        position(app, uid)
    }

    fn question_open(app: &VectorcraftApp) -> bool {
        app.dialogs().is_some_and(|d| d.with(|h| h.is_open::<HostedUnsavedChangesDialog>()))
    }

    /// Answers the open question on the host as its button would, then runs the pump.
    fn answer(app: &mut VectorcraftApp, ctx: &egui::Context, answer: CloseAnswer) {
        app.dialogs().unwrap().with(|h| {
            h.get_mut::<HostedUnsavedChangesDialog>().unwrap().set_answer(answer);
            assert!(h.confirm::<HostedUnsavedChangesDialog>(ctx), "a question is open");
        });
        pump(app, ctx);
    }

    /// Three documents, A clean, B modified and C clean, with A in front: their uids.
    fn front_and_modified_background_tab(app: &mut VectorcraftApp) -> [u64; 3] {
        new_doc(app, false);
        new_doc(app, true);
        new_doc(app, false);
        app.session.set_active(0);
        let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
        [uids[0], uids[1], uids[2]]
    }

    fn front_uid(app: &VectorcraftApp) -> Option<u64> {
        app.session.active().map(|d| d.uid)
    }

    const OTHERS: &str = "file.closeOthers";
    const TO_THE_RIGHT: &str = "file.closeToTheRight";

    /// The first letters of the open documents' names, in tab order, and that of the document in front.
    fn open_and_front(app: &VectorcraftApp) -> (String, Option<char>) {
        let letter = |d: &DocState| d.title().chars().next();
        (app.session.documents().iter().filter_map(letter).collect(), app.session.active().and_then(letter))
    }

    /// Documents A to D, each saved to a file of its name. A, B and C have changed since, and A is in front.
    fn four_saved(app: &mut VectorcraftApp) -> (egui::Context, Picker) {
        let ready = ready_with_picks(app);
        app.session.prefs.background_save = false;
        for (name, changed) in [("A", true), ("B", true), ("C", true), ("D", false)] {
            new_doc(app, false);
            app.run("file.saveAs", json!({ "path": format!("{name}.vectorcraft") })).unwrap();
            if changed {
                app.run("shape.rectangle", json!({ "x": 0, "y": 0, "width": 10, "height": 10 })).unwrap();
            }
        }
        app.session.set_active(0);
        ready
    }

    /// Close Others and Close to the Right ask about each changed document they close, in tab order, and Cancel leaves the
    /// rest open. The document in front stays there unless it closes: then the one they are asked for comes to the front.
    /// That one keeps its changes, and nothing asks about them.
    #[test]
    fn close_others_and_close_to_the_right_ask_about_each_changed_document() {
        use CloseAnswer::{Cancel, DontSave, Save};
        let rows: [(&str, &[CloseAnswer], &str, char, &str); _] = [
            (OTHERS, &[DontSave, DontSave], "B", 'B', ""),
            (OTHERS, &[Save, DontSave], "B", 'B', "A.vectorcraft"),
            (OTHERS, &[Save, Cancel], "BCD", 'C', "A.vectorcraft"),
            (OTHERS, &[Cancel], "ABCD", 'A', ""),
            (TO_THE_RIGHT, &[Save], "AB", 'A', "C.vectorcraft"),
            (TO_THE_RIGHT, &[Cancel], "ABCD", 'C', ""),
        ];
        for (command, answers, left, front, saved) in rows {
            let case = format!("{command} answered {answers:?}");
            let mut app = app();
            let (ctx, picker) = four_saved(&mut app);
            let before = picker.written().len();
            assert_eq!(app.run(command, json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }), "{case}");
            for given in answers {
                answer(&mut app, &ctx, *given);
            }
            assert!(!question_open(&app) && app.closing.is_none(), "{case}");
            assert_eq!(open_and_front(&app), (left.to_owned(), Some(front)), "{case}");
            assert_eq!(picker.written()[before..].join(" "), saved, "{case}");
            let kept = app.session.documents().iter().find(|d| d.title().starts_with('B'));
            assert!(kept.is_some_and(DocState::is_dirty), "{case}: B keeps its changes");
        }
    }

    /// Apply to All answers for the documents that Close Others closes. The one that stays is not saved.
    #[test]
    fn apply_to_all_answers_for_the_documents_that_close_others_closes() {
        let mut app = app();
        let (ctx, picker) = four_saved(&mut app);
        let before = picker.written().len();
        assert_eq!(app.run(OTHERS, json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }));
        let fields = json!([{ "field": "choice", "value": "save" }, { "field": "applyToAll", "value": true }]);
        let (request, _) = craft::automation::ControlRequest::new("ui.dialog.set", json!({ "fields": fields, "action": "confirm" }));
        let craft::automation::Reply::Done(reply) = crate::control::handle(&mut app, &ctx, &request) else { panic!("the dialog answers at once") };
        assert_eq!(reply["result"]["dialog"]["fields"]["applyToAll"], true, "{reply}");
        pump(&mut app, &ctx);
        assert_eq!(open_and_front(&app), ("B".to_owned(), Some('B')));
        assert!(app.session.documents()[0].is_dirty());
        assert_eq!(picker.written()[before..], ["A.vectorcraft", "C.vectorcraft"]);
    }

    /// Close Others follows the answer to a question that is open, which goes on asking about its own document.
    #[test]
    fn close_others_follows_the_answer_to_an_open_question() {
        let mut app = app();
        let (ctx, _) = four_saved(&mut app);
        for (command, params) in [("file.close", json!({ "index": 2 })), (OTHERS, json!({ "index": 1 }))] {
            assert_eq!(app.run(command, params).unwrap(), json!({ "pending": KIND }), "{command}");
            assert_eq!(pending(&app), Some(2), "{command}");
        }
        for left in ["ABD", "B"] {
            answer(&mut app, &ctx, CloseAnswer::DontSave);
            assert_eq!(open_and_front(&app).0, left);
            // The waiting close goes on in a frame, and asks about A.
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        }
        assert!(!question_open(&app) && !app.close_waits.any());
    }

    /// A document that a saved step's Close Others closes can be reopened when a person's Close Others, which waits for the
    /// answer to its question, closes that document too. The person's then goes on and asks about the last one it closes.
    #[test]
    fn a_saved_steps_close_others_lists_what_a_persons_waiting_one_closes_too() {
        for given in [CloseAnswer::DontSave, CloseAnswer::Save] {
            let mut app = app();
            let (ctx, _) = four_saved(&mut app);
            let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
            assert_eq!(app.replay(OTHERS, json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }), "{given:?}");
            assert_eq!(app.run(OTHERS, json!({ "index": 2 })).unwrap(), json!({ "pending": KIND }), "{given:?}");
            // The questions about A and C. Only the step closes C.
            for answered in [given, CloseAnswer::DontSave] {
                answer(&mut app, &ctx, answered);
            }
            assert_eq!(open_and_front(&app).0, "B", "{given:?}");
            let listed: Vec<u64> = app.session.closed_documents().iter().map(|c| c.uid()).collect();
            assert_eq!(listed, [uids[0], uids[3]], "{given:?}: A and D");
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
            assert_eq!(pending(&app), Some(0), "{given:?}: the question about B");
        }
    }

    /// Cancel at a document stops the close that asked about it. A Close to the Right that waits and leaves that document
    /// open goes on, also when the canceled close would have closed the same tabs.
    #[test]
    fn close_to_the_right_goes_on_after_cancel_at_a_document_it_keeps() {
        let mut app = app();
        let (ctx, _) = four_saved(&mut app);
        for command in [OTHERS, TO_THE_RIGHT] {
            assert_eq!(app.run(command, json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }), "{command}");
            assert_eq!(pending(&app), Some(0), "{command}");
        }
        answer(&mut app, &ctx, CloseAnswer::Cancel);
        crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
        assert!(question_open(&app));
        assert_eq!(pending(&app), Some(2));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!(open_and_front(&app).0, "AB");
    }

    /// A tab that moves to a floating window while Close to the Right asks stays open with its changes, and nothing asks
    /// about it.
    #[test]
    fn close_to_the_right_keeps_a_tab_that_floats_during_the_question() {
        let mut app = app();
        let (ctx, _) = four_saved(&mut app);
        let floating = app.session.documents()[2].uid;
        assert_eq!(app.run(TO_THE_RIGHT, json!({ "index": 0 })).unwrap(), json!({ "pending": KIND }));
        assert_eq!(pending(&app), Some(1));
        app.run("window.arrange.floatInWindow", json!({ "index": 2 })).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert!(!question_open(&app) && app.closing.is_none());
        assert_eq!(open_and_front(&app).0, "AC");
        let i = position(&app, floating).unwrap();
        assert!(crate::doc_windows::is_floating(&app, i));
        assert!(app.session.documents()[i].is_dirty());
    }

    /// Once Quit has gone through, a Close Others that was asked for during its questions closes nothing.
    #[test]
    fn quit_ends_a_close_others_asked_for_during_its_questions() {
        let mut app = app();
        let (ctx, _) = four_saved(&mut app);
        for (command, params) in [("app.quit", json!({})), (OTHERS, json!({ "index": 1 }))] {
            assert_eq!(app.run(command, params).unwrap(), json!({ "pending": KIND }), "{command}");
        }
        for _ in 0..3 {
            answer(&mut app, &ctx, CloseAnswer::DontSave);
        }
        assert!(app.quits() && !app.close_waits.any());
        assert_eq!(open_and_front(&app).0, "D");
    }

    /// Replaying a close with an array of parameters leaves all documents open and reports an error.
    #[test]
    fn closes_refuse_params_that_are_not_an_object() {
        let mut app = app();
        for _ in 0..2 {
            new_doc(&mut app, false);
        }
        for command in ["file.close", OTHERS, TO_THE_RIGHT] {
            let error = app.replay(command, json!([1])).unwrap_err();
            assert!(error.contains("the params must be an object"), "{command}: {error}");
            assert_eq!(docs(&app), 2, "{command}");
        }
    }

    /// A null `index` or `view` closes nothing and is an error. In a saved step it reads as left out, so the step closes the
    /// tabs beside the current one.
    #[test]
    fn close_others_and_close_to_the_right_take_a_null_only_in_a_saved_step() {
        for (command, key) in [(OTHERS, "index"), (OTHERS, "view"), (TO_THE_RIGHT, "index"), (TO_THE_RIGHT, "view")] {
            let mut app = app();
            for _ in 0..3 {
                new_doc(&mut app, false);
            }
            app.session.set_active(0);
            let params = json!({ key: null });
            let error = app.run(command, params.clone()).unwrap_err();
            assert!(error.contains(&format!("`{key}`")), "{command} {params}: {error}");
            assert_eq!(docs(&app), 3, "{command} {params}");
            assert_eq!(app.replay(command, params.clone()).unwrap(), json!({ "closed": 2 }), "{command} {params}");
        }
    }

    /// A key that Close Others and Close to the Right do not know is an error that names it, and nothing closes.
    #[test]
    fn close_others_and_close_to_the_right_refuse_a_key_they_do_not_know() {
        for close in [CloseBeside::Others, CloseBeside::ToTheRight] {
            let mut app = app();
            for _ in 0..2 {
                new_doc(&mut app, false);
            }
            app.session.set_active(0);
            let error = close_beside(&mut app, close, &json!({ "indxe": 0 })).unwrap_err();
            assert!(error.contains("`indxe`"), "{close:?}: {error}");
            assert_eq!(docs(&app), 2, "{close:?}");
        }
    }

    /// What opens while the question is up stays open: another document, and another window of a document that was about to
    /// close, which then keeps its changes.
    #[test]
    fn what_opens_during_the_question_of_close_others_stays_open() {
        let mut app = app();
        let (ctx, _) = four_saved(&mut app);
        assert_eq!(app.run(OTHERS, json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }));
        app.run("window.newWindow", json!({})).unwrap();
        app.run("file.new", json!({ "width": 100, "height": 100, "name": "E" })).unwrap();
        // The questions about A and C.
        for _ in 0..2 {
            answer(&mut app, &ctx, CloseAnswer::DontSave);
        }
        assert_eq!(open_and_front(&app), ("ABE".to_owned(), Some('B')));
        assert!(app.session.documents()[0].is_dirty());
        assert_eq!(crate::doc_windows::views::windows(&app), [(0, 1), (1, 1), (2, 1)]);
    }

    /// Where the engine's command closes the same documents, that one step goes into the journal. It names its document
    /// unless it was asked for the current tab. Nothing to close is no step.
    #[test]
    fn close_others_and_close_to_the_right_are_one_step_of_the_journal() {
        let (one, tab) = (json!({ "index": 1 }), json!({ "index": 1, "view": 1 }));
        for (command, front, params, step) in [
            (OTHERS, 1, json!({}), json!({})),
            (OTHERS, 1, tab.clone(), json!({})),
            (OTHERS, 1, one.clone(), one.clone()),
            (OTHERS, 0, tab.clone(), one.clone()),
            (TO_THE_RIGHT, 1, json!({}), json!({})),
            (TO_THE_RIGHT, 0, tab.clone(), one.clone()),
            (TO_THE_RIGHT, 3, tab, one),
        ] {
            let case = format!("{command} {params} with document {front} in front");
            let mut app = app();
            for _ in 0..4 {
                new_doc(&mut app, false);
            }
            app.session.set_active(front);
            let from = app.session.journal.len();
            app.run(command, params).unwrap();
            assert_eq!(app.session.journal.since(from), [(command.to_owned(), step)], "{case}");
            let last = docs(&app) - 1;
            assert_eq!(app.run(command, json!({ "index": last })).unwrap(), json!({ "closed": 0 }), "{case}");
            assert_eq!(app.session.journal.len(), from + 1, "{case}");
        }
    }

    /// A document has two windows, and the first is current. The step has no parameters only when the close was asked for
    /// that window: played again, such a step closes the other window too.
    #[test]
    fn the_step_of_close_others_names_the_document_of_a_window_that_is_not_current() {
        let (view, whole) = (|n: u32| json!({ "index": 0, "view": n }), json!({ "index": 0 }));
        for (command, params, step) in [
            (OTHERS, view(1), json!({})),
            (OTHERS, view(2), whole.clone()),
            (OTHERS, whole.clone(), whole.clone()),
            (TO_THE_RIGHT, view(1), json!({})),
            (TO_THE_RIGHT, view(2), whole),
        ] {
            let case = format!("{command} {params}");
            let mut app = app();
            new_doc(&mut app, false);
            app.run("window.newWindow", json!({})).unwrap();
            new_doc(&mut app, false);
            crate::doc_windows::views::show_window(&mut app, (0, 1));
            let from = app.session.journal.len();
            app.run(command, params).unwrap();
            assert_eq!(app.session.journal.since(from), [(command.to_owned(), step)], "{case}");
            assert_eq!(docs(&app), 1, "{case}");
        }
    }

    /// When Close to the Right closes the tab in front, the last tab of its document takes the place, also while that
    /// document shows a floating window.
    #[test]
    fn close_to_the_right_of_a_document_brings_a_tab_of_it_to_the_front() {
        use crate::doc_windows::views::{current, windows};
        let mut app = app();
        new_doc(&mut app, false);
        app.run("window.newWindow", json!({})).unwrap();
        app.run("window.arrange.floatInWindow", json!({ "index": 0, "view": 2 })).unwrap();
        new_doc(&mut app, false);
        assert_eq!(current(&app), Some((1, 1)));
        assert_eq!(app.run(TO_THE_RIGHT, json!({ "index": 0 })).unwrap(), json!({ "closed": 1 }));
        assert_eq!((windows(&app), current(&app)), (vec![(0, 1), (0, 2)], Some((0, 1))));
    }

    /// Each window of a document is a tab of its own. Close Others and Close to the Right keep the window they are asked
    /// for, or every window of the document without `view`, and ask nothing about a document that keeps a window.
    #[test]
    fn close_others_and_close_to_the_right_tell_the_windows_of_a_document_apart() {
        use crate::doc_windows::views::{view, view_mut, windows};
        for (command, params, zooms, documents, closed) in [
            (OTHERS, json!({ "index": 0, "view": 2 }), vec![2.0], 1, 3),
            (OTHERS, json!({ "index": 0 }), vec![1.0, 2.0, 3.0], 1, 1),
            (TO_THE_RIGHT, json!({ "index": 0, "view": 2 }), vec![1.0, 2.0], 1, 2),
            (TO_THE_RIGHT, json!({ "index": 0 }), vec![1.0, 2.0, 3.0], 1, 1),
            (TO_THE_RIGHT, json!({}), vec![1.0, 2.0, 3.0], 2, 0),
        ] {
            let case = format!("{command} {params}");
            let mut app = app();
            new_doc(&mut app, true);
            for _ in 0..2 {
                app.run("window.newWindow", json!({})).unwrap();
            }
            new_doc(&mut app, false);
            for n in 1..=3 {
                view_mut(&mut app, (0, n)).unwrap().zoom = f64::from(n);
            }
            assert_eq!(app.run(command, params).unwrap(), json!({ "closed": closed }), "{case}");
            let left: Vec<f64> = windows(&app).into_iter().filter(|w| w.0 == 0).map(|w| view(&app, w).unwrap().zoom).collect();
            assert_eq!((left, docs(&app)), (zooms, documents), "{case}");
            assert!(app.session.documents()[0].is_dirty(), "{case}");
        }
    }

    /// With only a view number, Close Others keeps that view of the current document, and Close to the Right keeps
    /// that view and its earlier tabs.
    #[test]
    fn close_others_and_close_to_the_right_accept_a_view_without_an_index() {
        use crate::doc_windows::views::{current, show_window, view, view_mut, windows};
        for (command, expected, closed) in [(OTHERS, vec![2.0], 2), (TO_THE_RIGHT, vec![1.0, 2.0], 1)] {
            let mut app = app();
            new_doc(&mut app, false);
            for _ in 0..2 {
                app.run("window.newWindow", json!({})).unwrap();
            }
            for n in 1..=3 {
                view_mut(&mut app, (0, n)).unwrap().zoom = f64::from(n);
            }
            show_window(&mut app, (0, 1));
            assert_eq!(current(&app), Some((0, 1)));
            assert_eq!(app.run(command, json!({"view": 2})).unwrap(), json!({"closed": closed}), "{command}");
            let left: Vec<_> = windows(&app).into_iter().map(|w| view(&app, w).unwrap().zoom).collect();
            assert_eq!(left, expected, "{command}");
        }
    }

    /// Close Others closes floating windows too, and Close to the Right closes only the tabs after its own. A window or a
    /// document that is not open closes nothing.
    #[test]
    fn close_others_takes_floating_windows_and_close_to_the_right_leaves_them() {
        for (command, params, reply, left) in [
            (OTHERS, json!({ "index": 0 }), Ok(json!({ "closed": 2 })), 1),
            (TO_THE_RIGHT, json!({ "index": 0 }), Ok(json!({ "closed": 1 })), 2),
            (TO_THE_RIGHT, json!({ "index": 1 }), Ok(json!({ "closed": 0 })), 3),
            (OTHERS, json!({ "index": 3 }), Err("no such document".to_owned()), 3),
            (OTHERS, json!({ "index": 0, "view": 2 }), Err("no such document".to_owned()), 3),
            // Cut to 32 bits, this number would be view 1.
            (OTHERS, json!({ "index": 0, "view": 4_294_967_297_u64 }), Err("no such document".to_owned()), 3),
        ] {
            let mut app = app();
            for _ in 0..3 {
                new_doc(&mut app, false);
            }
            app.run("window.arrange.floatInWindow", json!({ "index": 1 })).unwrap();
            let floating = app.session.documents()[1].uid;
            assert_eq!(app.run(command, params.clone()), reply, "{command} {params}");
            assert_eq!(docs(&app), left, "{command} {params}");
            assert_eq!(position(&app, floating).is_some(), left > 1, "{command} {params}");
        }
    }

    /// The two commands are dimmed while they would close nothing for the tab in front, and say why.
    #[test]
    fn close_others_and_close_to_the_right_are_dimmed_when_they_would_close_nothing() {
        let why = |app: &VectorcraftApp| [OTHERS, TO_THE_RIGHT].map(|id| crate::menus::why_off(app, id));
        let (alone, last) = (Some(Some("no other tab is open".to_owned())), Some(Some("no tab is after the current one".to_owned())));
        let mut app = app();
        new_doc(&mut app, false);
        assert_eq!(why(&app), [alone, last.clone()]);
        new_doc(&mut app, false);
        assert_eq!(why(&app), [None, last]);
        app.session.set_active(0);
        assert_eq!(why(&app), [None, None]);
    }

    /// Closing a changed document that `library.editGraphic` opened asks, and Save puts the art back
    /// into the library without asking for a file.
    #[test]
    fn save_in_the_close_question_puts_a_library_graphic_back() {
        let mut app = app();
        new_doc(&mut app, true);
        app.run("library.create", json!({"name": "Brand"})).unwrap();
        app.run("select.all", json!({})).unwrap();
        app.run("library.add", json!({"kind": "graphic", "name": "Logo"})).unwrap();
        let width = |app: &VectorcraftApp| app.session.libraries.get("Brand").unwrap().graphics[0].width;
        let before = width(&app);
        app.run("library.editGraphic", json!({"item": "Logo"})).unwrap();
        app.run("shape.rectangle", json!({ "x": 60, "y": 0, "width": 10, "height": 10 })).unwrap();
        let (ctx, picker) = ready_with_picks(&mut app);
        assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending": KIND}));
        answer(&mut app, &ctx, CloseAnswer::Save);
        assert!(picker.requests().is_empty(), "no save panel");
        assert_eq!(docs(&app), 1, "the saved document is closed");
        assert!(width(&app) > before, "the library has the edited art");
    }

    #[test]
    fn svg_source_close_guards_clean_documents_with_current_and_parked_drafts() {
        for command in ["file.close", "file.closeAll", "app.quit", "window close"] {
            let mut app = app();
            new_doc(&mut app, false);
            let ctx = ready_for_test(&mut app);
            let uid = front_uid(&app).unwrap();
            stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            new_doc(&mut app, false);
            let other = front_uid(&app).unwrap();
            if command != "file.close" {
                // The second draft parks the first. Close All and Quit must queue both.
                stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            }
            assert!(app.session.documents().iter().all(|d| !d.is_dirty()));
            if command == "window close" {
                assert!(matches!(app.close_decision(), craft::ui::shell::embed::CloseDecision::Hold));
            } else {
                let params = if command == "file.close" { json!({"index":0}) } else { json!({}) };
                assert_eq!(app.run(command, params).unwrap(), json!({"pending":KIND}), "{command}");
            }
            assert_eq!(front_uid(&app), Some(uid), "{command}");
            answer(&mut app, &ctx, CloseAnswer::Cancel);
            assert_eq!(docs(&app), 2);
            assert!(app.ui.svg_source_editor.dirty_for(uid));
            if command != "file.close" {
                close_all(&mut app, if command == "file.closeAll" { "closeAll" } else { "quit" }).unwrap();
                answer(&mut app, &ctx, CloseAnswer::DontSave);
                assert_eq!(front_uid(&app), Some(other));
                assert!(question_open(&app), "{command} must ask about the second draft");
                answer(&mut app, &ctx, CloseAnswer::DontSave);
                assert_eq!(docs(&app), 0);
            }
        }
    }

    #[test]
    fn svg_source_close_releases_only_the_closed_documents_draft() {
        let mut app = app();
        new_doc(&mut app, false);
        let ctx = ready_for_test(&mut app);
        let first = front_uid(&app).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<first"));
        new_doc(&mut app, false);
        let second = front_uid(&app).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<second"));
        new_doc(&mut app, false);
        let third = front_uid(&app).unwrap();
        stage_draft_for_test(&mut app, |source| format!("{source}<third"));
        assert!(close_now(&mut app, 3, None, &By::Person(None)).is_err());
        assert!(app.ui.svg_source_editor.dirty_for(first));
        assert!(app.ui.svg_source_editor.dirty_for(second));
        assert!(app.ui.svg_source_editor.dirty_for(third));

        app.run("file.close", json!({"index":0})).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!(front_uid(&app), Some(third));
        assert!(!app.ui.svg_source_editor.dirty_for(first));
        assert!(app.ui.svg_source_editor.dirty_for(second));
        app.run("file.close", json!({})).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert!(!app.ui.svg_source_editor.dirty_for(third));
        assert_eq!(front_uid(&app), Some(second));
        let saved = app.run("document.save", json!({"pdfCompatible":false})).unwrap();
        assert!(crate::io::notes_of(&saved).iter().any(|note| note.contains("SVG Source draft")));
        assert!(app.ui.svg_source_editor.dirty_for(second));
        app.run("file.close", json!({})).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!(docs(&app), 0);
        assert!(!app.ui.svg_source_editor.dirty_for(second));
    }

    #[test]
    fn svg_source_close_after_synchronous_and_deferred_saves_keeps_omitted_drafts() {
        for named in [true, false] {
            let mut app = app();
            new_doc(&mut app, true);
            let (ctx, picker) = ready_with_picks(&mut app);
            app.session.prefs.background_save = false;
            if named {
                app.run("file.saveAs", json!({"path":"named.vectorcraft"})).unwrap();
                app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
            }
            stage_draft_for_test(&mut app, |source| format!("{source}<unfinished"));
            let uid = front_uid(&app).unwrap();
            assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending":KIND}));
            answer(&mut app, &ctx, CloseAnswer::Save);
            if !named {
                save_as_out(&mut app, &ctx, &picker);
            }
            assert_eq!(docs(&app), 1, "the omitted draft must keep the tab open after Save");
            assert!(!app.session.active().unwrap().is_dirty());
            assert!(app.ui.svg_source_editor.dirty_for(uid));
            assert!(app.closing.is_none());
            assert!(app.ui.status.contains("SVG Source draft"), "{}", app.ui.status);
            assert!(picker.written().iter().any(|path| path == if named { "named.vectorcraft" } else { "out.vectorcraft" }));
        }
    }

    #[test]
    fn svg_source_close_saves_a_valid_pending_draft() {
        let mut app = app();
        new_doc(&mut app, false);
        app.run("path.create", json!({"d":"M10 10 L50 10"})).unwrap();
        let (ctx, picker) = ready_with_picks(&mut app);
        app.run("file.saveAs", json!({"path":"named.vectorcraft"})).unwrap();
        stage_draft_for_test(&mut app, |source| source.replace("L50 10", "L70 10"));

        assert_eq!(app.run("file.close", json!({})).unwrap(), json!({"pending":KIND}));
        answer(&mut app, &ctx, CloseAnswer::Save);
        assert_eq!(docs(&app), 0);
        assert_eq!(picker.written().iter().filter(|p| p.as_str() == "named.vectorcraft").count(), 2);
    }

    #[test]
    fn clean_documents_close_at_once_keeping_views_aligned() {
        let mut app = app();
        for _ in 0..3 {
            new_doc(&mut app, false);
        }
        let _ctx = ready_for_test(&mut app);
        assert!(!any_dirty(&app));
        app.views[0].zoom = 2.0;
        app.views[2].zoom = 3.0;
        close(&mut app, 1).unwrap();
        assert_eq!(docs(&app), 2);
        assert_eq!(app.views.iter().map(|v| v.zoom).collect::<Vec<_>>(), vec![2.0, 3.0]);
        assert_eq!(app.run("file.close", json!({})).unwrap(), Value::Null);
        assert_eq!(docs(&app), 1);
        // Close All closes the last one. Once no document is open, it closes none.
        for closed in [1, 0] {
            assert_eq!(app.run("file.closeAll", json!({})).unwrap(), json!({ "closed": closed }));
            assert_eq!(docs(&app), 0);
        }
        assert!(!question_open(&app));
    }

    #[test]
    fn closing_a_modified_document_asks_and_cancel_keeps_it() {
        let mut app = app();
        new_doc(&mut app, true);
        new_doc(&mut app, false);
        let (ctx, picker) = ready_with_picks(&mut app);
        assert!(any_dirty(&app));
        assert_eq!(app.run("file.close", json!({ "index": 0 })).unwrap(), json!({ "pending": KIND }));
        assert_eq!((docs(&app), pending(&app), app.session.active_index()), (2, Some(0), Some(0)));
        assert!(question_open(&app));
        answer(&mut app, &ctx, CloseAnswer::Cancel);
        assert_eq!(docs(&app), 2);
        assert!(app.closing.is_none() && !question_open(&app));
        // Save writes the file (Save As for an untitled document), then closes it.
        app.run("file.close", json!({ "index": 0 })).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Save);
        save_as_out(&mut app, &ctx, &picker);
        assert_eq!(picker.written(), vec!["out.vectorcraft".to_string()]);
        assert_eq!((docs(&app), app.views.len()), (1, 1));
    }

    const CONTROL_DONT_SAVE: &str = r#"`ui.dialog.set {field: "choice", value: "dontSave"}` then confirm"#;
    const CONTROL_APPLY_TO_ALL: &str = r#"`ui.dialog.set {field: "applyToAll", value: true}` before confirm"#;
    const CONTROL_ONE_REQUEST: &str = r#"`ui.dialog.set {fields: [{field: "choice", value: "dontSave"}], action: "confirm"}`"#;
    const MCP_DONT_SAVE: &str = r#"`{set: [{field: "choice", value: "dontSave"}], action: "confirm"}`"#;
    const MCP_APPLY_TO_ALL: &str = r#"adding `{field: "applyToAll", value: true}` to `set`"#;

    /// Each documented Don't Save sequence closes the requested documents without writing a file,
    /// including Apply to All for multiple modified documents. The documented requests are read
    /// from the lines describing the `{"pending": "saveChanges"}` reply.
    #[test]
    fn the_documented_dont_save_answer_closes_without_saving() {
        for (name, text, snippets) in [
            (
                "docs/control-protocol.md",
                include_str!("../../../docs/control-protocol.md"),
                &[CONTROL_DONT_SAVE, CONTROL_APPLY_TO_ALL, CONTROL_ONE_REQUEST][..],
            ),
            ("docs/mcp.md", include_str!("../../../docs/mcp.md"), &[MCP_DONT_SAVE, MCP_APPLY_TO_ALL][..]),
        ] {
            // Check the requests on every line describing the pending Save Changes reply.
            let lines: Vec<_> = text.lines().filter(|line| line.contains(r#"{"pending": "saveChanges"}"#)).collect();
            assert!(!lines.is_empty(), "{name}: missing a line describing the pending Save Changes reply");
            for line in lines {
                for snippet in snippets {
                    assert!(line.contains(snippet), "{name}: missing {snippet}; the test's requests must be updated with the docs");
                }
                assert!(!line.contains("\"discard\""), "{name}: saveChanges must use choice instead of discard: {line}");
            }
        }

        let control = |app: &mut VectorcraftApp, ctx: &egui::Context, method: &str, params: Value| {
            let (req, _) = craft::automation::ControlRequest::new(method, params);
            let craft::automation::Reply::Done(r) = crate::control::handle(app, ctx, &req) else { panic!("{method} answers at once") };
            r
        };
        for (name, apply_to_all, requests) in [
            (
                "control protocol Don't Save",
                false,
                vec![("ui.dialog.set", json!({ "field": "choice", "value": "dontSave" })), ("ui.dialog.confirm", json!({}))],
            ),
            (
                "control protocol applyToAll",
                true,
                vec![
                    ("ui.dialog.set", json!({ "field": "choice", "value": "dontSave" })),
                    ("ui.dialog.set", json!({ "field": "applyToAll", "value": true })),
                    ("ui.dialog.confirm", json!({})),
                ],
            ),
            // MCP's answer_dialog sends the same request for its documented calls.
            ("one request", false, vec![("ui.dialog.set", json!({ "fields": [{ "field": "choice", "value": "dontSave" }], "action": "confirm" }))]),
            (
                "one request applyToAll",
                true,
                vec![(
                    "ui.dialog.set",
                    json!({ "fields": [{ "field": "choice", "value": "dontSave" }, { "field": "applyToAll", "value": true }], "action": "confirm" }),
                )],
            ),
        ] {
            let mut app = app();
            new_doc(&mut app, true);
            new_doc(&mut app, apply_to_all);
            let (ctx, picker) = ready_with_picks(&mut app);
            let (method, params) = if apply_to_all { ("file.closeAll", json!({})) } else { ("file.close", json!({ "index": 0 })) };
            assert_eq!(app.run(method, params).unwrap(), json!({ "pending": KIND }), "{name}: closing asks first");
            for (method, params) in requests {
                let r = control(&mut app, &ctx, method, params.clone());
                assert!(r.get("error").is_none_or(Value::is_null), "{name}: {method} {params} is refused: {r}");
                // A reply without `dialog` makes answer_dialog confirm again, which would answer the next question.
                if params.get("action").is_some() {
                    assert_eq!(r["result"]["dialog"]["fields"]["choice"], "dontSave", "{name}: {r}");
                }
            }
            pump(&mut app, &ctx);
            assert_eq!(docs(&app), if apply_to_all { 0 } else { 1 }, "{name}: the requested documents close");
            assert!(picker.written().is_empty(), "{name}: no file is written");
            assert!(app.closing.is_none() && !question_open(&app), "{name}: no question remains open");
        }
    }

    #[test]
    fn closing_a_modified_background_tab_keeps_the_front_document_after_dont_save() {
        let mut app = app();
        let [a, _, c] = front_and_modified_background_tab(&mut app);
        let (ctx, picker) = ready_with_picks(&mut app);
        assert_eq!(app.run("file.close", json!({ "index": 1 })).unwrap(), json!({ "pending": KIND }));
        // The question shows the document it asks about.
        assert_eq!((pending(&app), app.session.active_index()), (Some(1), Some(1)));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
        assert_eq!((uids, front_uid(&app), app.views.len()), (vec![a, c], Some(a), 2));
        assert!(picker.written().is_empty());
    }

    #[test]
    fn closing_a_modified_background_tab_keeps_the_front_document_after_save() {
        let mut app = app();
        let [a, _, c] = front_and_modified_background_tab(&mut app);
        let (ctx, picker) = ready_with_picks(&mut app);
        close(&mut app, 1).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Save);
        save_as_out(&mut app, &ctx, &picker);
        assert_eq!(picker.written(), vec!["out.vectorcraft".to_string()]);
        let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
        assert_eq!((uids, front_uid(&app)), (vec![a, c], Some(a)));
    }

    /// Showing the question about a background tab switches to it, which ends Draw Inside. Once the
    /// tab closes, after Don't Save or Save, the document in front before comes back with Draw
    /// Inside drawing into the same object, and new art goes inside it. Draw Inside stays off when
    /// the object was deleted meanwhile.
    #[test]
    fn closing_a_modified_background_tab_keeps_draw_inside_in_the_front_document() {
        use vectorcraft_doc::{NodeId, NodeKind};
        use vectorcraft_engine::DrawMode;
        for (name, answer_with, delete) in
            [("don't save", CloseAnswer::DontSave, false), ("save", CloseAnswer::Save, false), ("object deleted", CloseAnswer::DontSave, true)]
        {
            let mut app = app();
            let [a, _, c] = front_and_modified_background_tab(&mut app);
            let (ctx, picker) = ready_with_picks(&mut app);
            let target =
                app.session.execute("shape.rectangle", &json!({"x": 10, "y": 10, "width": 100, "height": 100})).unwrap()["id"].as_u64().unwrap();
            app.session.execute("select.set", &json!({"ids": [target]})).unwrap();
            app.session.execute("view.drawMode", &json!({"mode": "inside"})).unwrap();
            if delete {
                // The object goes from the document while Draw Inside still names it.
                app.session.execute("edit.clear", &json!({})).unwrap();
                assert_eq!(app.session.draw_inside, Some(NodeId(target)));
            }
            close(&mut app, 1).unwrap();
            assert_eq!((app.session.draw_mode, app.session.draw_inside), (DrawMode::Normal, None), "{name}: the question's tab draws normally");
            answer(&mut app, &ctx, answer_with);
            if answer_with == CloseAnswer::Save {
                save_as_out(&mut app, &ctx, &picker);
            }
            let uids: Vec<u64> = app.session.documents().iter().map(|d| d.uid).collect();
            assert_eq!((uids, front_uid(&app)), (vec![a, c], Some(a)), "{name}");
            if delete {
                assert_eq!((app.session.draw_mode, app.session.draw_inside), (DrawMode::Normal, None), "{name}");
                continue;
            }
            assert_eq!((app.session.draw_mode, app.session.draw_inside), (DrawMode::Inside, Some(NodeId(target))), "{name}");
            let e = app.session.execute("shape.ellipse", &json!({"x": 20, "y": 20, "width": 40, "height": 40})).unwrap()["id"].as_u64().unwrap();
            let d = &app.session.doc().unwrap().doc;
            let parent = d.parent_of(NodeId(e)).unwrap();
            assert_eq!(d.parent_of(NodeId(target)), Some(parent), "{name}: the new art and target share a parent");
            assert!(matches!(d.node(parent).unwrap().kind, NodeKind::Group { clip: true, .. }), "{name}: the parent is a clip group");
        }
    }

    #[test]
    fn cancel_keeps_the_asked_background_tab_in_front() {
        let mut app = app();
        let [_, b, _] = front_and_modified_background_tab(&mut app);
        let ctx = ready_for_test(&mut app);
        close(&mut app, 1).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Cancel);
        assert_eq!((docs(&app), front_uid(&app)), (3, Some(b)));
        // A later close of the tab in front brings its neighbor to the front.
        close(&mut app, 1).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), app.session.active_index()), (2, Some(1)));
    }

    /// The document in front before the question is remembered by its uid: when it closed while
    /// the question was open, the closed document's neighbor comes to the front as before.
    #[test]
    fn a_front_document_closed_meanwhile_is_not_brought_back() {
        let mut app = app();
        let [a, _, c] = front_and_modified_background_tab(&mut app);
        let ctx = ready_for_test(&mut app);
        close(&mut app, 1).unwrap();
        assert_eq!(app.closing.as_ref().and_then(|c| c.front), Some(a));
        close(&mut app, 0).unwrap();
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), front_uid(&app)), (1, Some(c)));
    }

    #[test]
    fn close_all_does_not_remember_a_front_document() {
        let mut app = app();
        front_and_modified_background_tab(&mut app);
        let ctx = ready_for_test(&mut app);
        app.run("file.closeAll", json!({})).unwrap();
        assert!(question_open(&app) && app.closing.as_ref().is_some_and(|c| c.front.is_none()));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), app.views.len()), (0, 0));
        assert!(app.closing.is_none());
    }

    #[test]
    fn a_cancelled_save_as_keeps_the_document_open() {
        let mut app = app();
        new_doc(&mut app, true);
        let (ctx, picker) = ready_with_picks(&mut app);
        close(&mut app, 0).unwrap();
        answer(&mut app, &ctx, CloseAnswer::Save);
        picker.cancel();
        poll(&mut app, &ctx);
        pump(&mut app, &ctx);
        assert_eq!(docs(&app), 1);
        assert!(app.closing.is_none() && !question_open(&app));
        assert!(!app.ui.status.is_empty(), "the failure is reported");
    }

    /// A canceled Save As stops Close Others and Close to the Right: its document keeps its changes, and the tabs that were
    /// still to close stay open.
    #[test]
    fn a_canceled_save_as_stops_close_others_and_close_to_the_right() {
        for command in [OTHERS, TO_THE_RIGHT] {
            let mut app = app();
            let open = front_and_modified_background_tab(&mut app);
            let (ctx, picker) = ready_with_picks(&mut app);
            assert_eq!(app.run(command, json!({ "index": 0 })).unwrap(), json!({ "pending": KIND }), "{command}");
            assert_eq!(pending(&app), Some(1), "{command}");
            answer(&mut app, &ctx, CloseAnswer::Save);
            assert_eq!(picker.requests().iter().map(|r| r.kind).collect::<Vec<_>>(), [craft::host::PickKind::Save], "{command}");
            picker.cancel();
            poll(&mut app, &ctx);
            pump(&mut app, &ctx);
            crate::testing::app_frame(&mut app, &ctx, egui::RawInput::default());
            assert_eq!(app.session.documents().iter().map(|d| d.uid).collect::<Vec<_>>(), open, "{command}");
            let unsaved = &app.session.documents()[1];
            assert!(unsaved.is_dirty() && unsaved.path.is_none(), "{command}");
            assert!(app.closing.is_none() && !question_open(&app) && !app.close_waits.any(), "{command}");
            assert!(picker.written().is_empty(), "{command}");
        }
    }

    #[test]
    fn close_all_and_quit_ask_once_per_modified_document() {
        let mut app = app();
        new_doc(&mut app, false);
        new_doc(&mut app, true);
        new_doc(&mut app, true);
        let (ctx, picker) = ready_with_picks(&mut app);
        // Close All: asks about each modified document in turn, then closes the rest.
        app.run("file.closeAll", json!({})).unwrap();
        assert_eq!(pending(&app), Some(1));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), pending(&app)), (2, Some(1)));
        answer(&mut app, &ctx, CloseAnswer::DontSave);
        assert_eq!((docs(&app), app.views.len(), question_open(&app)), (0, 0, false));
        assert!(picker.written().is_empty());
        // Quit: nothing modified quits at once; otherwise only after every answer.
        new_doc(&mut app, true);
        app.run("app.quit", json!({})).unwrap();
        assert_ne!(app.ui.status, "quit");
        assert_eq!(pending(&app), Some(0));
        answer(&mut app, &ctx, CloseAnswer::Save);
        save_as_out(&mut app, &ctx, &picker);
        assert_eq!(app.ui.status, "quit");
        app.ui.status.clear();
        app.run("app.quit", json!({})).unwrap();
        assert_eq!(app.ui.status, "quit");
    }

    #[test]
    fn the_control_channels_quit_says_when_it_asks_first() {
        // #830: it answered null at once, before the question.
        let mut app = app();
        new_doc(&mut app, true);
        let (ctx, _picker) = ready_with_picks(&mut app);
        let quit = |app: &mut VectorcraftApp| {
            let (req, _rx) = craft::automation::ControlRequest::new("app.quit", json!({}));
            let craft::automation::Reply::Done(r) = crate::control::handle(app, &ctx, &req) else { panic!("not done") };
            r
        };
        assert_eq!(quit(&mut app), json!({"ok": true, "result": {"pending": KIND}}));
        assert_eq!((pending(&app), app.ui.status.as_str()), (Some(0), ""));
        app.closing = None;
        app.run("file.save", json!({"path": "/docs/saved.vectorcraft"})).unwrap();
        assert_eq!(quit(&mut app), json!({"ok": true, "result": null}));
        assert_eq!(app.ui.status, "quit");
    }

    /// #11305: a Save that replied as written but left the document modified closed it, and closing
    /// removed its recovery copy.
    #[test]
    fn a_save_that_leaves_the_document_modified_keeps_it_open_with_its_recovery_copy() {
        use std::sync::Arc;
        use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
        let store = Arc::new(MemoryStore::default());
        let services = crate::Services {
            recovery_store: Some(store.clone()),
            write: Some(Box::new(|_: &str, _: &[u8]| Ok(()))),
            write_shared: Some(Arc::new(|_: &str, _: &[u8]| Ok(()))),
            ..Default::default()
        };
        let mut app = VectorcraftApp::new(Session::new(), services);
        new_doc(&mut app, true);
        app.run("file.recovery.save", json!({})).unwrap();
        let copies = |store: &MemoryStore| store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count();
        assert_eq!(copies(&store), 1);
        let written = json!({ "path": "/docs/a.vectorcraft", "format": "vectorcraft" });
        let e = close_if_saved(&mut app, 0, None, &By::Person(None), &written).unwrap_err();
        assert_eq!(e, "Untitled-1: not saved, so not closed");
        assert_eq!((docs(&app), copies(&store)), (1, 1));
        // Once the file is written, the same reply closes it.
        app.run("file.save", json!({ "path": "/docs/a.vectorcraft" })).unwrap();
        crate::background::wait_all(&mut app);
        assert_eq!(close_if_saved(&mut app, 0, None, &By::Person(None), &written), Ok(true));
        assert_eq!(docs(&app), 0);
    }

    /// Quit answered with Save: a save that fails keeps the document open with its recovery copy,
    /// and the quit stops with the other modified document still open.
    #[test]
    fn quit_stops_when_the_save_answer_leaves_the_document_modified() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use vectorcraft_engine::cmd::recovery::{MemoryStore, RecoveryStore};
        for background in [false, true] {
            let store = Arc::new(MemoryStore::default());
            let failing = Arc::new(AtomicBool::new(false));
            let fail = failing.clone();
            let write = move |_: &str, _: &[u8]| if fail.load(Ordering::SeqCst) { Err("disk full".to_string()) } else { Ok(()) };
            let services = crate::Services {
                recovery_store: Some(store.clone()),
                write: Some(Box::new(write.clone())),
                write_shared: Some(Arc::new(write)),
                ..Default::default()
            };
            let mut app = VectorcraftApp::new(Session::new(), services);
            app.session.prefs.background_save = background;
            for path in ["/docs/a.vectorcraft", "/docs/b.vectorcraft"] {
                new_doc(&mut app, false);
                app.run("file.save", json!({ "path": path })).unwrap();
                crate::background::wait_all(&mut app);
                app.run("shape.rectangle", json!({ "x": 0, "y": 0, "width": 10, "height": 10 })).unwrap();
            }
            app.run("file.recovery.save", json!({})).unwrap();
            let copies = |store: &MemoryStore| store.list().unwrap().iter().filter(|n| n.ends_with(".vectorcraft")).count();
            assert_eq!(copies(&store), 2);
            let ctx = ready_for_test(&mut app);
            failing.store(true, Ordering::SeqCst);
            assert_eq!(app.run("app.quit", json!({})).unwrap(), json!({ "pending": KIND }));
            answer(&mut app, &ctx, CloseAnswer::Save);
            crate::background::wait_all(&mut app);
            pump(&mut app, &ctx);
            // The message about the failed save is open: a save in the background keeps the quit waiting for it.
            let told = Some(("Can't save “a.vectorcraft”.".to_string(), "disk full".to_string()));
            assert_eq!(crate::dialogs::confirm::open_message(&app), told);
            assert_eq!((docs(&app), app.closing.is_some()), (2, background));
            // Closed as its Close button closes it.
            let message = crate::tests_picks::open_dialogs(&app).last().map(|d| d.id).unwrap();
            app.dialogs().unwrap().with(|h| h.cancel_by_id(&ctx, message));
            pump(&mut app, &ctx);
            // The quit has stopped, and does not start again.
            pump_waiting(&mut app, &ctx);
            assert!(!app.close_waits.any() && !app.close_waits.quits());
            assert_eq!((docs(&app), copies(&store)), (2, 2));
            let dirty: Vec<bool> = app.session.documents().iter().map(|d| d.is_dirty()).collect();
            assert_eq!(dirty, vec![true, true]);
            assert!(app.closing.is_none() && !question_open(&app));
            if background {
                assert!(app.ui.status.ends_with(": not saved, so not closed"), "{}", app.ui.status);
            } else {
                assert_eq!(app.ui.status, "disk full");
            }
        }
    }
}
