//! Home shows the previews already embedded in recent native documents and templates. A worker reads each preview
//! with the file's stamp, and the file icon stays until the picture is ready.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, TryLockError};
use std::time::{Duration, Instant};

use craft::host::queue::{Cancel, JobQueue, Priority, QueueOptions};
use craft::host::{Jobs, Wake, default_jobs};
use craft::platform::watch::FileStamp;
use craft::ui::primitives::textures::{Revision, ThumbRender, ThumbRequest, ThumbSource, ThumbnailOptions, Thumbnails};
use craft::ui::shell::{RecentFile, ThumbKey};
use vectorcraft_engine::file_access::{ScopeHandle, check_read, check_read_opened};
use vectorcraft_plugins::registry::opened_path;
use vectorcraft_quicklook::{QuickLookError, open_regular, thumbnail_from_opened};

/// The same on-disk limit as the file manager's thumbnail command.
const MAX_FILE: u64 = 256 << 20;
/// Check for replacements while Home is visible without probing on every paint.
const REFRESH: Duration = Duration::from_secs(2);
/// Space out retries when a lane cannot start or another probe is reading a preview.
const PROBE_RETRY: Duration = Duration::from_millis(250);

/// A preview scaled to fit `side` pixels. `image` is `None` when no pixel is visible at that size, as faint artwork may
/// be in a small picture only.
struct Preview {
    side: u32,
    image: Option<egui::ColorImage>,
}

/// One version of a recent file and the preview read from it. The default is a file that is missing or can't be read.
#[derive(Default)]
struct Version {
    stamp: Option<FileStamp>,
    preview: Option<Preview>,
}

impl Version {
    fn revision(&self) -> Revision {
        Revision::of(&(self.stamp, self.side()))
    }

    fn side(&self) -> Option<u32> {
        self.preview.as_ref().map(|preview| preview.side)
    }
}

/// The result of checking a recent file for a preview.
enum Found {
    /// Keep the version shown until the next regular check.
    Keep,
    /// Keep the version shown and retry soon because another probe is reading a preview.
    Busy,
    /// Replace the version shown with the result of this check.
    New(Version),
}

#[derive(Default)]
struct Entry {
    shown: Version,
    /// The side the newest probe was asked to fit.
    side: u32,
    /// None while a probe is queued or running.
    next_check: Option<Instant>,
    /// Wait until `next_check` even if Home asks for a different size.
    waiting_for_turn: bool,
}

/// Home's recent-file preview cache and background probes for one egui context.
pub(crate) struct RecentPreviews {
    /// The context that owns the cache and receives repaint requests from the probes.
    pub(super) ctx: Arc<egui::Context>,
    /// Cached thumbnails for this context's recent files.
    pub(super) thumbnails: Thumbnails<ThumbKey>,
    probes: JobQueue<PathBuf, Found>,
    probes_pending: Cell<bool>,
    /// Held by the one probe that may read a preview. The other lane still reads stamps.
    turn: Arc<Mutex<()>>,
    probe_retry_at: Cell<Option<Instant>>,
    entries: RefCell<HashMap<PathBuf, Entry>>,
}

impl RecentPreviews {
    /// Create a preview cache for `ctx` and use the default background jobs to read files.
    pub(super) fn new(ctx: &egui::Context) -> Self {
        Self::with_jobs(ctx, default_jobs())
    }

