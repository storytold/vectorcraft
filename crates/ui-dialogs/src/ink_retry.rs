//! What the dialogs and panels of this crate use of the app's `ink_retry`.

use crate::canvas::INKS_RETRY_SECS;
use craft::platform::clock::monotonic_ms;
use craft::ui::primitives::textures::{Revision, ThumbRender, ThumbRequest, ThumbSource};
use craft::ui::runtime::frame;
use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};
use vectorcraft_render::{DecodeFailures, decode_failures};

/// Once this many pictures are remembered, another one makes the app forget them all, and those shown are made again.
const MAX_REMEMBERED: usize = 1024;
/// The most forgotten pictures whose ids are kept. Past this many, only those forgotten last are.
const MAX_FORGOTTEN: usize = 64 * MAX_REMEMBERED;

/// Each slow draw adds this multiple of its draw time to the viewport's rest before slow retries.
/// A job uses the same multiple for its own wait.
const REST: f64 = 10.0;
/// An ordinary picture is shown for at least this multiple of its draw time before a retry.
const ORDINARY_REST: f64 = 1.0;

/// Tracks a frame's first picture request and the rest shared by its viewport's slow pictures.
#[derive(Clone, Copy, Debug, Default)]
struct Pace {
    /// Stores the frame time in seconds and its first picture request in monotonic milliseconds.
    frame: Option<(f64, f64)>,
    /// Stores the earliest frame time at which a slow picture may be retried.
    rests_until: f64,
}

impl Pace {
    /// Returns the seconds since this frame's first picture request. The time `at` is in monotonic milliseconds.
    /// A frame time that goes backwards starts the viewport's clock anew.
    fn since_first(&mut self, frame: f64, at: f64) -> f64 {
        if let Some((previous, first)) = self.frame {
            if frame < previous {
                *self = Self::default();
            } else if frame.to_bits() == previous.to_bits() {
                return (at - first) / 1000.0;
            }
        }
        self.frame = Some((frame, at));
        0.0
    }

    /// Adds a slow draw's rest after `finished` or the end of the rest already owed.
    fn rest_after(&mut self, finished: f64, took: f64) -> f64 {
        self.rests_until = self.rests_until.max(finished) + REST * took;
        self.rests_until
    }
}

/// Runs `f` with the pace of the current viewport.
fn with_pace<T>(ctx: &egui::Context, f: impl FnOnce(&mut Pace) -> T) -> T {
    let id = egui::Id::unique(("vc-ink-retry-pace", ctx.viewport_id()));
    ctx.data_mut(|data| f(data.get_temp_mut_or_default::<Pace>(id)))
}

/// What is known of a picture that was made without an image.
struct Picture {
    /// Which making of the picture this is: part of its revision.
    tries: u64,
    /// Whether it still shows without the image.
    incomplete: bool,
    /// The last making, which was without the image. `None` once the picture is being made again.
    lacking: Option<Lacking>,
}

/// A making of a picture that left out an image.
#[derive(Clone, Copy)]
struct Lacking {
    /// The time of the frame that drew the picture, in seconds from [`frame::clock`].
    /// For a job, the next request for the picture sets this time.
    since: Option<f64>,
    /// How long after that the picture is made again, in seconds.
    wait: f64,
    /// Records whether the viewport must finish resting before drawing this picture again.
    slow: bool,
}

impl Lacking {
    /// Records a retry at least two seconds after the frame time. An ordinary picture that finished
    /// `elapsed` seconds after the frame's first picture request also stays for at least its draw time.
    fn in_frame(frame: f64, elapsed: f64, took: f64, rest: f64) -> Self {
        let slow = rest >= REST;
        let wait = if slow { INKS_RETRY_SECS } else { INKS_RETRY_SECS.max(elapsed + took * rest) };
        Self { since: Some(frame), wait, slow }
    }

    /// Returns seconds left in the wait, including the viewport's rest for a slow picture.
    /// The first request starts a job's wait. An earlier viewport clock moves the start back.
    fn left(&mut self, now: f64, rests_until: f64) -> f64 {
        let since = self.since.get_or_insert(now);
        *since = since.min(now);
        let due = *since + self.wait;
        (if self.slow { due.max(rests_until) } else { due }) - now
    }
}

/// The pictures made without an image.
#[derive(Default)]
struct Pictures {
    /// By [`picture_id`].
    known: HashMap<u64, Picture>,
    /// The pictures that showed without an image when they were forgotten, at most [`MAX_FORGOTTEN`].
    /// [`Self::find`] puts one that is used again back into `known`.
    forgotten: HashSet<u64>,
    /// The [`Picture::tries`] of a picture that isn't in `known`. It rises past those forgotten, so
    /// that a store holding one of them doesn't take it for current.
    first: u64,
}

