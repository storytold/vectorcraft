//! Image Trace off the UI thread (#3098). A photo or a large image takes seconds to trace, and the
//! window froze while it did. A trace the user asks for (Object › Image Trace › Make and Make and
//! Expand, the task bar's Image Trace, the Image Trace panel's Trace and presets) is prepared at
//! once, so a bad setting fails before anything runs, and traced on a thread of its own ([`start`])
//! while editing goes on: the status bar shows it, and after the progress window's delay it shows how
//! many of its colours are traced, with Cancel (also Esc, `imageTrace.cancelRuns`) and Continue in
//! Background (`imageTrace.hideRuns`). A new trace of the same object cancels the one before it.
//! With AI Enlarge ([`crate::ai_enlarge`]) the window first shows the download and the enlarging.
//!
//! When it is done, what it traced is handed to its command with the same parameters
//! ([`Traced::hand_in`]), so the edit is one undo step like any trace, unless the image or the
//! settings changed meanwhile or File › Revert replaced the document's content: then nothing
//! changes and the status bar says to trace it again. The
//! control channel, MCP and scripts run the commands at once, and so does every trace on the web,
//! in unit tests that don't set `off_the_ui_thread`, and with `VECTORCRAFT_SYNC_OPEN` set
//! ([`available`]).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, TryRecvError, channel};

use serde_json::{Value, json};
use vectorcraft_doc::NodeId;
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_engine::EngineError;
use vectorcraft_engine::cmd::{TraceEnlarger, TraceRun, Traced};

use crate::ai_enlarge::{self, Stage};
use crate::{VectorcraftApp, export_progress};

/// What the status bar and the progress window say.
const LABEL: &str = "Tracing the image";

/// What a trace's thread hands back: the run, and what it traced or why it has nothing.
type Done = (TraceRun, Result<Traced, String>);

/// A trace running.
pub struct Running {
    /// [`crate::export_progress::now`] when it started: the progress window's delay counts from it.
    pub(crate) started: f64,
    /// The document it traces in ([`vectorcraft_engine::DocState::uid`]) and the object.
    doc: u64,
    target: NodeId,
    /// Its Cancel.
    token: CancelToken,
    /// A newer trace of the same object took its place: it ends without a word.
    superseded: bool,
    /// How far the trace has got and in all, as the trace counts it (color layers, or finer steps for Overlapping
    /// with Fills; 0 in all while the image is prepared).
    steps: Arc<[AtomicU64; 2]>,
    /// How far AI Enlarge has got, in a trace that enlarges its image.
    enlarging: Option<Arc<ai_enlarge::Progress>>,
    /// The Image Trace panel started it, and takes its result ([`crate::panels::image_trace::traced`]).
    from_panel: bool,
    /// The command a person traces with and its params, with every setting it traces with, for [`set_enlarge`].
    asked: Option<(String, Value)>,
    /// AI Enlarge is on in its settings.
    enlarge: bool,
    /// That was set elsewhere than where the trace was started ([`set_enlarge`]), and the panel has no newer choice
    /// ([`keep_enlarge_of_panel`]).
    enlarge_set: bool,
    /// Continue in Background: the progress window no longer shows it.
    pub hidden: bool,
    /// The warnings of the place that put the image in ([`start_placed`]), which show once the trace ends.
    placed: Vec<String>,
    done: Receiver<Done>,
}

impl Running {
    /// Does the progress window show it: neither hidden (Continue in Background) nor cancelled?
    fn shown(&self) -> bool {
        !self.hidden && !self.token.is_cancelled()
    }

    /// What AI Enlarge is doing for it now.
    fn enlarging(&self) -> Option<Stage> {
        self.enlarging.as_ref()?.stage()
    }

    /// The share of the work under way done, once its steps are known: of the download, of the enlarging, then of the
    /// trace.
    fn fraction(&self) -> Option<f32> {
        if let Some(progress) = self.enlarging.as_ref().filter(|progress| progress.stage().is_some()) {
            return progress.fraction();
        }
        let [done, total] = &*self.steps;
        let (done, total) = (done.load(Ordering::Relaxed), total.load(Ordering::Relaxed));
        (total > 0).then(|| done.min(total) as f32 / total as f32)
    }
}

