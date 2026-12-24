//! Thumbnails and other small pictures of art that leave out a CMYK image, for want of memory for
//! its inks, are made again while they are shown, as the canvas's frame is
//! ([`crate::CanvasCache::no_inks`]): the framework keeps a picture until its revision changes, and
//! memory coming back changes no document.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use craft::ui::primitives::textures::{Revision, ThumbRender, ThumbRequest, ThumbSource};
use craft::ui::runtime::frame;
use vectorcraft_render::{DecodeFailures, decode_failures};

use crate::canvas::INKS_RETRY_SECS;

/// The most pictures remembered. Past it all are forgotten, and those shown are made again.
const MAX_REMEMBERED: usize = 1024;

/// What is known of a picture that was made without an image.
#[derive(Default)]
struct Picture {
    /// How many times it was made again: part of its revision.
    tries: u64,
    /// When it was last made without the image (seconds, [`frame::clock`]; set when it is next
    /// asked for, if it was made off the UI thread). `None` once it is being made again.
    lacking: Option<Option<f64>>,
}

/// The pictures made without an image, by [`InkRetry::id`].
static PICTURES: Mutex<Option<HashMap<u64, Picture>>> = Mutex::new(None);

fn lock() -> MutexGuard<'static, Option<HashMap<u64, Picture>>> {
    // Entries are only added, changed and removed whole.
    PICTURES.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Note that picture `id` was made, at time `now` when that is known, without an image for want of
/// memory for its inks when it `lacks` one.
fn note(id: u64, lacks: bool, now: Option<f64>) {
    let mut pictures = lock();
    let pictures = pictures.get_or_insert_with(HashMap::new);
    if !lacks {
        if let Some(picture) = pictures.get_mut(&id) {
            picture.lacking = None;
        }
        return;
    }
    if pictures.len() >= MAX_REMEMBERED && !pictures.contains_key(&id) {
        pictures.clear();
    }
    pictures.entry(id).or_default().lacking = Some(now);
}

/// How many times picture `id` was made again, counting one more [`INKS_RETRY_SECS`] after it was
/// made without an image, and how many seconds are left until then.
fn tries(id: u64, now: f64) -> (u64, Option<f64>) {
    let mut pictures = lock();
    let Some(picture) = pictures.as_mut().and_then(|pictures| pictures.get_mut(&id)) else { return (0, None) };
    let Some(since) = &mut picture.lacking else { return (picture.tries, None) };
    let left = INKS_RETRY_SECS - (now - *since.get_or_insert(now));
    if left > 0.0 {
        return (picture.tries, Some(left));
    }
    picture.lacking = None;
    picture.tries += 1;
    (picture.tries, None)
}

/// The pictures of `source`, those without a CMYK image, for want of memory for its inks, made
/// again every [`INKS_RETRY_SECS`] while they are shown.
pub(crate) struct InkRetry<'a, K> {
    ctx: egui::Context,
    source: &'a dyn ThumbSource<K>,
}

impl<'a, K: Hash + 'static> InkRetry<'a, K> {
    /// The pictures of `source`, shown in `ctx`.
    pub(crate) fn new(ctx: &egui::Context, source: &'a dyn ThumbSource<K>) -> Self {
        Self { ctx: ctx.clone(), source }
    }

    /// Names the picture of `key` at the source's `revision` and the request's side.
    fn id(key: &K, revision: Revision, request: &ThumbRequest) -> u64 {
        Revision::of(&(std::any::TypeId::of::<K>(), key, revision, request.side)).get()
    }

    /// The picture's revision at time `now`.
    pub(crate) fn revision_at(&self, key: &K, request: &ThumbRequest, now: f64) -> Revision {
        let revision = self.source.revision(key, request);
        let (tries, left) = tries(Self::id(key, revision, request), now);
        if let Some(left) = left {
            self.ctx.request_repaint_after(Duration::from_secs_f64(left));
        }
        if tries == 0 { revision } else { Revision::of(&(revision, tries)) }
    }
}

impl<K: Hash + 'static> ThumbSource<K> for InkRetry<'_, K> {
    fn revision_guard(&self, key: &K, request: &ThumbRequest) -> Option<std::sync::Arc<dyn std::any::Any + Send + Sync>> {
        self.source.revision_guard(key, request)
    }

    fn revision(&self, key: &K, request: &ThumbRequest) -> Revision {
        self.revision_at(key, request, frame::clock(&self.ctx))
    }

    fn render(&self, key: &K, request: &ThumbRequest) -> ThumbRender {
        let id = Self::id(key, self.source.revision(key, request), request);
        let failed = decode_failures();
        match self.source.render(key, request) {
            // The counts are those of the thread that renders.
            ThumbRender::Later(job) => ThumbRender::Later(Box::new(move |cancel| {
                let failed = decode_failures();
                let picture = job(cancel);
                note(id, DecodeFailures::since(failed).no_memory_for_inks(), None);
                picture
            })),
            made => {
                let lacks = DecodeFailures::since(failed).no_memory_for_inks();
                note(id, lacks, Some(frame::clock(&self.ctx)));
                if lacks {
                    self.ctx.request_repaint_after(Duration::from_secs_f64(INKS_RETRY_SECS));
                }
                made
            }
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
        let id = Revision::of(&"a_picture_is_made_again_until_it_has_the_image").get();
        note(id, false, Some(1.0));
        assert_eq!(tries(id, 1.0), (0, None), "it lacks nothing");
        // Made off the UI thread: the wait starts when it is asked for.
        note(id, true, None);
        assert_eq!(tries(id, 5.0), (0, Some(INKS_RETRY_SECS)));
        assert_eq!(tries(id, 5.0 + INKS_RETRY_SECS / 2.0), (0, Some(INKS_RETRY_SECS / 2.0)));
        assert_eq!(tries(id, 5.0 + INKS_RETRY_SECS), (1, None), "made again");
        assert_eq!(tries(id, 50.0), (1, None), "once");
        // Made on the UI thread, still without the image.
        note(id, true, Some(50.0));
        assert_eq!(tries(id, 50.0 + INKS_RETRY_SECS), (2, None));
        note(id, false, Some(53.0));
        assert_eq!(tries(id, 500.0), (2, None), "the picture with the image stays");
    }
}