impl Pictures {
    /// The picture `id`, when it is known. One that was forgotten while it showed without an image is known again as a
    /// picture that is being made again.
    fn find(&mut self, id: u64) -> Option<&mut Picture> {
        if self.forgotten.remove(&id) {
            self.known.insert(id, Picture { tries: self.first, incomplete: true, lacking: None });
        }
        self.known.get_mut(&id)
    }

    /// Note that picture `id` was made in no time, at time `now` when that is known, without an image
    /// when it `lacks` one.
    #[cfg(any(test, feature = "testing"))]
    fn note(&mut self, id: u64, lacks: bool, now: Option<f64>) {
        self.note_made(id, lacks.then_some(Lacking { since: now, wait: INKS_RETRY_SECS, slow: false }));
    }

    /// Note that picture `id` was made, without an image for want of memory for its inks when it is
    /// `lacking` one. One that has its images before it was to be made again counts as another making:
    /// another place may still show it without the image.
    fn note_made(&mut self, id: u64, lacking: Option<Lacking>) {
        if lacking.is_none() {
            if let Some(picture) = self.find(id) {
                picture.incomplete = false;
                picture.tries += u64::from(picture.lacking.take().is_some());
            }
            return;
        }
        if self.find(id).is_none() && self.known.len() >= MAX_REMEMBERED {
            self.first = self.known.values().map(|picture| picture.tries).fold(self.first, u64::max) + 1;
            if self.forgotten.len() + self.known.len() > MAX_FORGOTTEN {
                self.forgotten.clear();
            }
            self.forgotten.extend(self.known.drain().filter(|(_, picture)| picture.incomplete).map(|(known, _)| known));
        }
        let first = self.first;
        let picture = self.known.entry(id).or_insert(Picture { tries: first, incomplete: true, lacking: None });
        (picture.incomplete, picture.lacking) = (true, lacking);
    }

    /// Note that picture `id` could not be made, in the making `lacking` tells of. Whether it still shows
    /// without an image, and so is made again.
    fn note_failed(&mut self, id: u64, lacking: Lacking) -> bool {
        let Some(picture) = self.find(id).filter(|picture| picture.incomplete) else { return false };
        picture.lacking = Some(lacking);
        true
    }

    /// Whether picture `id` was last made without an image and isn't being made again yet.
    #[cfg(test)]
    fn lacks(&self, id: u64) -> bool {
        self.known.get(&id).is_some_and(|picture| picture.lacking.is_some())
    }

    /// Returns the retry generation and the time until the picture's wait and any viewport rest end.
    fn tries(&mut self, id: u64, now: f64, rests_until: f64) -> (u64, Option<f64>) {
        let first = self.first;
        let Some(picture) = self.find(id) else { return (first, None) };
        let Some(lacking) = &mut picture.lacking else { return (picture.tries, None) };
        let left = lacking.left(now, rests_until);
        if left > 0.0 {
            return (picture.tries, Some(left));
        }
        picture.lacking = None;
        picture.tries += 1;
        (picture.tries, None)
    }
}

static PICTURES: Mutex<Option<Pictures>> = Mutex::new(None);

/// Runs `f` on the pictures of the app.
fn with_pictures<T>(f: impl FnOnce(&mut Pictures) -> T) -> T {
    // Entries are only added, changed and removed whole.
    let mut pictures: MutexGuard<'static, _> = PICTURES.lock().unwrap_or_else(PoisonError::into_inner);
    f(pictures.get_or_insert_with(Pictures::default))
}

/// Names the picture `key` of the store named `store`.
fn picture_id(store: impl Hash, key: impl Hash) -> u64 {
    Revision::of(&(store, key)).get()
}

/// Which making of picture `id` to show at time `now`, with a frame asked for when the next is due.
/// The framework's request also runs the memoized view the picture shows in.
fn tries_shown(ctx: &egui::Context, id: u64, now: f64) -> u64 {
    let at = monotonic_ms();
    let rests_until = with_pace(ctx, |pace| {
        pace.since_first(now, at);
        pace.rests_until
    });
    let (tries, left) = with_pictures(|pictures| pictures.tries(id, now, rests_until));
    if let Some(left) = left {
        frame::request_repaint_after(ctx, left);
    }
    tries
}

/// The revision of making `tries` of a picture of contents at `revision`.
fn retried(revision: Revision, tries: u64) -> Revision {
    match tries {
        0 => revision,
        tries => Revision::of(&(revision, tries)),
    }
}

/// Returns the wait for a picture made by a job, starting with the next request for the picture.
fn wait_after(took: f64, rest: f64) -> f64 {
    INKS_RETRY_SECS.max(took * rest)
}