/// The traces running.
#[derive(Default)]
pub struct TraceRuns {
    pub running: Vec<Running>,
    /// Set by unit tests whose app traces off the UI thread.
    pub(crate) off_the_ui_thread: bool,
    /// The status bar's message the latest Image Trace with notes left, with
    /// [`crate::state::UiState::status_sets`] then.
    pub(crate) notes_status: Option<(String, u64)>,
}

/// The status bar's line after an Image Trace with `n` notes, the first of them `first`.
pub(crate) fn traced_with_notes(n: usize, first: &str) -> String {
    crate::i18n::msg_n(n as u64, "Traced with {n} note: {first}", "Traced with {n} notes: {first}", &[("first", first)])
}

/// Does `app` trace off the UI thread? Where documents open off it ([`crate::opening::available`]),
/// and in the unit tests that set `off_the_ui_thread`.
pub fn available(app: &VectorcraftApp) -> bool {
    app.trace_runs.off_the_ui_thread || crate::opening::available()
}

/// Traces with `command` (`imageTrace.make` or `imageTrace.makeAndExpand`) and its params `p` on a
/// thread of its own → `{background: true, status}`; `from_panel` when the Image Trace panel asks.
/// Where no thread can run it, at once (the command's result).
pub fn start(app: &mut VectorcraftApp, command: &str, p: Value, from_panel: bool) -> Result<Value, String> {
    // A command that automation sends has AI Enlarge off when it leaves the setting out, and only a trace that the
    // person makes downloads its file.
    let person = !app.automation_asked();
    let p = if person { ai_enlarge::with_setting(app, p) } else { p };
    if !available(app) {
        return app.run(command, p);
    }
    // Bad settings and nothing to trace fail here, before anything runs.
    let run = TraceRun::prepare(&app.session, command, &p).map_err(|e| e.to_string())?;
    let doc = app.session.doc().map_err(|e| e.to_string())?.uid;
    let target = run.target();
    for r in app.trace_runs.running.iter_mut().filter(|r| r.doc == doc && r.target == target) {
        r.token.cancel();
        r.superseded = true;
    }
    let enlarge = run.enlarge_on();
    let asked = person.then(|| {
        let mut p = run.params().clone();
        p["params"] = run.settings().clone();
        (command.to_string(), p)
    });
    let (tx, done) = channel();
    let token = CancelToken::new();
    let stop = token.clone();
    let steps = Arc::new([AtomicU64::new(0), AtomicU64::new(0)]);
    let counts = Arc::clone(&steps);
    let (enlarger, enlarging) = run.enlarges().then(|| ai_enlarge::for_trace(app, person)).flatten().unzip();
    std::thread::Builder::new()
        .name("vectorcraft-trace".into())
        .spawn(move || {
            let [done_now, total_now] = &*counts;
            let report = |done: u64, total: u64| {
                done_now.store(done, Ordering::Relaxed);
                total_now.store(total, Ordering::Relaxed);
                !stop.is_cancelled()
            };
            let enlarger = enlarger.as_ref().map(|enlarger| enlarger as &dyn TraceEnlarger);
            let traced = vectorcraft_engine::guard::catch_panic(|| run.run_enlarging(enlarger, &report))
                .map_err(|msg| format!("internal error: {msg} (please report this bug)"))
                .and_then(|r| r.map_err(|e| e.to_string()));
            // The app may have quit meanwhile: nothing to hand it to.
            let _ = tx.send((run, traced));
        })
        .map_err(|e| e.to_string())?;
    let started = crate::export_progress::now(app);
    app.trace_runs.running.push(Running {
        started,
        doc,
        target,
        token,
        superseded: false,
        steps,
        enlarging,
        from_panel,
        asked,
        enlarge,
        enlarge_set: false,
        hidden: false,
        placed: vec![],
        done,
    });
    // This frame may have asked for its next one before the trace started (`tick`): ask now.
    if let Some(ctx) = &app.ui_ctx {
        ctx.request_repaint();
    }
    let status = format!("{}…", crate::i18n::msg(LABEL));
    app.status(status.clone());
    Ok(json!({ "background": true, "status": status }))
}

