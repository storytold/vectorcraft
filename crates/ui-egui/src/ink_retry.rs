//! Thumbnails and other small pictures of art that leave out a CMYK image, for want of memory for
//! its inks, are made again while they are shown, as the canvas's frame is
//! ([`crate::CanvasCache::no_inks`]): the framework keeps a picture until its revision changes, and
//! memory coming back changes no document. [`InkRetry`] is for the pictures of the framework's
//! thumbnail stores, [`KeptPicture`] for those the app keeps itself.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};

use craft::ui::primitives::textures::{Revision, ThumbRender, ThumbRequest, ThumbSource};
use craft::ui::runtime::frame;
use vectorcraft_render::{DecodeFailures, decode_failures};

use crate::canvas::INKS_RETRY_SECS;

/// The most pictures remembered. Past it all are forgotten, and those shown are made again.
const MAX_REMEMBERED: usize = 1024;

/// What is known of a picture that was made without an image.
struct Picture {
    /// Which making of the picture this is: part of its revision.
    tries: u64,
    /// When it was last made without the image (seconds, [`frame::clock`]; set when it is next
    /// asked for, if it was made off the UI thread). `None` once it is being made again.
    lacking: Option<Option<f64>>,
}

/// The pictures made without an image.
#[derive(Default)]
struct Pictures {
    /// By [`picture_id`].
    known: HashMap<u64, Picture>,
    /// The [`Picture::tries`] of a picture that isn't in `known`. It rises past those forgotten, so
    /// that a store holding one of them doesn't take it for current.
    first: u64,
}

impl Pictures {
    /// Note that picture `id` was made, at time `now` when that is known, without an image for want
    /// of memory for its inks when it `lacks` one.
    fn note(&mut self, id: u64, lacks: bool, now: Option<f64>) {
        if !lacks {
            if let Some(picture) = self.known.get_mut(&id) {
                picture.lacking = None;
            }
            return;
        }
        if self.known.len() >= MAX_REMEMBERED && !self.known.contains_key(&id) {
            self.first = self.known.values().map(|picture| picture.tries).fold(self.first, u64::max) + 1;
            self.known.clear();
        }
        let first = self.first;
        self.known.entry(id).or_insert(Picture { tries: first, lacking: None }).lacking = Some(now);
    }

    /// Which making of picture `id` is shown, one more [`INKS_RETRY_SECS`] after it was made without
    /// an image, and how many seconds are left until then.
    fn tries(&mut self, id: u64, now: f64) -> (u64, Option<f64>) {
        let Some(picture) = self.known.get_mut(&id) else { return (self.first, None) };
        let Some(since) = &mut picture.lacking else { return (picture.tries, None) };
        let left = INKS_RETRY_SECS - (now - *since.get_or_insert(now));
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
    let (tries, left) = with_pictures(|pictures| pictures.tries(id, now));
    if let Some(left) = left {
        frame::request_repaint_after(ctx, left);
    }
    tries
}

/// Makes picture `id` on the UI thread with `draw`, and notes whether it lacks an image.
fn draw_noted<T>(ctx: &egui::Context, id: u64, draw: impl FnOnce() -> T) -> T {
    let failed = decode_failures();
    let made = draw();
    let lacks = DecodeFailures::since(failed).no_memory_for_inks();
    with_pictures(|pictures| pictures.note(id, lacks, Some(frame::clock(ctx))));
    if lacks {
        frame::request_repaint_after(ctx, INKS_RETRY_SECS);
    }
    made
}

/// A picture the app keeps itself, by a key. Without a CMYK image, for want of memory for its inks,
/// it is made again every [`INKS_RETRY_SECS`] while it is shown.
pub(crate) struct KeptPicture<'a> {
    ctx: &'a egui::Context,
    id: u64,
}

impl<'a> KeptPicture<'a> {
    /// The picture kept for `key` by the cache named `store`, shown in `ctx`.
    pub(crate) fn new(ctx: &'a egui::Context, store: &'static str, key: impl Hash) -> Self {
        Self { ctx, id: picture_id(store, key) }
    }

    /// A number the cache keeps the picture under beside its key: it changes when the picture is to
    /// be made again.
    pub(crate) fn tries(&self) -> u64 {
        tries_shown(self.ctx, self.id, frame::clock(self.ctx))
    }

    /// Makes the picture with `draw`.
    pub(crate) fn draw<T>(&self, draw: impl FnOnce() -> T) -> T {
        draw_noted(self.ctx, self.id, draw)
    }
}

/// The pictures of `source`, those without a CMYK image, for want of memory for its inks, made
/// again every [`INKS_RETRY_SECS`] while they are shown.
pub(crate) struct InkRetry<'a, K, S> {
    ctx: egui::Context,
    /// Names the thumbnail store that keeps the pictures.
    store: S,
    source: &'a dyn ThumbSource<K>,
}

impl<'a, K: Hash, S: Hash + Copy> InkRetry<'a, K, S> {
    /// The pictures of `source`, shown in `ctx` from the thumbnail store named `store`.
    pub(crate) fn new(ctx: &egui::Context, store: S, source: &'a dyn ThumbSource<K>) -> Self {
        Self { ctx: ctx.clone(), store, source }
    }

    /// Names the picture of `key` at the source's `revision` and the request's side.
    fn id(&self, key: &K, revision: Revision, request: &ThumbRequest) -> u64 {
        picture_id(self.store, (key, revision, request.side))
    }