/// What came of making a picture.
#[derive(Clone, Copy)]
enum Outcome {
    /// It was drawn.
    Drawn,
    /// It can't be drawn now. Its cache keeps the one it had.
    Failed,
    /// A job draws it later.
    Later,
}

impl Outcome {
    /// What came of a picture that may fail to be made.
    fn of<T, E>(made: &Result<T, E>) -> Self {
        if made.is_ok() { Self::Drawn } else { Self::Failed }
    }
}

/// Records the outcome of making a picture and returns whether a picture without an image needs a retry.
fn note_outcome(id: u64, before: u64, outcome: Outcome, lacking: Lacking) -> bool {
    let no_memory = DecodeFailures::since(before).no_memory_for_inks();
    with_pictures(|pictures| match outcome {
        Outcome::Drawn => {
            pictures.note_made(id, no_memory.then_some(lacking));
            no_memory
        }
        Outcome::Failed => pictures.note_failed(id, lacking),
        Outcome::Later => false,
    })
}

/// Draws a picture on the UI thread and requests a frame when its retry is due.
fn draw_noted<T>(ctx: &egui::Context, id: u64, rest: f64, draw: impl FnOnce() -> T, outcome: impl FnOnce(&T) -> Outcome) -> T {
    let now = frame::clock(ctx);
    let began = monotonic_ms();
    with_pace(ctx, |pace| pace.since_first(now, began));
    let before = decode_failures();
    let made = draw();
    let finished = monotonic_ms();
    let took = (finished - began) / 1000.0;
    let elapsed = with_pace(ctx, |pace| pace.since_first(now, finished));
    let mut lacking = Lacking::in_frame(now, elapsed, took, rest);
    if note_outcome(id, before, outcome(&made), lacking) {
        let rests_until = if lacking.slow { with_pace(ctx, |pace| pace.rest_after(now + elapsed, took)) } else { 0.0 };
        frame::request_repaint_after(ctx, (lacking.left(now, rests_until) - elapsed).max(0.0));
    }
    made
}

/// Makes a [`KeptPicture`] or a thumbnail that [`InkRetry`] leaves to a job. A job can run on the UI
/// thread or a worker thread. Its wait runs independently of the viewport's rest on either thread.
/// If the job is dropped before making the picture or panics during the draw, a picture that shows
/// without an image is made again after another wait.
#[derive(Debug)]
pub struct PictureJob {
    /// Where the picture shows.
    ctx: egui::Context,
    id: u64,
    rest: f64,
    made: bool,
}

impl PictureJob {
    /// Makes the picture with `make`, and notes whether it lacks an image. The wait before it is made
    /// again starts when it is next asked for.
    pub fn make<T>(self, make: impl FnOnce() -> T) -> T {
        self.noted(make, |_| Outcome::Drawn)
    }

    /// [`Self::make`] for a picture that `make` may fail to make, as [`KeptPicture::try_draw_slow`]
    /// does.
    pub fn try_make<T, E>(self, make: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        self.noted(make, Outcome::of)
    }

    /// Makes the picture and records the wait for its next request.
    fn noted<T>(mut self, make: impl FnOnce() -> T, outcome: impl FnOnce(&T) -> Outcome) -> T {
        let (began, before) = (monotonic_ms(), decode_failures());
        let made = make();
        let took = (monotonic_ms() - began) / 1000.0;
        let lacking = Lacking { since: None, wait: wait_after(took, self.rest), slow: false };
        note_outcome(self.id, before, outcome(&made), lacking);
        self.made = true;
        made
    }
}

impl Drop for PictureJob {
    /// Rearms a retry when the job ends without making a picture that still lacks an image.
    fn drop(&mut self) {
        let lacking = Lacking { since: None, wait: INKS_RETRY_SECS, slow: false };
        if !self.made && with_pictures(|pictures| pictures.note_failed(self.id, lacking)) {
            self.ctx.request_repaint();
        }
    }
}

/// Tracks retries for a picture kept by key that lacks a CMYK image for want of memory for its inks.
/// While shown, a picture drawn during a frame is retried at least two seconds after that frame's
/// time. An ordinary picture also stays visible for at least its draw time after it finishes.
/// Slow draws during a frame share a rest with other slow draws of the same viewport.
pub struct KeptPicture<'a> {
    ctx: &'a egui::Context,
    id: u64,
}

impl<'a> KeptPicture<'a> {
    /// The picture kept for `key` by the cache named `store`, shown in `ctx`.
    pub fn new(ctx: &'a egui::Context, store: &'static str, key: impl Hash) -> Self {
        Self { ctx, id: picture_id(store, key) }
    }