fn forget_old_notes(app: &mut VectorcraftApp) {
    if app.ui.script_print_failure_notes.is_empty() && app.ui.status_notes.as_ref().is_some_and(|(shown, _)| *shown != app.ui.status) {
        app.ui.status_notes = None;
    }
}

/// [`start`] for an image that was just placed with the warnings `placed`: they show once the trace ends, with what the
/// trace says. An error when the trace doesn't start, and `placed` doesn't show then.
#[cfg(any(test, not(target_arch = "wasm32")))]
pub(crate) fn start_placed(app: &mut VectorcraftApp, command: &str, p: Value, placed: Vec<String>) -> Result<(), String> {
    if !placed.is_empty() {
        // What the status bar says once the trace ends came after the place.
        app.status("");
        forget_old_notes(app);
    }
    let reply = start(app, command, p, false)?;
    if reply["background"] == true
        && let Some(run) = app.trace_runs.running.last_mut()
    {
        run.placed = placed;
    } else {
        show_placed(app, placed, false);
    }
    Ok(())
}

/// Shows the warnings `placed` of the place that put a traced image in, once the trace has ended. The trace's notes are
/// counted after them. Any other message that came since the place stays, with `placed` in its hover.
/// Traces that end in the same frame share a message with all their warnings: with `shares`, one before this showed some in
/// this frame, and `placed` is counted after those.
fn show_placed(app: &mut VectorcraftApp, mut placed: Vec<String>, shares: bool) {
    if placed.is_empty() {
        return;
    }
    let status = app.ui.status.clone();
    let notes = app.ui.status_notes.as_ref().filter(|(shown, _)| *shown == status).map(|(_, notes)| notes.as_slice()).unwrap_or_default();
    let counted = notes.first().is_some_and(|first| status == traced_with_notes(notes.len(), first));
    if shares && crate::placing::Placed::with_warnings(notes.to_vec()).counted().is_some_and(|message| message == status) {
        let all = [notes, &placed].concat();
        crate::placing::Placed::with_warnings(all).report(app);
    } else if !status.is_empty() && !counted {
        for note in placed.into_iter().rev() {
            crate::background::add_note(app, note);
        }
    } else {
        placed.extend_from_slice(notes);
        crate::placing::Placed::with_warnings(placed).report(app);
    }
}

/// The latest trace running for the object `target` of the document `doc`.
fn latest(app: &VectorcraftApp, doc: u64, target: NodeId) -> Option<&Running> {
    app.trace_runs.running.iter().rfind(|r| r.doc == doc && r.target == target && !r.token.is_cancelled())
}

/// Whether AI Enlarge is on in the trace that runs for a person on the object `target` of the document `doc`, when there
/// is one.
pub(crate) fn asked_enlarge(app: &VectorcraftApp, doc: u64, target: NodeId) -> Option<bool> {
    latest(app, doc, target).filter(|r| r.asked.is_some()).map(|r| r.enlarge)
}

/// The person set AI Enlarge to `on` while the object `target` of the document `doc` is traced for them: the trace
/// starts again with it, with the rest of its settings as they were, also when their preset was changed since.
pub(crate) fn set_enlarge(app: &mut VectorcraftApp, doc: u64, target: NodeId, on: bool) {
    let Some(running) = latest(app, doc, target).filter(|r| r.enlarge != on) else { return };
    let (from_panel, Some((command, mut p))) = (running.from_panel, running.asked.clone()) else { return };
    p["params"]["enlarge"] = json!(on);
    // A preset that was deleted since: the settings are complete, so they are traced over Default.
    let presets = crate::panels::image_trace::presets(app);
    if p["preset"].as_str().is_some_and(|name| crate::panels::image_trace::find_preset(&presets.presets, name).is_none()) {
        p["preset"] = json!("Default");
    }
    if let Err(e) = start(app, &command, p, from_panel) {
        app.status(e);
        return;
    }
    // The warnings of the place show once the new trace ends, beside its notes, and not when the one before it stops.
    let mut runs = app.trace_runs.running.iter_mut().rev().filter(|r| r.doc == doc && r.target == target);
    if let Some(new) = runs.next() {
        new.enlarge_set = true;
        if let Some(before) = runs.next() {
            new.placed = std::mem::take(&mut before.placed);
        }
    }
}