    /// The picture's revision at time `now`.
    pub(crate) fn revision_at(&self, key: &K, request: &ThumbRequest, now: f64) -> Revision {
        let revision = self.source.revision(key, request);
        match tries_shown(&self.ctx, self.id(key, revision, request), now) {
            0 => revision,
            tries => Revision::of(&(revision, tries)),
        }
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
        match draw_noted(&self.ctx, id, || self.source.render(key, request)) {
            // The counts are those of the thread that renders.
            ThumbRender::Later(job) => ThumbRender::Later(Box::new(move |cancel| {
                let failed = decode_failures();
                let picture = job(cancel);
                let lacks = DecodeFailures::since(failed).no_memory_for_inks();
                with_pictures(|pictures| pictures.note(id, lacks, None));
                picture
            })),
            made => made,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A picture without an image is made again after [`INKS_RETRY_SECS`], as often as it still
    /// lacks the image, and keeps its revision once it has it.
    #[test]
    fn a_picture_is_made_again_until_it_has_the_image() {
        let mut pictures = Pictures::default();
        let id = 7;
        pictures.note(id, false, Some(1.0));
        assert_eq!(pictures.tries(id, 1.0), (0, None), "it lacks nothing");
        // Made off the UI thread: the wait starts when it is asked for.
        pictures.note(id, true, None);
        assert_eq!(pictures.tries(id, 5.0), (0, Some(INKS_RETRY_SECS)));
        assert_eq!(pictures.tries(id, 5.0 + INKS_RETRY_SECS / 2.0), (0, Some(INKS_RETRY_SECS / 2.0)));
        assert_eq!(pictures.tries(id, 5.0 + INKS_RETRY_SECS), (1, None), "made again");
        assert_eq!(pictures.tries(id, 50.0), (1, None), "once");
        // Made on the UI thread, still without the image.
        pictures.note(id, true, Some(50.0));
        assert_eq!(pictures.tries(id, 50.0 + INKS_RETRY_SECS), (2, None));
        pictures.note(id, false, Some(53.0));
        assert_eq!(pictures.tries(id, 500.0), (2, None), "the picture with the image stays");
    }

    /// Pictures forgotten for want of room, one never made again and one made again twice, are taken
    /// for changed, so those still shown are made again.
    #[test]
    fn a_forgotten_picture_is_made_again() {
        let mut pictures = Pictures::default();
        pictures.note(1, true, Some(0.0));
        pictures.note(2, true, Some(0.0));
        assert_eq!(pictures.tries(2, INKS_RETRY_SECS), (1, None));
        pictures.note(2, true, Some(10.0));
        assert_eq!(pictures.tries(2, 10.0 + INKS_RETRY_SECS), (2, None));
        for id in 3..=MAX_REMEMBERED as u64 + 1 {
            pictures.note(id, true, Some(20.0));
        }
        assert_eq!(pictures.known.len(), 1, "the rest are forgotten");
        assert_eq!(pictures.tries(1, 20.0).0, 3, "not the first making, which was without the image");
        assert_eq!(pictures.tries(2, 20.0).0, 3, "nor the third");
        pictures.note(1, true, Some(20.0));
        assert_eq!(pictures.tries(1, 20.0 + INKS_RETRY_SECS), (4, None), "and again while it lacks the image");
    }

    /// Two stores that keep a picture under one key each make their own again.
    #[test]
    fn a_picture_of_one_store_does_not_stop_the_other_stores_retry() {
        let ctx = crate::testing::ui_context();
        let lacking = KeptPicture::new(&ctx, "ink-retry-test-a", 1);
        let whole = KeptPicture::new(&ctx, "ink-retry-test-b", 1);
        with_pictures(|pictures| pictures.note(lacking.id, true, Some(0.0)));
        whole.draw(|| ());
        let first = tries_shown(&ctx, lacking.id, 0.0);
        assert_ne!(tries_shown(&ctx, lacking.id, INKS_RETRY_SECS), first);
    }

    /// A memoized view, which otherwise adds its last run again, runs once the picture it shows is to
    /// be made again.
    #[test]
    fn a_memoized_view_runs_when_its_picture_is_due() {
        use craft::ui::contract::{MemoView, Show as _};
        thread_local! {
            static RUNS: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
            static TRIES: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
        }
        fn body(_: &mut (), ui: &mut egui::Ui) {
            RUNS.set(RUNS.get() + 1);
            TRIES.set(KeptPicture::new(ui.ctx(), "ink-retry-test-memo", 1).tries());
            craft::ui::display::Text::new("Picture").show(ui);
        }
        let mut app = crate::VectorcraftApp::new(vectorcraft_engine::Session::new(), Default::default());
        let ctx = crate::testing::ui_context();
        let mut frame = |time: f64| {
            let screen_rect = Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(300.0, 200.0)));
            let raw = egui::RawInput { screen_rect, time: Some(time), ..Default::default() };
            crate::testing::part_frame(&mut app, &ctx, raw, |_, ui| {
                let _ = MemoView::new("picture", (), body).show(ui);
            });
        };
        let id = picture_id("ink-retry-test-memo", 1);
        with_pictures(|pictures| pictures.note(id, true, None));
        for i in 0..5 {
            frame(1.0 + f64::from(i) / 100.0);
        }
        let (runs, tries) = (RUNS.get(), TRIES.get());
        assert!(runs > 0);
        frame(1.0 + INKS_RETRY_SECS / 2.0);
        assert_eq!(RUNS.get(), runs, "the view is added again");
        frame(1.1 + INKS_RETRY_SECS);
        assert!(RUNS.get() > runs, "the view runs");
        assert_eq!(TRIES.get(), tries + 1, "and its picture is made again");
    }
}
