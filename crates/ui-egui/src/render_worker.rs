//! Background rendering (native): heavy documents render off the UI thread while the canvas shows
//! the previous frame reprojected to the current view. A second worker renders a low-resolution
//! frame for the parts that frame does not reach (`canvas::fill_uncovered`). Light documents
//! render synchronously so edits never lag behind overlays, after a first frame that renders here
//! too: the UI thread waits for it only briefly (`canvas::raster::FIRST_FRAME_GRACE`).

use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvError, SyncSender, TrySendError, channel, sync_channel};
#[cfg(test)]
use std::sync::mpsc::{Sender, TryRecvError};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};

use craft::platform::clock::monotonic_ms;
use craft_geom::Affine;
use vectorcraft_doc::Document;
use vectorcraft_engine::file_access::ScopeHandle;
use vectorcraft_engine::guard;
use vectorcraft_render::effects::stroke::{trim_generation, with_trim_inner_lobes};
use vectorcraft_render::{RenderOptions, Rendered, Renderer};
use vectorcraft_text::FontWait;

use crate::CacheKey;

pub struct Job {
    pub key: CacheKey,
    pub doc: Arc<Document>,
    pub w: u32,
    pub h: u32,
    pub view: Affine,
    pub opts: RenderOptions,
    /// The automation roots in force where the job was made: the render reads linked files under
    /// them, as it would on that thread.
    pub scope: ScopeHandle,
    /// Whether type waits for the installed fonts' first scan where the job was made: it is laid
    /// out in the same fonts here.
    pub fonts: FontWait,
    /// The document's deferred live-effect plug-in stages and first-view budget: the render runs
    /// inside their view ([`vectorcraft_plugins::deferred::Deferrals::view`]).
    pub effects: vectorcraft_plugins::deferred::Deferrals,
    /// The render may copy pixels from the worker's last frame ([`crate::canvas::render_job`]).
    /// Off: it renders the whole frame.
    pub may_copy: bool,
    /// The worker may keep the frame for its next frame to copy from
    /// ([`crate::canvas::render_job`]). Off: the worker holds no frame after this one.
    pub may_keep: bool,
    /// The display profile the finished frame is converted into ([`crate::display_profile`]).
    /// The frame the worker keeps stays sRGB.
    pub display: Option<Arc<craft::color_ui::display::DisplayTransform>>,
}

pub struct Done {
    pub key: CacheKey,
    pub contour_fallback: bool,
    pub placement_refusal: bool,
    pub contour_reduced: bool,
    /// The document rendered, and the options it was rendered with.
    pub doc: Arc<Document>,
    pub opts: RenderOptions,
    /// The frame's pixels, a pixel a word ([`Renderer::render_words`]).
    pub img: Rendered<Vec<u32>>,
    pub ms: f64,
    /// [`vectorcraft_render::FrameStats::moved`] of the frame.
    pub moved: usize,
    /// The frame holds pixels copied from the worker's last frame, or drawn from a drag's layers
    /// ([`crate::canvas::render_job`]), and `ms` is the time of the copy and of the parts rendered.
    pub reused: bool,
    /// The frame drew art in a way that depends on its size
    /// ([`vectorcraft_render::FrameStats::view_sized`]): a part of it drawn on its own may differ.
    pub view_sized: bool,
    /// The frame drew stacked images each on its own ([`vectorcraft_render::FrameStats::stacks_deferred`]):
    /// it is rendered again once the view is still.
    pub deferred: bool,
    /// The frame leaves out a CMYK image there isn't enough memory for the inks of: it is rendered
    /// again later.
    pub no_inks: bool,
}

/// What the worker sends back for a job: its frame, or the key of a frame that has no pixels.
enum Completion {
    /// A finished frame, drawn with its key's stroke trimming setting.
    Rendered(Box<Done>),
    /// The key of a frame discarded while the stroke trimming setting changed.
    Discarded(Box<CacheKey>),
    /// The key of a frame whose render panicked.
    Failed(Box<CacheKey>),
}