    /// A number the cache keeps the picture under beside its key: it changes when the picture is to
    /// be made again.
    pub fn tries(&self) -> u64 {
        tries_shown(self.ctx, self.id, frame::clock(self.ctx))
    }

    /// The revision to give a component that keeps the picture by it, for contents at `revision`: it
    /// changes when the picture is to be made again.
    pub fn revision(&self, revision: Revision) -> Revision {
        retried(revision, self.tries())
    }

    /// Makes the picture with `draw`. An incomplete picture waits at least as long as its draw took
    /// after it finishes before it is retried.
    pub fn draw<T>(&self, draw: impl FnOnce() -> T) -> T {
        draw_noted(self.ctx, self.id, ORDINARY_REST, draw, |_| Outcome::Drawn)
    }

    /// Makes the picture with `draw`. An incomplete picture adds `REST` times its draw time to the
    /// viewport's rest, which delays retries of all its slow pictures.
    pub fn draw_slow<T>(&self, draw: impl FnOnce() -> T) -> T {
        draw_noted(self.ctx, self.id, REST, draw, |_| Outcome::Drawn)
    }

    /// [`Self::draw_slow`] for a picture that `draw` may fail to make. When making a picture that lacks
    /// an image again fails, the cache keeps that one, and it is made again after another wait.
    pub fn try_draw_slow<T, E>(&self, draw: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
        draw_noted(self.ctx, self.id, REST, draw, Outcome::of)
    }

    /// Creates a job to make the picture on the UI thread or a worker thread. Its own wait starts
    /// at the next request and lasts at least ten times its draw time. The wait runs independently
    /// of the viewport's rest wherever the job runs.
    pub fn job(&self) -> PictureJob {
        PictureJob { ctx: self.ctx.clone(), id: self.id, rest: REST, made: false }
    }
}

/// Retries thumbnails that lack a CMYK image for want of memory for its inks. While shown, a
/// thumbnail drawn during a frame is retried at least two seconds after that frame's time.
/// It also stays visible for at least its draw time after it finishes.
/// Thumbnails made by a job wait from the next request.
pub struct InkRetry<'a, K, S> {
    ctx: egui::Context,
    /// Names the thumbnail store that keeps the pictures.
    store: S,
    source: &'a dyn ThumbSource<K>,
}

impl<'a, K: Hash, S: Hash + Copy> InkRetry<'a, K, S> {
    /// The pictures of `source`, shown in `ctx` from the thumbnail store named `store`.
    pub fn new(ctx: &egui::Context, store: S, source: &'a dyn ThumbSource<K>) -> Self {
        Self { ctx: ctx.clone(), store, source }
    }

    /// Names the picture of `key` at the source's `revision` and the request's side.
    fn id(&self, key: &K, revision: Revision, request: &ThumbRequest) -> u64 {
        picture_id(self.store, (key, revision, request.side))
    }

    /// The picture's revision at time `now`.
    pub fn revision_at(&self, key: &K, request: &ThumbRequest, now: f64) -> Revision {
        let revision = self.source.revision(key, request);
        retried(revision, tries_shown(&self.ctx, self.id(key, revision, request), now))
    }
}

impl<K: Hash, S: Hash + Copy> ThumbSource<K> for InkRetry<'_, K, S> {
    fn revision_guard(&self, key: &K, request: &ThumbRequest) -> Option<std::sync::Arc<dyn std::any::Any + Send + Sync>> {
        self.source.revision_guard(key, request)
    }

    fn revision(&self, key: &K, request: &ThumbRequest) -> Revision {
        self.revision_at(key, request, frame::clock(&self.ctx))
    }

    fn render(&self, key: &K, request: &ThumbRequest) -> ThumbRender {
        let id = self.id(key, self.source.revision(key, request), request);
        let outcome = |made: &ThumbRender| if matches!(made, ThumbRender::Later(_)) { Outcome::Later } else { Outcome::Drawn };
        match draw_noted(&self.ctx, id, ORDINARY_REST, || self.source.render(key, request), outcome) {
            ThumbRender::Later(job) => {
                let ctx = self.ctx.clone();
                ThumbRender::Later(Box::new(move |cancel| PictureJob { ctx, id, rest: ORDINARY_REST, made: false }.try_make(|| job(cancel))))
            }
            made => made,
        }
    }
}

/// What the interface's tests read of this module.
#[cfg(any(test, feature = "testing"))]
pub mod testing {
    use super::{Hash, picture_id, with_pictures};

    /// Notes that the picture `key` of the store named `store` was made without an image.
    pub fn lacks_image(store: &'static str, key: impl Hash) {
        with_pictures(|pictures| pictures.note(picture_id(store, key), true, None));
    }
}

#[cfg(test)]
mod tests;