/// The person chose a preset or AI Enlarge in the Image Trace panel, for `object` (its document and id): the panel keeps
/// that when a trace of it that runs now is done. With `shared`, the choice is for every picture that is not traced yet.
pub(crate) fn keep_enlarge_of_panel(app: &mut VectorcraftApp, object: Option<(u64, NodeId)>, shared: bool) {
    let documents = app.session.documents();
    for r in &mut app.trace_runs.running {
        let node = || documents.iter().find(|st| st.uid == r.doc).and_then(|st| st.doc.node(r.target));
        if object == Some((r.doc, r.target)) || (shared && node().is_some_and(|n| !crate::panels::image_trace::is_trace(n))) {
            r.enlarge_set = false;
        }
    }
}

/// Applies the traces that are done (each frame), in the order they were started. Not while a
/// dialog is open (its OK acts on the active document, which a trace's result changes), nor while
/// an interaction is open or a tool drags with the pointer button held, as [`crate::placing::poll`].
pub fn poll(app: &mut VectorcraftApp) {
    if app.asking_dialog_open() || crate::canvas::edit_in_progress(app) {
        return;
    }
    let (mut i, mut placed) = (0, vec![]);
    while let Some(r) = app.trace_runs.running.get(i) {
        let done = match r.done.try_recv() {
            Ok(done) => Some(done),
            Err(TryRecvError::Empty) => {
                i += 1;
                continue;
            }
            Err(TryRecvError::Disconnected) => None,
        };
        land(app, i, done, &mut placed);
    }
}

/// Waits for each trace running to end, for at most `limit` each, and leaves what it handed back for [`poll`] to
/// apply → whether every one ended.
pub fn wait_until_done(app: &mut VectorcraftApp, limit: std::time::Duration) -> bool {
    let mut all = true;
    for r in &mut app.trace_runs.running {
        let (tx, done) = channel();
        match r.done.recv_timeout(limit) {
            Ok(handed) => {
                let _ = tx.send(handed);
            }
            // Its thread ended without a result: the new channel's sender is dropped too.
            Err(RecvTimeoutError::Disconnected) => {}
            Err(RecvTimeoutError::Timeout) => {
                all = false;
                continue;
            }
        }
        r.done = done;
    }
    all
}

/// Waits for each trace running to end, in the order they were started, and applies it as
/// [`poll`] does once it is done.
#[cfg(test)]
pub(crate) fn finish_all(app: &mut VectorcraftApp) {
    while finish_first(app) {}
}

/// Waits for the trace that started first and applies it → whether there was one.
#[cfg(test)]
pub(crate) fn finish_first(app: &mut VectorcraftApp) -> bool {
    let Some(r) = app.trace_runs.running.first() else { return false };
    let done = r.done.recv().ok();
    land(app, 0, done, &mut vec![]);
    true
}

/// Takes trace `i`, which has ended with `done`, off the list and applies it. `earlier` holds the warnings that the
/// traces before it in this frame showed, and gets the ones of this trace.
fn land(app: &mut VectorcraftApp, i: usize, done: Option<Done>, earlier: &mut Vec<String>) {
    let mut r = app.trace_runs.running.remove(i);
    // The status bar no longer says it is tracing, unless the trace that took its place still runs.
    if !(r.superseded && r.placed.is_empty() && app.trace_runs.running.iter().any(|other| !other.token.is_cancelled()))
        && app.ui.status == format!("{}…", crate::i18n::msg(LABEL))
    {
        app.ui.status.clear();
    }
    forget_old_notes(app);
    let placed = std::mem::take(&mut r.placed);
    finish(app, r, done);
    // The message of this trace can have replaced the earlier warnings, which no frame has shown yet.
    forget_old_notes(app);
    let notes = app.ui.status_notes.as_ref().map(|(_, notes)| notes.as_slice()).unwrap_or_default();
    let mut shown: Vec<String> = earlier.iter().filter(|warning| !notes.contains(warning)).cloned().collect();
    shown.extend(placed.iter().cloned());
    let shares = !earlier.is_empty();
    earlier.extend(placed);
    show_placed(app, shown, shares);
}

