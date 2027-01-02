//! The Offset Path dialog's live preview off the UI thread. Offsetting many type objects takes long enough that a
//! preview drawn at once held up the window. The offsets of the dialog's values are made on threads of their own
//! ([`OffsetRun`]) while the art or the last preview stays on show, and the preview then draws with them. A change of
//! the document, of the selection or of a value cancels the offsets in progress. OK waits for those of its own values.
//! Where no thread can make them ([`crate::trace_runs::available`]), each preview runs at once.

use std::sync::Mutex;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::Duration;

use serde_json::Value;
use vectorcraft_doc::cancel::CancelToken;
use vectorcraft_engine::cmd::OffsetRun;

use crate::VectorcraftApp;

/// How long the frame that starts the offsets waits for them, so that the preview of a few objects follows a slider
/// without a frame in between.
const GRACE: Duration = if cfg!(test) { Duration::ZERO } else { Duration::from_millis(50) };

/// The offsets in progress of one open effect dialog, and the last ones made.
#[derive(Default)]
pub(super) struct OffsetPreview {
    running: Option<Running>,
    /// Canceled offsets whose threads may not have ended yet. No others start before they have.
    stopping: Option<Receiver<()>>,
    /// The offsets made last. Their preview runs at once.
    made: Option<OffsetRun>,
    /// What the dialog's values offset when they were last looked up.
    asked: Option<OffsetRun>,
    /// Held by a test to keep the offsets from starting on their thread.
    #[cfg(test)]
    pub(super) gate: std::sync::Arc<Mutex<()>>,
    /// How many runs were started on a thread.
    #[cfg(test)]
    pub(super) started: usize,
}

/// Offsets being made on their thread. Dropping it cancels them.
struct Running {
    run: OffsetRun,
    cancel: CancelOnDrop,
    done: Receiver<()>,
}

/// Has the thread finished making offsets or disconnected?
fn ended(done: &Receiver<()>) -> bool {
    !matches!(done.try_recv(), Err(TryRecvError::Empty))
}

/// Cancels the worker when the dialog stops tracking its run.
struct CancelOnDrop(CancelToken);

impl Drop for CancelOnDrop {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

/// Requests a frame after the worker sends its result or drops its sender, even if the worker panics.
struct RepaintOnExit(Option<egui::Context>);

impl Drop for RepaintOnExit {
    fn drop(&mut self) {
        if let Some(ctx) = &self.0 {
            ctx.request_repaint();
        }
    }
}

/// Held by the thread that makes offsets. The canceled ones of a closed dialog end before the next dialog's begin.
static TURN: Mutex<()> = Mutex::new(());

/// The status bar's line while offsets are in progress.
fn label() -> &'static str {
    tl!("Updating the preview…")
}

impl OffsetPreview {
    /// Whether the preview of `command` with `params` can run now: its offsets are made, or it needs none. Cancels the
    /// offsets of anything else, and starts these once those have ended.
    pub(super) fn ready(&mut self, app: &mut VectorcraftApp, command: &str, params: &Value) -> bool {
        if !crate::trace_runs::available(app) {
            return true;
        }
        let Some(run) = self.asked(app, command, params) else {
            self.stop(app);
            return true;
        };
        // An edit a tool computes on another thread lands first: the art it leaves is the art to offset.
        if app.session.tool_editing() {
            self.stop(app);
            return false;
        }
        if self.made.as_ref() != Some(&run) {
            if let Some(running) = self.running.as_ref().filter(|running| running.run == run) {
                if !ended(&running.done) {
                    return false;
                }
            } else {
                self.stop(app);
                // The canceled ones end first, and their thread asks for the frame that starts these.
                if self.stopping.as_ref().is_some_and(|done| !ended(done)) {
                    app.status(label());
                    return false;
                }
                self.stopping = None;
                if self.start(app, run.clone()) {
                    return false;
                }
            }
            self.running = None;
            self.made = Some(run);
        }
        self.stop(app);
        true
    }

    /// What `command` with `params` offsets now, found once for the frames that ask the same; `None` when it makes no
    /// offsets that can be made ahead.
    fn asked(&mut self, app: &mut VectorcraftApp, command: &str, params: &Value) -> Option<OffsetRun> {
        if !self.asked.as_ref().is_some_and(|run| run.is_for(&app.session, command, params)) {
            self.asked = OffsetRun::prepare(&mut app.session, command, params);
        }
        self.asked.clone()
    }

    /// Makes the offsets of `run` on a thread → whether they are still in progress after [`GRACE`].
    fn start(&mut self, app: &mut VectorcraftApp, run: OffsetRun) -> bool {
        let (tx, done) = channel();
        let token = CancelToken::new();
        let (work, stop, ctx) = (run.clone(), token.clone(), app.ui_ctx.clone());
        #[cfg(test)]
        let gate = self.gate.clone();
        let thread = std::thread::Builder::new().name("vectorcraft-offset-preview".into()).stack_size(OffsetRun::STACK).spawn(move || {
            let _repaint = RepaintOnExit(ctx);
            let done = tx;
            let run = work;
            #[cfg(test)]
            drop(gate.lock());
            let turn = TURN.lock();
            run.run(&stop);
            drop(turn);
            // The dialog may have closed meanwhile.
            let _ = done.send(());
        });
        if thread.is_err() {
            return false;
        }
        #[cfg(test)]
        {
            self.started += 1;
        }
        if done.recv_timeout(GRACE).is_ok() {
            return false;
        }
        self.running = Some(Running { run, cancel: CancelOnDrop(token), done });
        app.status(label());
        true
    }

    /// Cancels the offsets in progress, if any, and takes their line off the status bar.
    pub(super) fn stop(&mut self, app: &mut VectorcraftApp) {
        if let Some(Running { cancel, done, .. }) = self.running.take() {
            drop(cancel);
            self.stopping = Some(done);
        }
        if app.ui.status == label() {
            app.ui.status.clear();
        }
    }

    /// Cancels the offsets and forgets the last request and the last finished run.
    pub(super) fn clear(&mut self, app: &mut VectorcraftApp) {
        self.stop(app);
        self.made = None;
        self.asked = None;
    }

    /// For OK with `command` and `params`: waits for the offsets in progress when they are the ones it draws, and cancels
    /// them otherwise.
    pub(super) fn finish(&mut self, app: &mut VectorcraftApp, command: &str, params: &Value) {
        if let Some(running) = self.running.take_if(|running| running.run.is_for(&app.session, command, params)) {
            // An error means that the thread ended early: the document then draws without them.
            let _ = running.done.recv();
        }
        self.stop(app);
    }

    /// The cancel token of the offsets in progress.
    #[cfg(test)]
    pub(super) fn token(&self) -> Option<CancelToken> {
        self.running.as_ref().map(|running| running.cancel.0.clone())
    }

    /// Waits for the thread of the offsets in progress, or of the canceled ones, to end and leaves that for the next frame
    /// to find.
    #[cfg(test)]
    pub(super) fn wait(&mut self) {
        let done = self.running.as_mut().map(|running| &mut running.done).or(self.stopping.as_mut()).expect("offsets were started");
        done.recv().expect("the offsets were made");
        let (tx, received) = channel();
        let _ = tx.send(());
        *done = received;
    }

    /// Has the thread of the offsets in progress end without a word.
    #[cfg(test)]
    pub(super) fn lose_result(&mut self) {
        self.running.as_mut().expect("offsets are in progress").done = channel().1;
    }
}