    fn with_jobs(ctx: &egui::Context, jobs: Arc<dyn Jobs>) -> Self {
        let thumbnails = Thumbnails::in_context(ctx, "vectorcraft.home.recent-previews", ThumbnailOptions::new());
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
            QueueOptions { lanes: 2, name: "recent-previews", ..QueueOptions::default() },
        );
        Self {
            ctx,
            thumbnails,
            probes,
            probes_pending: Cell::new(false),
            turn: Arc::default(),
            probe_retry_at: Cell::new(None),
            entries: RefCell::default(),
        }
    }

    /// Drop waiting probes and cancel running ones while Home is hidden. Keep ready previews and make dropped probes due again.
    pub(in crate::canvas) fn pause(&mut self) {
        if !self.probes_pending.get() || craft::ui::runtime::measure::active(&self.ctx) {
            return;
        }
        self.probes_pending.set(false);
        self.probe_retry_at.set(None);
        let entries = self.entries.get_mut();
        for path in self.probes.reprioritize(|_, _| None) {
            if let Some(entry) = entries.get_mut(&path) {
                entry.next_check.get_or_insert_with(Instant::now);
            }
        }
    }

    /// Take finished background probes and update the cache for `recent` without reading files on the calling thread.
    /// A picture of a file the request being served may not read is dropped, so its icon is drawn.
    pub(super) fn refresh(&mut self, recent: &[RecentFile]) {
        self.collect(recent, Instant::now());
    }

    fn collect(&mut self, recent: &[RecentFile], now: Instant) {
        if craft::ui::runtime::measure::active(&self.ctx) {
            return;
        }
        let wanted: HashSet<_> = recent.iter().map(|file| file.path.as_path()).filter(|path| holds_preview(path) && may_read(path)).collect();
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
                entry.waiting_for_turn = matches!(&finished.result, Found::Busy);
                entry.next_check = Some(now + if entry.waiting_for_turn { PROBE_RETRY } else { REFRESH });
                if let Found::New(version) = finished.result {
                    if version.revision() != entry.shown.revision() {
                        changed.insert(finished.key);
                    }
                    entry.shown = version;
                }
            }
        }
        if !changed.is_empty() {
            // Another read has ended, so the files that waited for it are due now.
            for entry in entries.values_mut().filter(|entry| entry.waiting_for_turn && entry.next_check.is_some()) {
                entry.next_check = Some(now);
            }
        }
        if removed || !changed.is_empty() {
            self.thumbnails
                .retain(&self.ctx, |key| matches!(key, ThumbKey::Recent(path) if wanted.contains(path.as_path()) && !changed.contains(path)));
        }
        self.retry_waiting_probes(now);
    }

    fn retry_waiting_probes(&self, now: Instant) {
        let counts = self.probes.counts();
        self.probes_pending.set(counts.queued != 0 || counts.running != 0);
        // A cancelled probe may finish without waking Home, even with work still waiting.
        if counts.queued == 0 {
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

    /// The version of `key`'s picture that is ready, after asking for a probe when one is due.
    /// Check every [`REFRESH`] or when the size changes, and wait [`PROBE_RETRY`] after a busy probe.
    /// `stamp_of` reads the file's stamp on the worker.
    fn revision_with(&self, key: &ThumbKey, side: u32, now: Instant, stamp_of: impl FnOnce(&Path) -> Option<FileStamp> + Send + 'static) -> Revision {
        let ThumbKey::Recent(path) = key else { return Revision::default() };
        if !holds_preview(path) {
            return Revision::default();
        }
        let mut entries = self.entries.borrow_mut();
        if craft::ui::runtime::measure::active(&self.ctx) {
            return entries.get(path).map_or_else(|| Version::default().revision(), |entry| entry.shown.revision());
        }
        let entry = entries.entry(path.clone()).or_insert_with(|| Entry { next_check: Some(now), ..Entry::default() });
        if let Some(next) = entry.next_check {
            let resized = !entry.waiting_for_turn && entry.shown.preview.is_some() && entry.side != side;
            if now >= next || resized {
                entry.next_check = None;
                entry.side = side;
                let (path, stamp, shown_side) = (path.clone(), entry.shown.stamp, entry.shown.side());
                let (scope, turn) = (ScopeHandle::capture(), Arc::clone(&self.turn));
                self.probes_pending.set(true);
                self.probes.submit(path.clone(), Priority::VISIBLE, move |cancel| {
                    scope.run(|| {
                        let current = |found: FileStamp| Some(found) == stamp && shown_side.is_none_or(|shown| shown == side);
                        read_version(&path, side, &turn, cancel, current, stamp_of)
                    })
                });
                if self.probe_retry_at.get().is_none() {
                    self.retry_waiting_probes(now);
                }
            } else {
                self.ctx.request_repaint_after(next.duration_since(now));
            }
        }
        entry.shown.revision()
    }
}

fn open_checked(path: &Path) -> Result<File, QuickLookError> {
    let file = open_regular(path)?;
    let real = opened_path(&file, path).ok();
    check_read_opened(real.as_deref()).map_err(QuickLookError::Read)?;
    Ok(file)
}

/// Read a preview fitted to `side`. Keep the version shown if it is `current`, the probe is canceled,
/// or the file changes during the read. Retry soon if another probe is reading a preview.
/// `turn` is held while the preview is read, since a document's JSON can take up to 256 MiB in memory.
fn read_version(
    path: &Path,
    side: u32,
    turn: &Mutex<()>,
    cancel: &Cancel,
    current: impl FnOnce(FileStamp) -> bool,
    stamp_of: impl FnOnce(&Path) -> Option<FileStamp>,
) -> Found {
    if !may_read(path) {
        return Found::New(Version::default());
    }
    let Some(stamp) = stamp_of(path) else { return Found::New(Version::default()) };
    if current(stamp) {
        return Found::Keep;
    }
    let read = {
        let _one = match turn.try_lock() {
            Ok(guard) => guard,
            Err(TryLockError::Poisoned(err)) => err.into_inner(),
            Err(TryLockError::WouldBlock) => return Found::Busy,
        };
        if cancel.is_cancelled() {
            return Found::Keep;
        }
        open_checked(path).and_then(|file| thumbnail_from_opened(file, MAX_FILE, f64::from(side), f64::from(side), || cancel.is_cancelled()))
    };
    if cancel.is_cancelled() {
        return Found::Keep;
    }
    if !may_read(path) {
        return Found::New(Version::default());
    }
    if FileStamp::at(path) != Some(stamp) {
        return Found::Keep;
    }
    // Without a stamp, the next probe tries again to read a file that could not be opened or read.
    if matches!(read, Err(QuickLookError::Read(_))) {
        return Found::New(Version::default());
    }
    let preview = read.ok().map(|picture| {
        let visible = picture.rgba.as_chunks::<4>().0.iter().any(|pixel| pixel[3] != 0);
        let size = [picture.width as usize, picture.height as usize];
        Preview { side, image: visible.then(|| egui::ColorImage::from_rgba_unmultiplied(size, &picture.rgba)) }
    });
    Found::New(Version { stamp: Some(stamp), preview })
}

fn holds_preview(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()).is_some_and(vectorcraft_format::is_native_or_template_ext)
}

/// Whether the request being served, or the user when none is, may read `path`. Only a check under read roots looks
/// the path up.
fn may_read(path: &Path) -> bool {
    check_read(&path.to_string_lossy()).is_ok()
}

impl ThumbSource<ThumbKey> for RecentPreviews {
    /// A file the request being served may not read is not probed: it has the revision of a file without a preview.
    fn revision(&self, key: &ThumbKey, request: &ThumbRequest) -> Revision {
        if matches!(key, ThumbKey::Recent(path) if !may_read(path)) {
            return Revision::default();
        }
        self.revision_with(key, request.side, Instant::now(), FileStamp::at)
    }

    /// The preview that is ready, for a moment at the size of the other view after a switch, or `Blank` for the icon.
    fn render(&self, key: &ThumbKey, _: &ThumbRequest) -> ThumbRender {
        let ThumbKey::Recent(path) = key else { return ThumbRender::Blank };
        let entries = self.entries.borrow();
        let image = entries.get(path).and_then(|entry| entry.shown.preview.as_ref()?.image.clone());
        image.map_or(ThumbRender::Blank, ThumbRender::Ready)
    }
}

#[cfg(test)]
mod tests;
