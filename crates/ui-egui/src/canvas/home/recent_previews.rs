//! Home shows the previews already embedded in recent native files.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use craft::host::queue::{JobQueue, Priority, QueueOptions};
use craft::host::{Jobs, Wake, default_jobs};
use craft::platform::watch::FileStamp;
use craft::ui::primitives::textures::{LoadedPicture, Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::shell::{RecentFile, ThumbKey};
use vectorcraft_engine::file_access::ScopeHandle;

/// The same on-disk limit as the file manager's thumbnail command.
const MAX_FILE: u64 = 256 << 20;
/// Check for replacements while Home is visible without probing on every paint.
const REFRESH: Duration = Duration::from_secs(2);
/// A refused lane start has no result to wake Home. Space out attempts to restart it.
const PROBE_RETRY: Duration = Duration::from_millis(250);

struct Entry {
    stamp: Option<FileStamp>,
    /// None while a probe is queued or running.
    next_check: Option<Instant>,
}

pub(crate) struct RecentPreviews {
    pub(super) ctx: Arc<egui::Context>,
    pub(super) thumbnails: Thumbnails<ThumbKey>,
    probes: JobQueue<PathBuf, Option<FileStamp>>,
    probe_retry_at: Cell<Option<Instant>>,
    entries: RefCell<HashMap<PathBuf, Entry>>,
}

impl RecentPreviews {
    pub(super) fn new(ctx: &egui::Context) -> Self {
        Self::with_jobs(ctx, default_jobs())
    }

    fn with_jobs(ctx: &egui::Context, jobs: Arc<dyn Jobs>) -> Self {
        let thumbnails = Thumbnails::in_context(ctx, "vectorcraft.home.recent-previews", ThumbnailOptions::new().lanes(1));
        let ctx = Arc::new(ctx.clone());
        let repaint = Arc::downgrade(&ctx);
        let viewport = ctx.viewport_id();
        let probes = JobQueue::new(
            jobs,
            Wake::new(move || {
                if let Some(ctx) = repaint.upgrade() {
                    ctx.request_repaint_of(viewport);
                }
            }),
            QueueOptions { lanes: 2, name: "recent-preview-stamps", ..QueueOptions::default() },
        );
        Self { ctx, thumbnails, probes, probe_retry_at: Cell::new(None), entries: RefCell::default() }
    }

    pub(super) fn refresh(&mut self, recent: &[RecentFile]) {
        self.collect(recent, Instant::now());
    }

    fn collect(&mut self, recent: &[RecentFile], now: Instant) {
        if craft::ui::runtime::measure::active(&self.ctx) {
            return;
        }
        let wanted: HashSet<_> = recent.iter().map(|file| file.path.as_path()).filter(|path| is_native(path)).collect();
        let entries = self.entries.get_mut();
        let previous_count = entries.len();
        entries.retain(|path, _| wanted.contains(path.as_path()));
        let removed = entries.len() != previous_count;
        if removed {
            self.probes.reprioritize(|path, priority| wanted.contains(path.as_path()).then_some(priority));
        }

        let mut changed = HashSet::new();
        while let Some(finished) = self.probes.try_recv() {
            if let Some(entry) = entries.get_mut(&finished.key) {
                entry.next_check = Some(now + REFRESH);
                if entry.stamp != finished.result {
                    entry.stamp = finished.result;
                    changed.insert(finished.key);
                }
            }
        }
        if removed || !changed.is_empty() {
            // The store would otherwise show the old picture while its replacement loads.
            self.thumbnails
                .retain(&self.ctx, |key| matches!(key, ThumbKey::Recent(path) if wanted.contains(path.as_path()) && !changed.contains(path)));
        }
        self.retry_waiting_probes(now);
    }

    fn retry_waiting_probes(&self, now: Instant) {
        // A cancelled probe may finish without waking Home, even with work still waiting.
        if self.probes.counts().queued == 0 {
            self.probe_retry_at.set(None);
            return;
        }
        let mut retry_at = self.probe_retry_at.get().unwrap_or(now + PROBE_RETRY);
        if now >= retry_at {
            // Resume the existing queue entry. A lane that already started or was accepted makes this a no-op.
            self.probes.resume();
            retry_at = now + PROBE_RETRY;
        }
        self.probe_retry_at.set(Some(retry_at));
        self.ctx.request_repaint_after(retry_at.duration_since(now));
    }

    fn revision_with(&self, key: &ThumbKey, now: Instant, probe: impl FnOnce(&Path) -> Option<FileStamp> + Send + 'static) -> Revision {
        let ThumbKey::Recent(path) = key else { return Revision::default() };
        if !is_native(path) {
            return Revision::default();
        }
        let mut entries = self.entries.borrow_mut();
        if craft::ui::runtime::measure::active(&self.ctx) {
            return Revision::of(&entries.get(path).and_then(|entry| entry.stamp));
        }
        let entry = entries.entry(path.clone()).or_insert(Entry { stamp: None, next_check: Some(now) });
        if let Some(next) = entry.next_check {
            if now >= next {
                entry.next_check = None;
                let path = path.clone();
                let scope = ScopeHandle::capture();
                self.probes.submit(path.clone(), Priority::VISIBLE, move |_| {
                    scope.run(|| {
                        vectorcraft_engine::file_access::check_read(&path.to_string_lossy()).ok()?;
                        probe(&path)
                    })
                });
                if self.probe_retry_at.get().is_none() {
                    self.retry_waiting_probes(now);
                }
            } else {
                self.ctx.request_repaint_after(next.duration_since(now));
            }
        }
        Revision::of(&entry.stamp)
    }
}

fn is_native(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(vectorcraft_format::is_native_ext)
}

impl ThumbSource<ThumbKey> for RecentPreviews {
    fn revision(&self, key: &ThumbKey, _: &ThumbRequest) -> Revision {
        self.revision_with(key, Instant::now(), FileStamp::at)
    }

    fn render(&self, key: &ThumbKey, request: &ThumbRequest) -> ThumbRender {
        let ThumbKey::Recent(path) = key else { return ThumbRender::Blank };
        let Some(stamp) = self.entries.borrow().get(path).and_then(|entry| entry.stamp) else { return ThumbRender::Blank };
        let path = path.clone();
        let side = f64::from(request.side);
        let scope = ScopeHandle::capture();
        ThumbRender::Later(Box::new(move |cancel| {
            if cancel.is_cancelled() {
                return Ok(LoadedPicture::Blank);
            }
            scope.run(|| {
                let allowed = || vectorcraft_engine::file_access::check_read(&path.to_string_lossy()).is_ok();
                if !allowed() || FileStamp::at(&path) != Some(stamp) {
                    return Ok(LoadedPicture::Blank);
                }
                let picture =
                    vectorcraft_quicklook::read_file(&path, MAX_FILE).and_then(|bytes| vectorcraft_quicklook::thumbnail(&bytes, side, side));
                let Ok(picture) = picture else { return Ok(LoadedPicture::Blank) };
                if cancel.is_cancelled()
                    || !allowed()
                    || FileStamp::at(&path) != Some(stamp)
                    || !picture.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0)
                {
                    return Ok(LoadedPicture::Blank);
                }
                Ok(LoadedPicture::Image(egui::ColorImage::from_rgba_unmultiplied([picture.width as usize, picture.height as usize], &picture.rgba)))
            })
        }))
    }
}

#[cfg(test)]
mod tests;