/// Applies trace `r`'s result in its document, which becomes the active one again, as its command
/// would while the object, its image and the settings are as they were and the document was not
/// reverted; else why it has none, in the status bar.
fn finish(app: &mut VectorcraftApp, r: Running, done: Option<Done>) {
    // Cancel changes nothing, even when the trace ended just before it.
    if r.token.is_cancelled() {
        if !r.superseded {
            app.status(EngineError::Cancelled.to_string());
        }
        return;
    }
    let (run, traced) = match done {
        Some((run, Ok(traced))) => (run, traced),
        Some((_, Err(e))) => {
            app.status(format!("Image Trace failed: {e}"));
            return;
        }
        None => {
            app.status("Image Trace failed: internal error: its thread stopped (please report this bug)");
            return;
        }
    };
    let Some(i) = app.session.documents().iter().position(|st| st.uid == r.doc) else {
        app.status("Image Trace finished, but its document was closed");
        return;
    };
    app.session.set_active(i);
    if run.reverted(&app.session) {
        app.status("Image Trace finished, but its document was reverted: trace it again");
        return;
    }
    if !run.current(&app.session) {
        app.status("Image Trace finished, but the image or its settings changed meanwhile: trace it again");
        return;
    }
    traced.hand_in(&mut app.session);
    match app.run(run.command(), run.params().clone()) {
        Ok(_) if r.from_panel => {
            if r.enlarge_set {
                crate::panels::image_trace::enlarge_was_set(app, r.doc, r.target, r.enlarge);
            }
            crate::panels::image_trace::traced(app);
        }
        Ok(_) => {}
        Err(e) => app.status(format!("Image Trace failed: {e}")),
    }
}

/// The progress window's Cancel (also Esc): every trace running stops at its next colour and
/// changes nothing → `{cancelled: n}`. One that downloads AI Enlarge's file stops the download
/// only, and goes on with the image as it is.
pub fn cancel_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for r in app.trace_runs.running.iter().filter(|r| !r.token.is_cancelled()) {
        if !r.enlarging.as_ref().is_some_and(|progress| progress.skip_download()) {
            r.token.cancel();
        }
        n += 1;
    }
    json!({ "cancelled": n })
}

/// The progress window's Continue in Background: the traces go on, shown in the status bar only
/// → `{hidden: n}`.
pub fn hide_all(app: &mut VectorcraftApp) -> Value {
    let mut n = 0;
    for r in app.trace_runs.running.iter_mut().filter(|r| r.shown()) {
        r.hidden = true;
        n += 1;
    }
    json!({ "hidden": n })
}

/// Is a trace running that hasn't been cancelled?
pub fn any_running(app: &VectorcraftApp) -> bool {
    app.trace_runs.running.iter().any(|r| !r.token.is_cancelled())
}

/// What AI Enlarge is doing now for the object `target` of the document `doc`.
pub(crate) fn enlarging(app: &VectorcraftApp, doc: u64, target: NodeId) -> Option<Stage> {
    app.trace_runs.running.iter().filter(|r| r.doc == doc && r.target == target && !r.token.is_cancelled()).find_map(Running::enlarging)
}

/// Is a trace running that the progress window shows?
pub fn any_shown(app: &VectorcraftApp) -> bool {
    app.trace_runs.running.iter().any(Running::shown)
}

/// The progress window of the first trace it shows; `export_progress::show` decides when it
/// shows and runs the command of the button pressed.
pub(crate) fn shown(app: &VectorcraftApp) -> Option<export_progress::Shown> {
    let first = app.trace_runs.running.iter().find(|r| r.shown())?;
    let fraction = first.fraction();
    let step = match first.enlarging() {
        Some(Stage::Downloading) => tl!("Downloading AI Enlarge (19 MB, only once)…"),
        Some(Stage::Enlarging) => tl!("Enlarging the picture…"),
        None if fraction.is_some() => tl!("Tracing the colors…"),
        None => tl!("Preparing the image…"),
    };
    Some(export_progress::Shown {
        title: format!("{}…", crate::i18n::msg(LABEL)),
        step: step.to_string(),
        fraction,
        counts: None,
        queued: None,
        started: first.started,
        cancel: "imageTrace.cancelRuns",
        hide: Some("imageTrace.hideRuns"),
    })
}