impl Completion {
    /// The key of the frame the worker finished.
    fn key(&self) -> &CacheKey {
        match self {
            Self::Rendered(done) => &done.key,
            Self::Discarded(key) | Self::Failed(key) => key,
        }
    }
}

/// How many times in a row the render of one frame fails before [`Worker::submit`] refuses it. A
/// job for it queued by then is still rendered. Each try after the first has a new renderer,
/// without what the last one kept.
const MOST_TRIES: u8 = 2;

/// The frame whose render failed last. A failure of another frame replaces it. A finished frame
/// or a return to a different frame already shown clears it. A frame that leaves stacks for later
/// ([`Done::deferred`]) keeps its own failure count.
struct Failure {
    key: CacheKey,
    /// How many times in a row it failed.
    tries: u8,
    /// [`Worker::take_gave_up`] has told of it.
    told: bool,
}

/// The sending side of a controlled worker ([`Worker::test_channel`]): tests send finished frames.
#[cfg(test)]
pub(crate) struct TestDoneSender(Sender<Completion>);

#[cfg(test)]
impl TestDoneSender {
    pub(crate) fn send(&self, done: Done) -> Result<(), &'static str> {
        self.0.send(Completion::Rendered(Box::new(done))).map_err(|_| "the worker's receiver has closed")
    }

    /// Send what the worker thread sends when the render of frame `key` panics.
    pub(crate) fn fail(&self, key: CacheKey) -> Result<(), &'static str> {
        self.0.send(Completion::Failed(Box::new(key))).map_err(|_| "the worker's receiver has closed")
    }
}

/// Render `job` as the worker thread does: inside the job's automation roots and deferred
/// effects, with the worker's renderer `r` and its last frame `kept`.
pub(crate) fn render(r: &mut Renderer, kept: &mut Option<crate::canvas::KeptFrame>, job: Job) -> Done {
    let t0 = monotonic_ms();
    let _fonts = job.fonts.clone().enter();
    let frame = job.scope.clone().run(|| job.effects.view(|| crate::canvas::render_job(r, kept, &job)));
    let ms = monotonic_ms() - t0;
    Done {
        key: job.key,
        doc: job.doc,
        opts: job.opts,
        img: frame.img,
        contour_fallback: frame.contour_fallback,
        placement_refusal: frame.placement_refusal,
        contour_reduced: frame.contour_reduced,
        ms,
        moved: frame.moved,
        reused: frame.reused,
        view_sized: frame.view_sized,
        deferred: frame.deferred,
        no_inks: frame.no_inks,
    }
}

/// What waits for the worker thread.
#[derive(Default)]
struct Next {
    /// The worker drops what it keeps of the documents drawn so far, before the job ([`Worker::release_closed`]).
    release: bool,
    /// The job: a newer one replaces it.
    job: Option<Job>,
}

type Waiting = Mutex<Next>;

fn lock(waiting: &Waiting) -> MutexGuard<'_, Next> {
    waiting.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the worker thread does next.
pub(crate) enum Work {
    /// Drop what it keeps of the documents drawn so far.
    Release,
    /// Render a frame.
    Render(Box<Job>),
}

/// The canvas's end of the jobs. It does not keep the job that waits: the worker thread frees it
/// when it ends.
struct Queue {
    waiting: Weak<Waiting>,
    signal: SyncSender<()>,
}

impl Queue {
    /// Put `job` in place of the one that waits. False when the worker thread has ended.
    fn send(&self, job: Job) -> bool {
        let Some(waiting) = self.waiting.upgrade() else { return false };
        // Freed at the end of this call, after the lock: a document takes time to free.
        let _replaced = lock(&waiting).job.replace(job);
        self.signal()
    }

    /// Ask the thread to drop what it keeps of the documents drawn so far, and take back the job that waits when its
    /// document is not in `open`.
    fn release(&self, open: &[u64]) -> Option<Job> {
        let waiting = self.waiting.upgrade()?;
        let closed = {
            let mut next = lock(&waiting);
            next.release = true;
            next.job.take_if(|job| !is_open(&job.key, open))
        };
        self.signal();
        closed
    }

    /// Wake the thread. False when it has ended.
    fn signal(&self) -> bool {
        !matches!(self.signal.try_send(()), Err(TrySendError::Disconnected(())))
    }

