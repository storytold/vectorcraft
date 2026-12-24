//! The Centerline dialog's live preview off the UI thread. A fine tolerance or a large shape takes long enough to trace
//! that a preview run at once held up the window. The dialog's values are traced on a thread of their own while the art
//! or the last preview stays on show, and the result is handed to the command, which shows it as one preview. A change
//! of the document, of the selection or of a value the trace depends on cancels the trace in progress (Keep Original does
//! not change what is traced). OK waits for the trace of its own values, or traces them at once when none is in
//! progress. Where no thread can run it ([`crate::trace_runs::available`]), each preview runs at once.

use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_engine::cmd::{CenterlineFound, CenterlineRun};

use crate::VectorcraftApp;

/// The trace in progress and the last result of one open Centerline dialog.
#[derive(Default)]
pub(super) struct CenterlinePreview {
    running: Option<Running>,
    /// A canceled trace whose thread may not have ended yet. No other starts before it has.
    stopping: Option<Running>,
    found: Option<Arc<CenterlineFound>>,
    /// What the dialog's values traced when they were last looked up.
    asked: Option<CenterlineRun>,
    /// The status bar's text after the last preview, when the command refused it.
    refusal: Option<String>,
    /// Held by a test to keep a trace from starting on its thread.
    #[cfg(test)]
    pub(super) gate: Arc<Mutex<()>>,
    /// How many traces were started on a thread.
    #[cfg(test)]
    pub(super) started: usize,
}

/// A trace on its thread. Dropping it cancels the trace.
struct Running {
    run: CenterlineRun,
    token: CancelToken,
    done: Receiver<CenterlineFound>,
}

impl Drop for Running {
    fn drop(&mut self) {
        self.token.cancel();
    }
}

/// Held by the thread that traces. The canceled trace of a closed dialog ends before the next dialog's begins.
static TURN: Mutex<()> = Mutex::new(());

/// The status bar's line while a trace is in progress.
fn label() -> &'static str {
    tl!("Updating the centerline preview…")
}

impl CenterlinePreview {
    /// Whether the preview of `params` can run now: its trace is done, or it has to be traced by the command. Cancels a
    /// trace of anything else, and starts this one once that has ended.
    pub(super) fn ready(&mut self, app: &mut VectorcraftApp, params: &Value) -> bool {
        if !crate::trace_runs::available(app) {
            return true;
        }
        // The command refuses these values before it traces anything.
        let Some(run) = self.asked(app, params) else {
            self.stop(app);
            return true;
        };
        if self.found.as_ref().is_some_and(|found| found.answers(&run)) {
            self.stop(app);
            return true;
        }
        let Some(running) = self.running.as_ref().filter(|running| running.run == run) else {
            self.stop(app);
            // One trace at a time: the canceled one ends first, and its thread asks for the frame that starts this one.
            if self.stopping.as_ref().is_some_and(|stopping| matches!(stopping.done.try_recv(), Err(TryRecvError::Empty))) {
                app.status(label());
                return false;
            }
            self.stopping = None;
            return !self.start(app, run);
        };
        match running.done.try_recv() {
            Ok(found) => self.found = Some(Arc::new(found)),
            Err(TryRecvError::Empty) => return false,
            // Its thread ended without a result: the command traces for itself.
            Err(TryRecvError::Disconnected) => {}
        }
        self.running = None;
        self.stop(app);
        true
    }

    /// What `params` trace now, found once for the frames that ask the same; `None` when the command refuses them.
    fn asked(&mut self, app: &VectorcraftApp, params: &Value) -> Option<CenterlineRun> {
        if !self.asked.as_ref().is_some_and(|run| run.is_for(&app.session, params)) {
            self.asked = CenterlineRun::prepare(&app.session, params).ok();
        }
        self.asked.clone()
    }