    /// True once the worker thread's end of the jobs has been dropped: the thread has ended.
    fn ended(&self) -> bool {
        self.waiting.strong_count() == 0
    }
}

/// The worker thread's end of the jobs: the one that waits, and a signal that one was put there.
pub(crate) struct Jobs {
    waiting: Arc<Waiting>,
    queued: Receiver<()>,
}

impl Jobs {
    /// The canvas's end of the jobs, and the worker thread's.
    fn channel() -> (Queue, Self) {
        let waiting = Arc::<Waiting>::default();
        // One signal stands for the one job that waits.
        let (signal, queued) = sync_channel(1);
        (Queue { waiting: Arc::downgrade(&waiting), signal }, Self { waiting, queued })
    }

    /// The next work, a release before the newest job, waiting for some; an error once the worker's owner has dropped it.
    pub(crate) fn next(&self) -> Result<Work, RecvError> {
        loop {
            if let Some(work) = self.take_work() {
                return Ok(work);
            }
            // The work signaled can have been taken for the signal before: then this loops once more.
            self.queued.recv()?;
        }
    }

    /// The next work, if any waits.
    fn take_work(&self) -> Option<Work> {
        let mut next = lock(&self.waiting);
        if std::mem::take(&mut next.release) {
            return Some(Work::Release);
        }
        next.job.take().map(|job| Work::Render(Box::new(job)))
    }

    /// The newest job, waiting for one.
    #[cfg(test)]
    pub(crate) fn recv(&self) -> Result<Job, RecvError> {
        loop {
            if let Work::Render(job) = self.next()? {
                return Ok(*job);
            }
        }
    }

    /// The newest job, if one waits.
    #[cfg(test)]
    pub(crate) fn try_recv(&self) -> Result<Job, TryRecvError> {
        let signal = self.queued.try_recv();
        self.take().ok_or(signal.err().unwrap_or(TryRecvError::Empty))
    }

    #[cfg(test)]
    fn take(&self) -> Option<Job> {
        lock(&self.waiting).job.take()
    }
}

/// Whether the document of frame `key` is one of `open`, by uid.
fn is_open(key: &CacheKey, open: &[u64]) -> bool {
    open.iter().any(|uid| *uid as usize == key.doc)
}

pub struct Worker {
    tx: Queue,
    rx: Receiver<Completion>,
    ready: Option<Done>,
    pub pending: Option<CacheKey>,
    disconnected: bool,
    failure: Option<Failure>,
    /// The documents ([`CacheKey::doc`]) with a frame whose render failed.
    failed_docs: HashSet<usize>,
    /// The thread dropped its renderer's caches and last frame.
    released: Arc<AtomicBool>,
}

impl Worker {
    /// Spawn the worker thread (None on wasm, where rendering stays synchronous).
    pub fn spawn(ctx: egui::Context) -> Option<Self> {
        Self::spawn_with_render(ctx, trim_generation, render)
    }