    /// Traces `run` on a thread → whether the thread started.
    fn start(&mut self, app: &mut VectorcraftApp, run: CenterlineRun) -> bool {
        let (tx, done) = channel();
        let token = CancelToken::new();
        let (work, stop, ctx) = (run.clone(), token.clone(), app.ui_ctx.clone());
        #[cfg(test)]
        let gate = self.gate.clone();
        let thread = std::thread::Builder::new().name("vectorcraft-centerline".into()).spawn(move || {
            #[cfg(test)]
            drop(gate.lock());
            let turn = TURN.lock();
            let found = work.run(&stop);
            drop(turn);
            // The dialog may have closed meanwhile: nothing to hand it to.
            let _ = tx.send(found);
            // The next frame picks the result up, or starts the trace that waited for this one to end.
            if let Some(ctx) = ctx {
                ctx.request_repaint();
            }
        });
        if thread.is_err() {
            return false;
        }
        #[cfg(test)]
        {
            self.started += 1;
        }
        self.running = Some(Running { run, token, done });
        app.status(label());
        true
    }

    /// Cancels the trace in progress, if any, and takes its line off the status bar.
    pub(super) fn stop(&mut self, app: &mut VectorcraftApp) {
        if let Some(running) = self.running.take() {
            running.token.cancel();
            self.stopping = Some(running);
        }
        if app.ui.status == label() {
            app.ui.status.clear();
        }
    }

    /// Records whether the preview that just ran was `refused`; its reason is on the status bar then.
    pub(super) fn previewed(&mut self, app: &VectorcraftApp, refused: bool) {
        self.refusal = refused.then(|| app.ui.status.clone());
    }

    /// [`CenterlinePreview::stop`] when the dialog is back on the values of its last preview, which the command refused:
    /// the reason takes the place of the canceled trace's line.
    pub(super) fn stop_on_refusal(&mut self, app: &mut VectorcraftApp) {
        let tracing = app.ui.status == label();
        self.stop(app);
        if tracing && let Some(refusal) = &self.refusal {
            app.status(refusal.clone());
        }
    }

    /// For OK with `params`: waits for the trace in progress when it traces them, and cancels it otherwise. A canceled
    /// trace has ended when this returns, before the command traces for itself.
    pub(super) fn finish(&mut self, app: &mut VectorcraftApp, params: &Value) {
        let run = self.asked(app, params);
        if let Some(running) = &self.running
            && run.is_some_and(|run| run == running.run)
            && let Ok(found) = running.done.recv()
        {
            self.found = Some(Arc::new(found));
            self.running = None;
        }
        self.stop(app);
        if let Some(stopping) = self.stopping.take() {
            let _ = stopping.done.recv();
        }
        // So has the canceled trace of a dialog closed before this one.
        drop(TURN.lock());
    }

    /// Runs `work`, whose Centerline command applies the last result instead of tracing again when it is for the same
    /// shapes and settings.
    pub(super) fn with_found<T>(&self, app: &mut VectorcraftApp, work: impl FnOnce(&mut VectorcraftApp) -> T) -> T {
        if let Some(found) = &self.found {
            found.hand_in(&mut app.session);
        }
        let answer = work(app);
        CenterlineFound::drop_handed(&mut app.session);
        answer
    }

    /// The cancel token of the trace in progress.
    #[cfg(test)]
    pub(super) fn token(&self) -> Option<CancelToken> {
        self.running.as_ref().map(|running| running.token.clone())
    }

    /// Has the last result be `found`.
    #[cfg(test)]
    pub(super) fn set_found(&mut self, found: CenterlineFound) {
        self.found = Some(Arc::new(found));
    }

    /// Waits for the thread of the trace in progress, or of the canceled one, to end and leaves its result for the next
    /// frame.
    #[cfg(test)]
    pub(super) fn wait(&mut self) {
        let running = self.running.as_mut().or(self.stopping.as_mut()).expect("a trace was started");
        let found = running.done.recv().expect("the trace ended with a result");
        let (tx, done) = channel();
        let _ = tx.send(found);
        running.done = done;
    }

    /// Has the thread of the trace in progress end without a result.
    #[cfg(test)]
    pub(super) fn lose_result(&mut self) {
        self.running.as_mut().expect("a trace is in progress").done = channel().1;
    }
}