    /// Spawn with the generation reader and frame renderer used for each job. The thread outlives a
    /// render that panics: the job's key is sent back, and the next job gets a new renderer.
    pub(crate) fn spawn_with_render(
        ctx: egui::Context,
        generation: impl Fn() -> u64 + Send + 'static,
        mut draw: impl FnMut(&mut Renderer, &mut Option<crate::canvas::KeptFrame>, Job) -> Done + Send + 'static,
    ) -> Option<Self> {
        if cfg!(target_arch = "wasm32") {
            return None;
        }
        let (tx, jobs) = Jobs::channel();
        let (done_tx, rx) = channel();
        let released = Arc::new(AtomicBool::new(false));
        let thread_released = Arc::clone(&released);
        std::thread::Builder::new()
            .name("vectorcraft-render".into())
            .spawn(move || {
                let mut r = Renderer::new();
                let mut kept = None;
                let mut logged = None;
                while let Ok(work) = jobs.next() {
                    let job = match work {
                        Work::Render(job) => *job,
                        Work::Release => {
                            r.release();
                            kept = None;
                            thread_released.store(true, Ordering::Release);
                            ctx.request_repaint();
                            continue;
                        }
                    };
                    let key = job.key.clone();
                    let trim_before = generation();
                    // The frame draws strokes as the job's key asks, whatever the process-wide setting.
                    let drawn =
                        guard::catch_panic_unlogged(|| with_trim_inner_lobes(job.key.trim_inner_stroke_lobes, || draw(&mut r, &mut kept, job)));
                    let trim_after = generation();
                    let completion = match drawn {
                        Ok(done) if trim_before == trim_after => Completion::Rendered(Box::new(done)),
                        // Let the canvas retry when trimming changed during the render.
                        Ok(done) => {
                            kept = None;
                            Completion::Discarded(Box::new(done.key))
                        }
                        // The renderer may have stopped between two changes to what it keeps.
                        Err(msg) => {
                            (r, kept) = (Renderer::new(), None);
                            if logged.as_ref() != Some(&msg) {
                                guard::log_caught(&msg);
                                logged = Some(msg);
                            }
                            Completion::Failed(Box::new(key))
                        }
                    };
                    if done_tx.send(completion).is_err() {
                        break;
                    }
                    ctx.request_repaint();
                }
            })
            .ok()?;
        Some(Self { tx, rx, ready: None, pending: None, disconnected: false, failure: None, failed_docs: HashSet::new(), released })
    }

    /// A controlled worker: tests receive jobs and decide when a frame completes.
    #[cfg(test)]
    pub(crate) fn test_channel() -> (Self, Jobs, TestDoneSender) {
        let (tx, jobs) = Jobs::channel();
        let (done_tx, rx) = channel();
        let worker = Self {
            tx,
            rx,
            ready: None,
            pending: None,
            disconnected: false,
            failure: None,
            failed_docs: HashSet::new(),
            released: Arc::new(AtomicBool::new(false)),
        };
        (worker, jobs, TestDoneSender(done_tx))
    }

    /// Queue `job` in place of the one that waits, unless the job pending is the same frame or the
    /// worker gave that frame up ([`Self::gave_up`]). Whether it was queued.
    pub fn submit(&mut self, job: Job) -> bool {
        if self.pending.as_ref() == Some(&job.key) || self.gave_up(&job.key) {
            return false;
        }
        self.pending = Some(job.key.clone());
        let sent = self.tx.send(job);
        if !sent {
            self.mark_disconnected();
        }
        sent
    }

    /// Drop the queued job and finished frames of documents whose uids are absent from `open`. Once the thread finishes
    /// rendering, it drops its renderer's caches and last frame regardless of their document. The next frame renders
    /// whole.
    pub(crate) fn release_closed(&mut self, open: &[u64]) {
        if let Some(job) = self.tx.release(open)
            && self.pending.as_ref() == Some(&job.key)
        {
            self.pending = None;
        }
        self.drop_closed_frames(open);
    }

    /// Drop closed documents' finished frames and failures. Return whether the thread has released its caches since the
    /// last call.
    pub(crate) fn forget_closed(&mut self, open: &[u64]) -> bool {
        let released = self.released.swap(false, Ordering::Acquire);
        self.drop_closed_frames(open);
        released
    }

    /// Drop finished frames and failures of documents that are not in `open`, by uid.
    fn drop_closed_frames(&mut self, open: &[u64]) {
        self.ready.take_if(|done| !is_open(&done.key, open));
        self.failure.take_if(|f| !is_open(&f.key, open));
        self.failed_docs.retain(|doc| open.iter().any(|uid| *uid as usize == *doc));
        if let Some(done) = self.newest(None, Some(open)) {
            self.ready = Some(done);
        }
    }

    fn mark_disconnected(&mut self) {
        self.pending = None;
        self.disconnected = true;
    }

    /// The completions' sending end has been dropped. The worker counts as disconnected only once
    /// its thread's end of the jobs is gone too, since a controlled worker's jobs can outlive it.
    fn completions_closed(&mut self) {
        if self.tx.ended() {
            self.mark_disconnected();
        }
    }

    /// The render thread has shut down; draw subsequent frames on the caller.
    pub(crate) fn disconnected(&self) -> bool {
        self.disconnected
    }

    /// The render of frame `key` failed [`MOST_TRIES`] times in a row. It can be queued again once
    /// a frame finishes, another frame fails, or the canvas returns to a different frame already shown.
    pub(crate) fn gave_up(&self, key: &CacheKey) -> bool {
        self.failure.as_ref().is_some_and(|f| f.tries >= MOST_TRIES && f.key == *key)
    }

    /// Whether any frame is given up ([`Self::gave_up`]).
    pub(crate) fn gave_any_up(&self) -> bool {
        self.failure.as_ref().is_some_and(|f| f.tries >= MOST_TRIES)
    }

    /// Drop the count of failed renders of a frame other than `key`, which the canvas shows.
    pub(crate) fn forget_other(&mut self, key: &CacheKey) {
        if self.failure.as_ref().is_some_and(|f| f.key != *key) {
            self.failure = None;
        }
    }

    /// The render of a frame of document `doc` ([`CacheKey::doc`]) failed on this worker.
    pub(crate) fn failed_in(&self, doc: usize) -> bool {
        self.failed_docs.contains(&doc)
    }

    /// Whether the worker gave frame `key` up ([`Self::gave_up`]), true only the first time.
    pub(crate) fn take_gave_up(&mut self, key: &CacheKey) -> bool {
        self.gave_up(key) && self.failure.as_mut().is_some_and(|f| !std::mem::replace(&mut f.told, true))
    }

    /// Take in completions, keeping the newest finished frame for the next poll or wait.
    pub(crate) fn look(&mut self) {
        if let Some(done) = self.newest(None, None) {
            self.ready = Some(done);
        }
    }

    /// The newest finished frame, if any.
    pub fn poll(&mut self) -> Option<Done> {
        self.look();
        self.ready.take()
    }

    /// The newest finished frame, waiting up to `timeout` for one when none has finished yet.
    /// A discarded or failed frame can end the wait early with `None`.
    pub fn wait(&mut self, timeout: std::time::Duration) -> Option<Done> {
        if self.ready.is_some() {
            return self.poll();
        }
        match self.rx.recv_timeout(timeout) {
            Ok(first) => self.newest(Some(first), None),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => None,
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                self.completions_closed();
                None
            }
        }
    }

    /// Wait for the next completion in a controlled render test.
    #[cfg(test)]
    pub(crate) fn wait_for_completion(&mut self) -> Option<Done> {
        let completion = self.rx.recv().expect("the worker completes the job");
        self.newest(Some(completion), None)
    }

    /// The newest finished frame of the completions sent, `first` before them, also when a frame
    /// without pixels was sent after it. If `open` is given, settle only completions of those
    /// documents. Only the last completion can clear the pending job.
    fn newest(&mut self, first: Option<Completion>, open: Option<&[u64]>) -> Option<Done> {
        let accepts = |c: &Completion| open.is_none_or(|open| is_open(c.key(), open));
        let mut last = first;
        let mut finished = None;
        loop {
            match self.rx.try_recv() {
                Ok(c) => {
                    if let Some(previous) = last.replace(c).filter(accepts) {
                        finished = self.settle(previous).or(finished);
                    }
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    self.completions_closed();
                    break;
                }
            }
        }
        let last = last?;
        if self.pending.as_ref() == Some(last.key()) {
            self.pending = None;
        }
        accepts(&last).then(|| self.settle(last)).flatten().or(finished)
    }

    /// Record the effect on the failure count and return the frame if it has pixels.
    fn settle(&mut self, completion: Completion) -> Option<Done> {
        match completion {
            Completion::Rendered(done) => {
                self.failure = self.failure.take().filter(|f| done.deferred && f.key == done.key);
                Some(*done)
            }
            Completion::Discarded(_) => None,
            Completion::Failed(key) => {
                self.failed_docs.insert(key.doc);
                match self.failure.as_mut().filter(|f| f.key == *key) {
                    Some(f) => f.tries = f.tries.saturating_add(1),
                    None => self.failure = Some(Failure { key: *key, tries: 1, told: false }),
                }
                None
            }
        }
    }
}
