//! Decoded images, shared by every [`Renderer`](crate::Renderer) in the process.
//!
//! The canvas, the render worker, thumbnails and panels each keep a renderer; were the decoded
//! pixels cached per renderer, a 24-megapixel photo would take 96 MB in each. Here they are kept
//! once, keyed by the image's content (not the document's key for it, which another document may
//! use for other pixels) and by what was made of them: greyscale (outline mode), recoloured by a
//! colour adjustment, separated into ink planes, shown through Separations Preview's plates, or
//! shrunk ([`RenderOptions::image_mips`](crate::RenderOptions::image_mips)).
//!
//! The store holds at most [`ImageStore::budget`] bytes, dropping the least recently used entries
//! beyond that, except ones still held elsewhere (a render context drawing them): dropping those
//! would free nothing and decode them again on the next request. [`forget_closed_images`] drops the
//! images of closed documents within the budget too.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, Weak};

use craft_image_codecs::PngRestarts;
use vectorcraft_doc::ImageBlob;
use vectorcraft_doc::cmyk::Inks;
use vello_cpu::Pixmap;
use vello_cpu::color::PremulRgba8;

use crate::ink::Ink;

/// Default budget of the shared image store, in bytes, where the installed memory can't be read.
/// Elsewhere the default is a quarter of the installed memory, and on the web it is 256 MiB.
/// [`set_image_cache_budget`] changes it.
pub const IMAGE_CACHE_MAX: usize = 1 << 30;

/// The default budget on the web (a tab's memory is tight).
#[cfg(target_arch = "wasm32")]
fn default_budget() -> usize {
    256 << 20
}

#[cfg(not(target_arch = "wasm32"))]
fn default_budget() -> usize {
    budget_for_reading(physical_memory())
}

/// The default budget for a reading of the installed memory: [`IMAGE_CACHE_MAX`] when `memory` is
/// `None` or 0, otherwise [`budget_for`] it.
#[cfg(not(target_arch = "wasm32"))]
fn budget_for_reading(memory: Option<u64>) -> usize {
    memory.filter(|&m| m > 0).map_or(IMAGE_CACHE_MAX, budget_for)
}

/// The default budget on a machine with `memory` bytes installed: a quarter of it, and at most a
/// quarter of the address space (on 32-bit builds).
#[cfg(not(target_arch = "wasm32"))]
fn budget_for(memory: u64) -> usize {
    usize::try_from(memory / 4).unwrap_or(usize::MAX).min(usize::MAX / 4)
}

/// Installed memory in bytes, `None` where it isn't known (the web, other systems). Other crates
/// size their own budgets from it.
pub fn installed_memory() -> Option<u64> {
    #[cfg(target_arch = "wasm32")]
    return None;
    #[cfg(not(target_arch = "wasm32"))]
    physical_memory()
}

/// Lets one image take more memory on a computer with more of it ([`vectorcraft_doc::follow_memory`]
/// with [`installed_memory`]), and lets a file of any size be read while there is free memory for it
/// ([`vectorcraft_doc::source::follow_free_memory`]). The desktop app and the command line tool call it as
/// they start.
pub fn follow_installed_memory() {
    vectorcraft_doc::follow_memory(installed_memory);
    vectorcraft_doc::source::follow_free_memory(crate::free_memory::free_memory);
}

/// Installed memory in bytes (`MemTotal` in `/proc/meminfo`), or the memory limit of the process's
/// cgroups where that is lower.
#[cfg(target_os = "linux")]
pub fn physical_memory() -> Option<u64> {
    let info = std::fs::read_to_string("/proc/meminfo").ok()?;
    let line = info.lines().find(|l| l.starts_with("MemTotal:"))?;
    let kib: u64 = line.split_whitespace().nth(1)?.parse().ok()?;
    let total = kib.checked_mul(1024)?;
    let cgroups = std::fs::read_to_string("/proc/self/cgroup").unwrap_or_default();
    let mounts = std::fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
    Some(cgroup_limit(&cgroups, &mounts, |path| std::fs::read_to_string(path).ok()).map_or(total, |limit| limit.min(total)))
}

/// The lowest memory limit of the cgroups listed in `/proc/self/cgroup` (`cgroups`) and of their
/// ancestors within the mounted cgroup hierarchy: `memory.max` under cgroup v2 and
/// `memory.limit_in_bytes` under cgroup v1. Each cgroup is looked up under the mount in
/// `/proc/self/mountinfo` (`mounts`) whose root holds it, or under `/sys/fs/cgroup` (v2) or
/// `/sys/fs/cgroup/memory` (v1) when `mounts` lists no mount of its hierarchy; a cgroup that no
/// listed mount holds sets no limit. A mount whose root lies above the cgroup namespace's root
/// (`/..`) gives the limit of its mount point alone. `read` reads a file; a file that can't be read, or that holds
/// `max`, sets no limit.
#[cfg(any(target_os = "linux", test))]
pub(crate) fn cgroup_limit(cgroups: &str, mounts: &str, read: impl Fn(&str) -> Option<String>) -> Option<u64> {
    let mut lowest: Option<u64> = None;
    for line in cgroups.lines() {
        let mut fields = line.splitn(3, ':');
        let (Some(_), Some(controllers), Some(path)) = (fields.next(), fields.next(), fields.next()) else {
            continue;
        };
        let v2 = controllers.is_empty();
        if !v2 && !controllers.split(',').any(|c| c == "memory") {
            continue;
        }
        let file = if v2 { "memory.max" } else { "memory.limit_in_bytes" };
        let mounted = cgroup_mounts(mounts, v2);
        // Every mount that holds the cgroup shows the same hierarchy; each may show more ancestors.
        let holding: Vec<(String, String)> = if mounted.is_empty() {
            vec![(path.to_owned(), (if v2 { "/sys/fs/cgroup" } else { "/sys/fs/cgroup/memory" }).to_owned())]
        } else {
            mounted
                .into_iter()
                .filter_map(|(root, point)| {
                    let root = root.trim_end_matches('/');
                    // A root of `..` steps is an ancestor of the cgroup namespace's root, so of every
                    // cgroup listed: only the mount point's own limit can be read.
                    if !root.is_empty() && root.split('/').skip(1).all(|step| step == "..") {
                        return Some((String::new(), point));
                    }
                    let rest = path.strip_prefix(root).filter(|rest| rest.is_empty() || rest.starts_with('/'))?;
                    Some((rest.to_owned(), point))
                })
                .collect()
        };
        for (relative, mount_point) in &holding {
            let root = mount_point.trim_end_matches('/');
            let mut dir = relative.trim_end_matches('/');
            loop {
                if let Some(limit) = read(&format!("{root}{dir}/{file}")).and_then(|s| s.trim().parse::<u64>().ok()) {
                    lowest = Some(lowest.map_or(limit, |l| l.min(limit)));
                }
                match dir.rsplit_once('/') {
                    Some((parent, _)) => dir = parent,
                    None => break,
                }
            }
        }
    }
    lowest
}

/// The root and the mount point of each cgroup v2 mount (`v2`) or cgroup v1 mount with the
/// `memory` controller in `/proc/self/mountinfo` (`mounts`), with their octal escapes decoded.
#[cfg(any(target_os = "linux", test))]
fn cgroup_mounts(mounts: &str, v2: bool) -> Vec<(String, String)> {
    mounts
        .lines()
        .filter_map(|line| {
            let (before, after) = line.split_once(" - ")?;
            let mut fields = before.split_whitespace().skip(3);
            let (root, point) = (fields.next()?, fields.next()?);
            let mut after = after.split_whitespace();
            let (fs, _, options) = (after.next()?, after.next()?, after.next().unwrap_or(""));
            let found = if v2 { fs == "cgroup2" } else { fs == "cgroup" && options.split(',').any(|o| o == "memory") };
            found.then(|| (mountinfo_unescape(root), mountinfo_unescape(point)))
        })
        .collect()
}

/// A path field of `/proc/self/mountinfo` with its octal escapes (`\040` for a space) decoded.
#[cfg(any(target_os = "linux", test))]
fn mountinfo_unescape(field: &str) -> String {
    let mut bytes = Vec::with_capacity(field.len());
    let mut rest = field.as_bytes();
    while let Some((&b, tail)) = rest.split_first() {
        let code = match tail {
            [a @ b'0'..=b'3', c @ b'0'..=b'7', d @ b'0'..=b'7', ..] if b == b'\\' => Some(((a - b'0') << 6) | ((c - b'0') << 3) | (d - b'0')),
            _ => None,
        };
        match code {
            Some(code) => {
                bytes.push(code);
                rest = tail.get(3..).unwrap_or_default();
            }
            None => {
                bytes.push(b);
                rest = tail;
            }
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}

/// Installed memory in bytes (`GlobalMemoryStatusEx`).
#[cfg(windows)]
pub fn physical_memory() -> Option<u64> {
    winsafe::GlobalMemoryStatusEx().ok().map(|m| m.ullTotalPhys)
}

/// Installed memory in bytes, as `sysctl` prints it (`hw.memsize` on macOS, `hw.physmem` on
/// FreeBSD).
#[cfg(any(target_os = "macos", target_os = "freebsd"))]
pub fn physical_memory() -> Option<u64> {
    let (sysctl, name) = if cfg!(target_os = "macos") { ("/usr/sbin/sysctl", "hw.memsize") } else { ("/sbin/sysctl", "hw.physmem") };
    let out = std::process::Command::new(sysctl).args(["-n", name]).output().ok().filter(|o| o.status.success())?;
    sysctl_bytes(&out.stdout)
}

/// The byte count `sysctl -n` prints for a memory size.
#[cfg(any(target_os = "macos", target_os = "freebsd", test))]
fn sysctl_bytes(out: &[u8]) -> Option<u64> {
    std::str::from_utf8(out).ok()?.trim().parse().ok()
}

/// Installed memory in bytes: not read on other targets, the web among them.
#[cfg(not(any(target_os = "linux", windows, target_os = "macos", target_os = "freebsd")))]
pub fn physical_memory() -> Option<u64> {
    None
}

/// What an image entry holds: an image's pixels as decoded or made from them.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct ImageKey {
    /// The encoded image's content ([`ImageBlob::content_key`] and length).
    pub content: Arc<str>,
    /// Recolored by the chain of color adjustments with this hash (see `Renderer::adjusted_image`).
    pub adjust: Option<u64>,
    /// Greyscale (outline mode).
    pub grey: bool,
    /// Colorized with this tint, including its source conversion and visible plates when opaque
    /// ([`colorized`]).
    pub tint: Option<Tint>,
    /// The ink plane painted ([`Ink::Display`]: the colours themselves).
    pub ink: Ink,
    /// Generations of the colour tables the pixels were made with (0 = none): a CMYK image's
    /// display table, and the separation table of ink planes (see `ink`).
    pub luts: (u64, u64),
    /// Embedded conversion kept alive while any derived pixels are cached.
    pub source: Option<Arc<crate::ink::SourceProfile>>,
    /// Generation of the Separations Preview table the pixels show the visible plates through
    /// (`proof::PlateLut`; 0 = none).
    pub plates: u64,
    /// Halved this many times ([`half`]).
    pub mip: u8,
    /// A [`TILE`]-pixel square of the pixels (column, row), when only part of them is made.
    pub tile: Option<(u16, u16)>,
    /// Drawn under the images of this hash on its pixel grid ([`stacked`]; 0 = none).
    pub stack: u64,
    /// `mip` and `tile` count the pixels of the file, of an image whose other entries hold it at reduced
    /// size ([`crate::paint::decode_tiles`]).
    pub own_grid: bool,
    /// The inks of a CMYK image rather than pixels ([`crate::ink::raw_key`]).
    pub raw_inks: bool,
}

impl ImageKey {
    /// A hash that names the key without keeping what it refers to alive.
    /// An embedded conversion is identified by its CMS and profile, regardless of generation.
    pub(crate) fn id(&self) -> u64 {
        use std::hash::{DefaultHasher, Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        if let Some(source) = &self.source {
            let key = Self { luts: (0, self.luts.1), source: None, ..self.clone() };
            key.hash(&mut hasher);
            source.registry_key().hash(&mut hasher);
        } else {
            self.hash(&mut hasher);
        }
        hasher.finish()
    }
}

/// A blob's content key and whether it holds CMYK inks, worked out once per blob allocation, and
/// the size of its pixels once they have been decoded ([`remember_size`]).
#[derive(Clone)]
pub(crate) struct BlobId {
    pub content: Arc<str>,
    pub cmyk: bool,
    pub size: Option<(u16, u16)>,
}

struct Entry {
    pm: Arc<Pixmap>,
    /// [`ImageStore::tick`] of the last request.
    used: u64,
    /// [`ImageKey::id`] of its key.
    id: u64,
}

/// Decoded images within a byte budget (see the module docs).
pub(crate) struct ImageStore {
    entries: HashMap<ImageKey, Entry>,
    /// Bytes of pixels in `entries`.
    bytes: usize,
    budget: usize,
    /// Request counter: the least recently used entries go first.
    tick: u64,
    /// How many entries and undecodable notes have been added: it changes whenever the store
    /// holds pixels, or notes an image as undecodable, that it did not before.
    added: u64,
    /// [`BlobId`]s per blob byte buffer, by address (the `Weak` keeps it from being reused).
    ids: HashMap<usize, (Weak<Vec<u8>>, BlobId)>,
    /// The content keys of images whose pixels can't be decoded ([`Undecoded::Unreadable`]), so
    /// they aren't decoded again, each with whether [`newly_undecodable`] has counted it.
    ///
    /// [`Undecoded::Unreadable`]: crate::paint::Undecoded::Unreadable
    undecodable: HashMap<Arc<str>, bool>,
    /// How many notes have been added to `undecodable` ([`undecodable_images_noted`]).
    noted: u64,
    /// Whether the decoded pixels of a single colorized image, by their key, are black and white
    /// once colorized ([`bilevel`]): found by the renderer that decoded them, read by every
    /// renderer, the canvas's quick fill too, which only draws kept pixels.
    bilevel: HashMap<ImageKey, bool>,
    /// The windows of tiles read from files that frames hold ([`Self::note_window`]).
    windows: Vec<Weak<Pixmap>>,
    /// The places from which PNG files can be read without the rows above them, by the file's buffer, the
    /// one used last at the end ([`Self::restarts`]). They come on top of the budget and take at most a
    /// [`RESTARTS_SHARE`]th of it.
    restarts: Vec<(Weak<Vec<u8>>, PngRestarts)>,
}

/// The most bytes of places kept of one PNG file: about 80 of them in an RGB image 10,000 pixels wide.
pub(crate) const FILE_RESTARTS: usize = 8 << 20;

/// What part of the budget the places of all files take at most.
const RESTARTS_SHARE: usize = 16;

fn pixmap_bytes(pm: &Pixmap) -> usize {
    pm.width() as usize * pm.height() as usize * 4
}

impl ImageStore {
    pub(crate) fn new(budget: usize) -> Self {
        Self {
            entries: HashMap::new(),
            bytes: 0,
            budget,
            tick: 0,
            added: 0,
            ids: HashMap::new(),
            undecodable: HashMap::new(),
            noted: 0,
            bilevel: HashMap::new(),
            windows: Vec::new(),
            restarts: Vec::new(),
        }
    }

    /// The places known in the PNG `file` from which it can be read without the rows above them.
    pub(crate) fn restarts(&self, file: &Arc<Vec<u8>>) -> PngRestarts {
        self.restarts
            .iter()
            .find(|(of, _)| of.as_ptr() == Arc::as_ptr(file))
            .map_or_else(|| PngRestarts::new(FILE_RESTARTS), |(_, known)| known.clone())
    }

    /// [`Self::restarts`] for a read of `file`, which is now the file read last.
    pub(crate) fn use_restarts(&mut self, file: &Arc<Vec<u8>>) -> PngRestarts {
        if let Some(at) = self.restarts.iter().position(|(of, _)| of.as_ptr() == Arc::as_ptr(file)) {
            let known = self.restarts.remove(at);
            self.restarts.push(known);
        }
        self.restarts(file)
    }

    /// Keep the places `made` that a read of `file` knows, beside those that other reads have found, and
    /// drop the ones of the files read longest ago over the [`RESTARTS_SHARE`]. When the places of `file` would
    /// be over it alone, `made` isn't kept.
    pub(crate) fn keep_restarts(&mut self, file: &Arc<Vec<u8>>, made: PngRestarts) {
        let before = self.restarts(file);
        let mut known = before.clone();
        known.merge(made);
        if known.bytes() > self.budget / RESTARTS_SHARE {
            known = before;
        }
        self.restarts.retain(|(of, _)| of.as_ptr() != Arc::as_ptr(file));
        if known.bytes() > 0 {
            self.restarts.push((Arc::downgrade(file), known));
        }
        self.drop_restarts();
    }

    /// Drop the places of `file`, as another thread's reads can.
    #[cfg(test)]
    pub(crate) fn forget_restarts(&mut self, file: &Arc<Vec<u8>>) {
        self.restarts.retain(|(of, _)| of.as_ptr() != Arc::as_ptr(file));
    }

    /// Drop the places of files that are gone, and then those of the files read longest ago until the rest are within the [`RESTARTS_SHARE`].
    fn drop_restarts(&mut self) {
        self.restarts.retain(|(of, _)| of.strong_count() > 0);
        let mut left = self.budget / RESTARTS_SHARE;
        let kept =
            self.restarts.iter().rev().take_while(|(_, places)| left.checked_sub(places.bytes()).inspect(|rest| left = *rest).is_some()).count();
        self.restarts.drain(..self.restarts.len() - kept);
    }

    /// How many entries and undecodable notes have been added to the store.
    pub(crate) fn added(&self) -> u64 {
        self.added
    }

    /// Whether the image with content key `content` is known not to decode.
    pub(crate) fn is_undecodable(&self, content: &str) -> bool {
        self.undecodable.contains_key(content)
    }

    /// Note that the image with content key `content` can't be decoded. Past 1024 such images the
    /// notes are dropped and those images are tried again.
    pub(crate) fn set_undecodable(&mut self, content: Arc<str>) {
        if self.undecodable.len() >= 1024 {
            self.undecodable.clear();
        }
        if !self.undecodable.contains_key(&content) {
            self.added += 1;
            self.noted += 1;
            self.undecodable.insert(content, false);
        }
    }

    /// Whether the decoded pixels kept as `key` are black and white once colorized, when a
    /// renderer has found it ([`Self::keep_bilevel`]).
    pub(crate) fn kept_bilevel(&self, key: &ImageKey) -> Option<bool> {
        self.bilevel.get(key).copied()
    }

    /// Keep whether the decoded pixels `key` are black and white once colorized. Past 1024
    /// answers, those of images the store holds no pixels of go: a frame that only draws kept
    /// pixels can still read the others.
    pub(crate) fn keep_bilevel(&mut self, key: ImageKey, bilevel: bool) {
        if self.bilevel.len() >= 1024 {
            let Self { entries, bilevel, .. } = self;
            let held: std::collections::HashSet<&Arc<str>> = entries.keys().map(|k| &k.content).collect();
            bilevel.retain(|k, _| held.contains(&k.content));
        }
        self.bilevel.insert(key, bilevel);
    }

    /// The pixels of `key`, marked as just used.
    pub(crate) fn get(&mut self, key: &ImageKey) -> Option<Arc<Pixmap>> {
        self.tick += 1;
        let e = self.entries.get_mut(key)?;
        e.used = self.tick;
        note_taken(key, &e.pm);
        Some(e.pm.clone())
    }

    /// The pixels of `key` without marking them used: a shrunk copy is drawn instead, so the full
    /// image may be dropped first.
    pub(crate) fn peek(&self, key: &ImageKey) -> Option<Arc<Pixmap>> {
        self.entries.get(key).map(|e| {
            note_taken(key, &e.pm);
            e.pm.clone()
        })
    }

    /// Reports whether the store holds the pixels of `key` without marking them used.
    pub(crate) fn contains(&self, key: &ImageKey) -> bool {
        self.entries.contains_key(key)
    }

    /// Drop `key`'s pixels, as the budget drops the least recently used.
    #[cfg(test)]
    pub(crate) fn remove(&mut self, key: &ImageKey) {
        if let Some(e) = self.entries.remove(key) {
            self.bytes = self.bytes.saturating_sub(pixmap_bytes(&e.pm));
        }
    }

    /// Keep `pm` as `key` (or, when another renderer made it meanwhile, return theirs), then drop
    /// entries over budget.
    pub(crate) fn insert(&mut self, key: ImageKey, pm: Arc<Pixmap>) -> Arc<Pixmap> {
        self.tick += 1;
        let tick = self.tick;
        if let Some(e) = self.entries.get_mut(&key) {
            e.used = tick;
            note_taken(&key, &e.pm);
            return e.pm.clone();
        }
        note_taken(&key, &pm);
        self.bytes += pixmap_bytes(&pm);
        self.added += 1;
        let id = key.id();
        self.entries.insert(key, Entry { pm: pm.clone(), used: tick, id });
        self.evict();
        pm
    }

    /// Keep `pm` as `key` as [`ImageStore::insert`] does, holding no reference to it afterwards,
    /// then drop entries over budget → whether the store holds `key`'s pixels. Pixels larger than
    /// the budget are not kept.
    pub(crate) fn keep(&mut self, key: ImageKey, pm: Arc<Pixmap>) -> bool {
        if pixmap_bytes(&pm) > self.budget {
            return false;
        }
        drop(self.insert(key.clone(), pm));
        self.evict();
        self.entries.contains_key(&key)
    }

    /// Drop the least recently used entries no one else holds until within budget.
    fn evict(&mut self) {
        if self.bytes <= self.budget {
            return;
        }
        let mut free: Vec<(u64, ImageKey)> =
            self.entries.iter().filter(|(_, e)| Arc::strong_count(&e.pm) == 1).map(|(k, e)| (e.used, k.clone())).collect();
        free.sort_unstable_by_key(|(used, _)| *used);
        for (_, k) in free {
            if self.bytes <= self.budget {
                break;
            }
            if let Some(e) = self.entries.remove(&k) {
                self.bytes = self.bytes.saturating_sub(pixmap_bytes(&e.pm));
            }
        }
    }

    /// Drop the pixels of images whose files nothing holds any more besides `closed`, however much of the budget is
    /// free → whether some of them stay because a draw still holds them.
    fn forget_closed(&mut self, closed: &[Arc<Vec<u8>>]) -> bool {
        let closed: HashSet<*const Vec<u8>> = closed.iter().map(Arc::as_ptr).collect();
        self.ids.retain(|_, (file, _)| file.strong_count() > 0);
        let shown: HashSet<&str> = self.ids.values().filter(|(file, _)| !closed.contains(&file.as_ptr())).map(|(_, id)| &*id.content).collect();
        let (mut freed, mut held) = (0, false);
        self.entries.retain(|key, e| {
            if shown.contains(&*key.content) {
                return true;
            }
            if Arc::strong_count(&e.pm) > 1 {
                held = true;
                return true;
            }
            freed += pixmap_bytes(&e.pm);
            false
        });
        self.bytes = self.bytes.saturating_sub(freed);
        held
    }

    /// Bytes of the entries someone besides the store holds (images being painted) and of the windows
    /// of tiles that frames hold: eviction can't free them.
    pub(crate) fn pinned_bytes(&self) -> usize {
        #[cfg(test)]
        PINNED_SCANS.set(PINNED_SCANS.get() + 1);
        let entries: usize = self.entries.values().filter(|e| Arc::strong_count(&e.pm) > 1).map(|e| pixmap_bytes(&e.pm)).sum();
        entries + self.windows.iter().filter_map(Weak::upgrade).map(|pm| pixmap_bytes(&pm)).sum::<usize>()
    }

    /// Count `pm`, a window put together from the tiles of an image, among the [`Self::pinned_bytes`]
    /// while a frame holds it.
    pub(crate) fn note_window(&mut self, pm: &Arc<Pixmap>) {
        self.windows.retain(|held| held.strong_count() > 0);
        let window = Arc::downgrade(pm);
        RASTERS.with_borrow_mut(|rasters| {
            if let Some(raster) = rasters.last_mut() {
                raster.windows.retain(|held| held.strong_count() > 0);
                raster.windows.push(window.clone());
            }
        });
        self.windows.push(window);
    }

    /// Note in each raster being drawn on this thread ([`RasterRoom`]) that there was no room for an
    /// image in it while `pinned` bytes ([`Self::pinned_bytes`]) were held. `room` gives the room
    /// beside a number of pinned bytes.
    pub(crate) fn note_refused(&self, pinned: u64, room: impl Fn(u64) -> u64) {
        RASTERS.with_borrow_mut(|rasters| {
            if rasters.is_empty() {
                return;
            }
            // The bytes each raster took itself.
            let mut taken = vec![0; rasters.len()];
            for (key, e) in self.entries.iter().filter(|(_, e)| Arc::strong_count(&e.pm) > 1) {
                if let Some(raster) = rasters.iter().rposition(|r| r.taken.contains(key)) {
                    taken[raster] += pixmap_bytes(&e.pm) as u64;
                }
            }
            // A raster also lets go of the images that the rasters drawn inside it took.
            let mut own = 0;
            for (raster, bytes) in rasters.iter_mut().zip(taken).rev() {
                own += bytes + raster.windows.iter().filter_map(Weak::upgrade).map(|pm| pixmap_bytes(&pm) as u64).sum::<u64>();
                let room = room(pinned.saturating_sub(own));
                raster.room = Some(raster.room.map_or(room, |least| least.min(room)));
            }
        });
    }

    /// Whether the store holds pixels whose key has one of `ids` ([`ImageKey::id`]), in order.
    pub(crate) fn holds_any(&self, ids: &[u64]) -> bool {
        !ids.is_empty() && self.entries.values().any(|e| ids.binary_search(&e.id).is_ok())
    }

    /// Set the byte budget, and drop images and places in files ([`Self::restarts`]) that are over it.
    pub(crate) fn set_budget(&mut self, budget: usize) {
        self.budget = budget;
        self.evict();
        self.drop_restarts();
    }

    pub(crate) fn bytes(&self) -> usize {
        self.bytes
    }

    fn known_id(&self, bytes: &Arc<Vec<u8>>) -> Option<BlobId> {
        let (w, id) = self.ids.get(&(Arc::as_ptr(bytes) as usize))?;
        std::ptr::eq(w.as_ptr(), Arc::as_ptr(bytes)).then(|| id.clone())
    }

    fn remember_id(&mut self, bytes: &Arc<Vec<u8>>, id: BlobId) {
        if self.ids.len() > 1024 {
            self.ids.retain(|_, (w, _)| w.strong_count() > 0);
        }
        self.ids.insert(Arc::as_ptr(bytes) as usize, (Arc::downgrade(bytes), id));
    }

    fn remember_size(&mut self, bytes: &Arc<Vec<u8>>, size: (u16, u16)) {
        let at = Arc::as_ptr(bytes);
        if let Some((w, id)) = self.ids.get_mut(&(at as usize))
            && std::ptr::eq(w.as_ptr(), at)
        {
            id.size = Some(size);
        }
    }
}

/// What a raster being drawn took from the store, and the room it was refused.
#[derive(Default)]
struct RasterImages {
    /// The images it took that nothing else held: its render context holds them until it is done.
    taken: HashSet<ImageKey>,
    /// Tracks the tile windows made by this raster.
    windows: Vec<Weak<Pixmap>>,
    /// The least room, in bytes, there was beside the images other draws hold when an image in it
    /// was refused.
    room: Option<u64>,
    /// The fewest bytes a decode refused for lack of free memory needs.
    memory_needed: Option<u64>,
}

// Not carried: one drawing sets it and reads it, on one thread.
thread_local! {
    /// The rasters being drawn on this thread ([`RasterRoom`]), the outermost first.
    static RASTERS: std::cell::RefCell<Vec<RasterImages>> = const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
thread_local! {
    /// How many times this thread has added up the bytes of the store's pinned entries.
    pub(crate) static PINNED_SCANS: std::cell::Cell<u64> = const { std::cell::Cell::new(0) };
}

/// Note that the innermost raster being drawn on this thread takes `pm`, the pixels of `key`,
/// unless something else holds them already.
fn note_taken(key: &ImageKey, pm: &Arc<Pixmap>) {
    RASTERS.with_borrow_mut(|rasters| {
        if let Some(raster) = rasters.last_mut()
            && Arc::strong_count(pm) == 1
            && !raster.taken.contains(key)
        {
            raster.taken.insert(key.clone());
        }
    });
}

/// Finds the room a raster kept in a cache had for the images it left out. It covers the draw of the
/// raster until its render context is dropped. The store is read only when an image is refused.
#[must_use]
pub(crate) struct RasterRoom(());

impl RasterRoom {
    pub(crate) fn start() -> Self {
        RASTERS.with_borrow_mut(|rasters| rasters.push(RasterImages::default()));
        Self(())
    }

    /// The least room there was for an image refused in the raster, `None` when none was. The
    /// raster's own images don't count as taking room: it lets go of them when it is done.
    pub(crate) fn least(&self) -> Option<u64> {
        RASTERS.with_borrow(|rasters| rasters.last().and_then(|r| r.room))
    }

    /// Record the bytes a refused decode needs in each active raster.
    pub(crate) fn note_memory_refused(bytes: u64) {
        RASTERS.with_borrow_mut(|rasters| {
            for raster in rasters {
                raster.memory_needed = Some(raster.memory_needed.map_or(bytes, |least| least.min(bytes)));
            }
        });
    }

    /// The fewest bytes a decode refused for lack of free memory needs.
    pub(crate) fn memory_needed(&self) -> Option<u64> {
        RASTERS.with_borrow(|rasters| rasters.last().and_then(|r| r.memory_needed))
    }
}

impl Drop for RasterRoom {
    fn drop(&mut self) {
        RASTERS.with_borrow_mut(|rasters| {
            rasters.pop();
        });
    }
}

/// Whether a raster that [`RasterRoom`] covers is being drawn on this thread.
pub(crate) fn drawing_raster() -> bool {
    RASTERS.with_borrow(|rasters| !rasters.is_empty())
}

static STORE: LazyLock<Mutex<ImageStore>> = LazyLock::new(|| Mutex::new(ImageStore::new(default_budget())));

/// The process's image store (still usable after a panic elsewhere while it was locked: every
/// change to it is complete when made).
pub(crate) fn store() -> MutexGuard<'static, ImageStore> {
    STORE.lock().unwrap_or_else(|e| e.into_inner())
}

/// Set the byte budget of the decoded images all renderers share (see [`IMAGE_CACHE_MAX`]). On top of it,
/// a sixteenth of it is kept of what lets the tiles of large PNG files be read again without their upper
/// rows.
pub fn set_image_cache_budget(bytes: usize) {
    store().set_budget(bytes);
}

/// Bytes of decoded images the renderers share now.
pub fn image_cache_bytes() -> usize {
    store().bytes()
}

/// Drops decoded pixels for files that nothing holds and for the files in `closed` ([`ImageBlob::bytes`]) that closed
/// documents keep. Another live copy of a file keeps the pixels once the store knows about it, for example after a draw
/// or a call to [`image_cached`]. Dropped pixels are decoded again when drawn. Returns whether a draw still holds pixels
/// that a later call can drop.
pub fn forget_closed_images(closed: &[Arc<Vec<u8>>]) -> bool {
    store().forget_closed(closed)
}

/// Keep `img`, the decoded pixels of `blob` in sRGB (as [`ImageBlob::checked_with_pixels`] gives
/// them), in the store as a renderer keeps the pixels it decodes, so the first render that draws
/// `blob` uses them instead of decoding it. Returns whether `img` was kept or the store already held
/// `blob`'s pixels. It returns false, without looking at the store, for a CMYK image and for pixels
/// a renderer would refuse to decode: more than the decode allowance as RGBA, or more than fits
/// beside the pixels being drawn now. It also returns false for pixels the store doesn't hold when
/// `img` and its copy as premultiplied RGBA don't both fit there. The store then drops the least
/// recently used entries beyond its budget, as it does whenever a renderer adds pixels, and returns
/// false when that leaves `img` out: pixels larger than the budget are never kept.
pub fn keep_decoded_image(blob: &ImageBlob, img: image::DynamicImage) -> bool {
    let (key, lut, _) = crate::blobs::blob_key(blob);
    if lut.is_some() || crate::paint::within_allowance(img.width(), img.height(), 1).is_err() {
        return false;
    }
    let kept = store().get(&key);
    let size = match kept {
        Some(pm) => (pm.width(), pm.height()),
        None => {
            if !crate::paint::pixmap_fits(&img) {
                return false;
            }
            let Some(pm) = crate::paint::decoded_pixmap(img) else { return false };
            let size = (pm.width(), pm.height());
            if !store().keep(key, Arc::new(pm)) {
                return false;
            }
            size
        }
    };
    remember_size(blob, size);
    true
}

/// Whether the store holds the decoded pixels of `blob` at full size.
pub fn image_cached(blob: &ImageBlob) -> bool {
    // The key first: working it out takes the store's lock too.
    let (key, _, _) = crate::blobs::blob_key(blob);
    store().peek(&key).is_some()
}

/// Whether a renderer can decode `blob`, as far as the process has found out by decoding it: `None`
/// when it hasn't tried, or had no room for the pixels when it did. Nothing is decoded.
pub fn image_known_decodable(blob: &ImageBlob) -> Option<bool> {
    let id = blob_id(blob);
    if id.size.is_some() || image_cached(blob) {
        return Some(true);
    }
    store().is_undecodable(&id.content).then_some(false)
}

/// How many times the process has found that an image can't be decoded: it changes whenever
/// [`image_known_decodable`] starts to answer false for an image.
pub fn undecodable_images_noted() -> u64 {
    store().noted
}

/// Returns false only when the store knows `blob` can't be decoded. A decode is attempted only when
/// [`image_known_decodable`] can't tell, and the store keeps any decoded pixels. A temporary shortage
/// of room for the pixels leaves the result unknown and returns true. A failure is not counted in
/// [`decode_failures`](crate::decode_failures), as nothing was drawn.
pub fn image_decodable(blob: &ImageBlob) -> bool {
    if let Some(decodes) = image_known_decodable(blob) {
        return decodes;
    }
    let failures = crate::paint::DecodeMark::now();
    let _ = crate::blobs::blob_pixmap(blob, false);
    failures.restore();
    image_known_decodable(blob) != Some(false)
}

/// `blob`'s content key and kind, hashed and sniffed once per blob allocation.
pub(crate) fn blob_id(blob: &ImageBlob) -> BlobId {
    if let Some(id) = store().known_id(&blob.bytes) {
        return id;
    }
    // Outside the lock: hashing a large image takes a while.
    let id = BlobId { content: format!("{}:{}", blob.content_key(), blob.bytes.len()).into(), cmyk: blob.is_cmyk(), size: None };
    store().remember_id(&blob.bytes, id.clone());
    id
}

/// Note that `blob`'s pixels are `size`: [`blob_id`] tells it from then on, so that the mips made
/// of them are found while the store holds the mips but not the pixels.
pub(crate) fn remember_size(blob: &ImageBlob, size: (u16, u16)) {
    store().remember_size(&blob.bytes, size);
}

/// How many of `blobs` a renderer has found it can't decode (they draw nothing, or a crossed box
/// with [`RenderOptions::mark_undecoded_images`](crate::RenderOptions::mark_undecoded_images)) that
/// no earlier call counted: each such image is counted once in the process.
pub fn newly_undecodable<'a>(blobs: impl IntoIterator<Item = &'a ImageBlob>) -> usize {
    let mut s = store();
    if s.undecodable.values().all(|counted| *counted) {
        return 0;
    }
    let mut n = 0;
    for blob in blobs {
        let Some(id) = s.known_id(&blob.bytes) else { continue };
        if let Some(counted) = s.undecodable.get_mut(&id.content)
            && !*counted
        {
            *counted = true;
            n += 1;
        }
    }
    n
}

/// `pm` at half the size (rounded up), each pixel the mean of the 2×2 it covers (the last row and
/// column repeat on odd sizes).
pub(crate) fn half(pm: &Pixmap) -> Pixmap {
    let (data, ow, oh) = half_with(pm.data(), pm.width().into(), pm.height().into(), PremulRgba8 { r: 0, g: 0, b: 0, a: 0 }, |q| PremulRgba8 {
        r: mean(q.map(|p| p.r)),
        g: mean(q.map(|p| p.g)),
        b: mean(q.map(|p| p.b)),
        a: mean(q.map(|p| p.a)),
    });
    Pixmap::from_parts(data, ow as u16, oh as u16)
}

/// CMYK image ink amounts `inks` at half the size, as [`half`] halves pixels: each ink the mean
/// of the 2×2 it covers. `None` only if the halved size were no CMYK image's, which a halved
/// image's never is.
pub(crate) fn half_inks(inks: &Inks) -> Option<Inks> {
    let (w, h) = (usize::try_from(inks.width).ok()?, usize::try_from(inks.height).ok()?);
    let (data, ow, oh) =
        half_with(inks.data.as_chunks::<4>().0, w, h, [0; 4], |q| std::array::from_fn(|c| mean(q.map(|p| p.get(c).copied().unwrap_or(0)))));
    Inks::new(u32::try_from(ow).ok()?, u32::try_from(oh).ok()?, data.into_flattened())
}

/// `w`×`h` texels `src` at half the size (rounded up, at least 1×1), each the `mean` of the 2×2
/// it covers (the last row and column repeat on odd sizes; `blank` stands in for texels `src`
/// is short of), and that size.
fn half_with<T: Copy>(src: &[T], w: usize, h: usize, blank: T, mean: impl Fn([T; 4]) -> T) -> (Vec<T>, usize, usize) {
    let (ow, oh) = (w.div_ceil(2).max(1), h.div_ceil(2).max(1));
    if w != 0
        && h != 0
        && let Some(complete) = w.checked_mul(h).and_then(|size| src.get(..size))
    {
        let mut data = Vec::with_capacity(ow * oh);
        let mut rows = complete.chunks_exact(w);
        while let Some(top) = rows.next() {
            let bottom = rows.next().unwrap_or(top);
            let (top_pairs, top_edge) = top.as_chunks::<2>();
            let (bottom_pairs, bottom_edge) = bottom.as_chunks::<2>();
            data.extend(top_pairs.iter().zip(bottom_pairs).map(|(&[tl, tr], &[bl, br])| mean([tl, tr, bl, br])));
            if let Some((&top, &bottom)) = top_edge.first().zip(bottom_edge.first()) {
                data.push(mean([top, top, bottom, bottom]));
            }
        }
        return (data, ow, oh);
    }
    let at = |x: usize, y: usize| src.get(y.min(h.saturating_sub(1)) * w + x.min(w.saturating_sub(1))).copied().unwrap_or(blank);
    let data = (0..oh)
        .flat_map(|y| (0..ow).map(move |x| (x, y)))
        .map(|(x, y)| mean([at(2 * x, 2 * y), at(2 * x + 1, 2 * y), at(2 * x, 2 * y + 1), at(2 * x + 1, 2 * y + 1)]))
        .collect();
    (data, ow, oh)
}

/// The mean of four channel values, rounded to nearest.
fn mean(v: [u8; 4]) -> u8 {
    ((v.iter().map(|&c| u32::from(c)).sum::<u32>() + 2) / 4) as u8
}

/// The side of the squares whose colours are made one by one when only part of an image's
/// pixels show ([`ImageKey::tile`]): a large photo zoomed in on is separated, colorized or proofed
/// only where it shows.
pub(crate) const TILE: u32 = 1024;

/// The `w`×`h` pixels of `pm` from (`x`, `y`). `None` unless they lie inside `pm`.
pub(crate) fn crop(pm: &Pixmap, x: u32, y: u32, w: u32, h: u32) -> Option<Pixmap> {
    let (pw, ph) = (u32::from(pm.width()), u32::from(pm.height()));
    if w == 0 || h == 0 || x.checked_add(w)? > pw || y.checked_add(h)? > ph {
        return None;
    }
    #[cfg(test)]
    CROP_PIXELS.with(|n| n.set(n.get() + w as usize * h as usize));
    let (stride, x, w) = (pw as usize, x as usize, w as usize);
    let rows = pm.data().chunks_exact(stride).skip(y as usize).take(h as usize);
    let data: Vec<PremulRgba8> = rows.flat_map(|row| row.get(x..x + w).unwrap_or_default().iter().copied()).collect();
    (data.len() == w * h as usize).then(|| Pixmap::from_parts(data, w as u16, h as u16))
}

/// `src` from its pixel (`left`, `top`) copied into `dst` at (`x`, `y`), as far as `dst` reaches.
pub(crate) fn paste(dst: &mut Pixmap, src: &Pixmap, (left, top): (usize, usize), (x, y): (usize, usize)) {
    let (dw, sw) = (usize::from(dst.width()), usize::from(src.width()));
    let dst_rows = dst.data_mut().chunks_exact_mut(dw).skip(y);
    for (to, from) in dst_rows.zip(src.data().chunks_exact(sw).skip(top)) {
        let (row, from) = (to.get_mut(x..).unwrap_or_default(), from.get(left..).unwrap_or_default());
        let n = row.len().min(from.len());
        if let (Some(to), Some(from)) = (row.get_mut(..n), from.get(..n)) {
            to.copy_from_slice(from);
        }
    }
}

#[cfg(test)]
thread_local! {
    /// Pixels allocated when assembling a complete retained tile window on this thread.
    pub(crate) static KEPT_WINDOW_PIXELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// Pixels allocated for the parts of images drawn from tiles on this thread.
    pub(crate) static WINDOW_PIXELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static CROP_PIXELS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    pub(crate) static TINT_SAMPLES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Pixels `pm` colorized with `tint`: coverage masks use darkness times source alpha;
/// opaque images tint in the source color model, then convert and keep source alpha.
pub(crate) fn colorized(pm: &Pixmap, tint: Tint) -> Pixmap {
    let table = tint.table();
    let mut out = pm.clone();
    for px in out.data_mut() {
        let [r, g, b, a] = tint.rgba(*px, table.as_ref()).map(|v| v.round() as u8);
        *px = PremulRgba8 { r, g, b, a };
    }
    out
}

/// Source color components as bits, so image cache keys retain the authoring model exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum TintColor {
    Rgb([u32; 3]),
    Cmyk([u32; 4]),
    Gray(u32),
    Lab([u32; 3]),
}

impl From<vectorcraft_color::Color> for TintColor {
    fn from(color: vectorcraft_color::Color) -> Self {
        use vectorcraft_color::Color;
        match color {
            Color::Rgb { r, g, b } => Self::Rgb([r, g, b].map(f32::to_bits)),
            Color::Cmyk { c, m, y, k } => Self::Cmyk([c, m, y, k].map(f32::to_bits)),
            Color::Gray { k } => Self::Gray(k.to_bits()),
            Color::Lab { l, a, b } => Self::Lab([l, a, b].map(f32::to_bits)),
        }
    }
}

impl TintColor {
    fn color(self) -> vectorcraft_color::Color {
        use vectorcraft_color::Color;
        match self {
            Self::Rgb(v) => {
                let [r, g, b] = v.map(f32::from_bits);
                Color::rgb(r, g, b)
            }
            Self::Cmyk(v) => {
                let [c, m, y, k] = v.map(f32::from_bits);
                Color::cmyk(c, m, y, k)
            }
            Self::Gray(k) => Color::gray(f32::from_bits(k)),
            Self::Lab(v) => {
                let [l, a, b] = v.map(f32::from_bits);
                Color::Lab { l, a, b }
            }
        }
    }
}

/// A retained conversion compares by its stable identity, not its profile contents.
#[derive(Clone, Debug)]
pub(crate) struct TintConversion(pub Arc<vectorcraft_color::cms::Cms>, pub u64);

impl PartialEq for TintConversion {
    fn eq(&self, other: &Self) -> bool {
        self.1 == other.1
    }
}
impl Eq for TintConversion {}
impl std::hash::Hash for TintConversion {
    fn hash<H: std::hash::Hasher>(&self, state: &mut H) {
        self.1.hash(state);
    }
}

/// A colorized image's endpoint, with its source color and conversion identity for opaque tints.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(crate) struct Tint {
    pub rgb: [u8; 3],
    /// Keep the captured settings alive until lazy sample conversion finishes.
    pub conversion: Option<TintConversion>,
    /// Sampling mode for reduced pixels that already carry this tint. Cleared in cache keys.
    pub direct: bool,
    /// Visible-plate colors for each source darkness, in float bits for exact cache identity.
    pub plates: Option<Arc<[[u32; 3]; 256]>>,
    /// Opaque tints keep the source model, frame ink, settings and loaded-profile generations.
    /// `None` retains coverage-mask behavior, with clear white pixels.
    pub paper: Option<(TintColor, Ink, u64, u64)>,
}

impl Tint {
    /// Coverage-only marker in classification keys, independent of the image's displayed color.
    pub(crate) const OPAQUE: Self =
        Self { rgb: [0; 3], conversion: None, direct: false, plates: None, paper: Some((TintColor::Gray(0), Ink::Display, 0, 0)) };

    /// Built only when derived pixels are missing from the image cache, then shared by every
    /// pixel of that image. Each darkness is applied before the frame's color conversion.
    pub(crate) fn table(&self) -> Option<[[f32; 3]; 256]> {
        if self.direct {
            return None;
        }
        if let Some(table) = &self.plates {
            return Some(table.map(|rgb| rgb.map(f32::from_bits)));
        }
        let (color, ink, _, _) = self.paper?;
        let color = color.color();
        let build = || std::array::from_fn(|dark| ink.rgb(&color.tinted(dark as f32 / 255.0)));
        Some(match &self.conversion {
            Some(c) => vectorcraft_color::cms::with_active(c.0.clone(), build),
            None => build(),
        })
    }

    /// Premultiplied channels in byte units. Transparent samples never divide by zero.
    pub(crate) fn rgba(&self, px: PremulRgba8, table: Option<&[[f32; 3]; 256]>) -> [f64; 4] {
        #[cfg(test)]
        TINT_SAMPLES.with(|n| n.set(n.get() + 1));
        if self.direct {
            return [px.r, px.g, px.b, px.a].map(f64::from);
        }
        let dark = coverage(px);
        if let Some(table) = table {
            if px.a == 0 {
                return [0.0; 4];
            }
            let at = (dark * 255.0 / f32::from(px.a)).round().clamp(0.0, 255.0) as usize;
            let [r, g, b] = table[at].map(|v| f64::from(v.clamp(0.0, 1.0)) * f64::from(px.a));
            [r, g, b, f64::from(px.a)]
        } else {
            let [r, g, b] = self.rgb.map(|v| f64::from(v) * f64::from(dark) / 255.0);
            [r, g, b, f64::from(dark)]
        }
    }
}

/// How much of pixel `px` colorizing paints ([`colorized`]), from 0 to 255: its darkness (255 less
/// its Rec. 709 luma) times its alpha.
fn coverage(px: PremulRgba8) -> f32 {
    // The luma of premultiplied components is the premultiplied luma: the alpha less it is the
    // darkness times the alpha.
    let luma = 0.2126 * px.r as f32 + 0.7152 * px.g as f32 + 0.0722 * px.b as f32;
    (px.a as f32 - luma).clamp(0.0, 255.0)
}

/// Whether every pixel of `pm` is either covered by colorizing or not ([`coverage`]: black or
/// white, within rounding of the luma). With `opaque`, source alpha must also be binary:
/// a partly transparent white pixel paints paper, even though its darkness is zero.
pub(crate) fn bilevel(pm: &Pixmap, opaque: bool) -> bool {
    pm.data().iter().all(|px| bilevel_pixel(*px) && (!opaque || px.a == 0 || px.a == 255))
}

/// A stencil made opaque by Flatten Transparency originally had no source alpha. Keep hard
/// sampling only while these samples are still fully opaque and binary.
pub(crate) fn opaque_stencil_bilevel(pm: &Pixmap) -> bool {
    pm.data().iter().all(|px| px.a == 255 && bilevel_pixel(*px))
}

/// Whether colorizing covers all of pixel `px` or none of it ([`coverage`]).
pub(crate) fn bilevel_pixel(px: PremulRgba8) -> bool {
    !(0.5..=254.5).contains(&coverage(px))
}

#[cfg(test)]
thread_local! {
    /// How many numbers the last [`stacked`] on this thread kept as scratch.
    static STACKED_SCRATCH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The pixels of each image of a stack (colorized images on one pixel grid, bottom first, see
/// [`crate::stacked`]), colorized with its entry of `tints`, as it is drawn under the images above
/// it, at mip `level` (halved that many times, sized as [`half`] sizes it). `None` when the images
/// are not all one size or there is not one color for each.
///
/// Averaging each image's coverage on its own and compositing the averages lets what is below show
/// through wherever the images share a pixel: two images covering alternate pixels each cover half
/// of a pixel of the level, and drawn one over the other they leave a quarter of it uncovered. So
/// each pixel of the level is as opaque as an image is where the images above leave it showing,
/// sum(c × t) / sum(t) over its pixels, `c` the alpha of the colorized image and `t` the share of a pixel
/// the images above leave uncovered: drawn in order, each over the art below it, the images then
/// paint each pixel of the level as their pixels composited one by one and averaged would. The
/// premultiplied color channels are weighted by the same open area, including paper colors. The
/// art below shows only through what none of them covers. Where the images above cover all of a
/// pixel of the level, what the image paints there doesn't show: it takes its plain mean coverage,
/// so that smoothing next to it mixes in no more transparency than before.
///
/// One pass over the stack from the top, a source row at a time, with `t` carried down from image to
/// image: the work grows with the pixels times the images, not their square, and the scratch with
/// a row of the source and a row of the level for each image, plus a fixed tint table per opaque
/// image, however coarse the level.
pub(crate) fn stacked(images: &[Arc<Pixmap>], tints: &[Tint], level: u8) -> Option<Vec<Pixmap>> {
    let first = images.first()?;
    stacked_region(images, tints, level, (0, 0, u32::from(first.width()), u32::from(first.height())))
}

/// Average a borrowed source rectangle; no source-sized crop is allocated.
pub(crate) fn stacked_region(images: &[Arc<Pixmap>], tints: &[Tint], level: u8, region: (u32, u32, u32, u32)) -> Option<Vec<Pixmap>> {
    let first = images.first()?;
    if tints.len() != images.len() || images.iter().any(|a| a.width() != first.width() || a.height() != first.height()) {
        return None;
    }
    let (x0, y0, w, h) = region;
    if w == 0 || h == 0 || x0.checked_add(w)? > u32::from(first.width()) || y0.checked_add(h)? > u32::from(first.height()) {
        return None;
    }
    let (x0, y0, row_len) = (x0 as usize, y0 as usize, w as usize);
    let stride = usize::from(first.width());
    let mut sums = StackSums::new(tints, level, (w, h));
    for y in 0..h as usize {
        sums.add_row(|at| images.get(at).and_then(|im| im.data().get((y0 + y) * stride + x0..(y0 + y) * stride + x0 + row_len)).unwrap_or_default());
    }
    sums.finish()
}

/// The pixels of a stack's images at a mip level ([`stacked`]) while the rows of a rectangle of
/// theirs are given from the top ([`Self::add_row`]).
pub(crate) struct StackSums<'a> {
    tints: &'a [Tint],
    tables: Vec<Option<Box<[[f32; 3]; 256]>>>,
    level: u8,
    /// The rectangle's height, and the rows given.
    rows: (u32, u32),
    /// The size of the result.
    size: (usize, usize),
    /// How much of each pixel of a row the images above leave uncovered.
    open: Vec<f64>,
    /// Weighted premultiplied RGBA, unweighted RGBA for fully hidden cells, open area and count.
    /// One output row per image.
    sums: Vec<[f64; 10]>,
    out: Vec<Vec<PremulRgba8>>,
}

impl<'a> StackSums<'a> {
    /// For a rectangle of `w` × `h` pixels of one image for each of `tints`, bottom first.
    pub(crate) fn new(tints: &'a [Tint], level: u8, (w, h): (u32, u32)) -> Self {
        let side = 1u32 << level.min(16);
        let size = (w.div_ceil(side) as usize, h.div_ceil(side) as usize);
        let tables: Vec<_> = tints.iter().map(|t| t.table().map(Box::new)).collect();
        let (open, sums) = (vec![1.0f64; w as usize], vec![[0.0f64; 10]; size.0 * tints.len()]);
        #[cfg(test)]
        STACKED_SCRATCH.with(|s| s.set(open.len() + 10 * sums.len() + tables.iter().flatten().count() * 256 * 3));
        let out = tints.iter().map(|_| Vec::with_capacity(size.0 * size.1)).collect();
        Self { tints, tables, level, rows: (h, 0), size, open, sums, out }
    }

    /// The bytes that [`Self::new`] takes for `images` images, the result included.
    pub(crate) fn bytes(images: u64, level: u8, (w, h): (u32, u32)) -> u64 {
        let side = 1u32 << level.min(16);
        let (across, down) = (u64::from(w.div_ceil(side)), u64::from(h.div_ceil(side)));
        let per_image = across * down * 4 + across * std::mem::size_of::<[f64; 10]>() as u64 + std::mem::size_of::<[[f32; 3]; 256]>() as u64;
        images.saturating_mul(per_image).saturating_add(u64::from(w) * 8)
    }

    /// Add the rectangle's next row: `row` gives that of each image, by its place in the stack.
    pub(crate) fn add_row<'p>(&mut self, row: impl Fn(usize) -> &'p [PremulRgba8]) {
        self.open.fill(1.0);
        let across = self.size.0.max(1);
        for (at, ((tint, table), row_sums)) in self.tints.iter().zip(&self.tables).zip(self.sums.chunks_mut(across)).enumerate().rev() {
            for (x, (px, t)) in row(at).iter().zip(self.open.iter_mut()).enumerate() {
                let rgba = tint.rgba(*px, table.as_deref());
                let alpha = rgba[3] / 255.0;
                if let Some(s) = row_sums.get_mut(x >> self.level) {
                    for (i, v) in rgba.into_iter().enumerate() {
                        s[i] += v * *t;
                        s[4 + i] += v;
                    }
                    s[8] += *t;
                    s[9] += 1.0;
                }
                *t *= 1.0 - alpha;
            }
        }
        self.rows.1 += 1;
        if self.rows.1 == self.rows.0 || self.rows.1.is_multiple_of(1 << self.level.min(16)) {
            self.end_row();
        }
    }

    /// Finish a row of the result.
    fn end_row(&mut self) {
        for (pixels, row_sums) in self.out.iter_mut().zip(self.sums.chunks(self.size.0.max(1))) {
            pixels.extend(row_sums.iter().map(|s| {
                let channel = |i: usize| {
                    let v = if s[8] > 1e-9 { s[i] / s[8] } else { s[4 + i] / s[9].max(1.0) };
                    v.clamp(0.0, 255.0).round() as u8
                };
                PremulRgba8 { r: channel(0), g: channel(1), b: channel(2), a: channel(3) }
            }));
        }
        self.sums.fill([0.0; 10]);
    }

    /// The pixels of each image, bottom first, once every row was given.
    pub(crate) fn finish(self) -> Option<Vec<Pixmap>> {
        if self.rows.0 != self.rows.1 {
            return None;
        }
        let (w, h) = (u16::try_from(self.size.0).ok()?, u16::try_from(self.size.1).ok()?);
        Some(self.out.into_iter().map(|data| Pixmap::from_parts(data, w, h)).collect())
    }
}

/// Whether an image drawn with `m` (image pixels → device pixels) is magnified: each of its
/// pixels covers at least a device pixel every way, rotated or skewed (the smaller singular value
/// of the linear part is at least 1).
pub(crate) fn magnified(m: craft_geom::Affine) -> bool {
    let [a, b, c, d, _, _] = m.as_coeffs();
    let (p, q) = (a * a + b * b + c * c + d * d, a * d - b * c);
    // The greater singular value, then the smaller from their product |q|: taking the smaller one
    // as a difference of near-equal values loses it when one way is stretched far more than the other.
    let greater = ((p + ((p * p - 4.0 * q * q).max(0.0)).sqrt()) / 2.0).sqrt();
    let s = if greater > 0.0 { q.abs() / greater } else { 0.0 };
    // Within rounding of 1:1 counts as magnified: nearest and bilinear sampling draw it alike.
    s.is_finite() && s >= 1.0 - 1e-6
}

/// How many times to halve an image drawn with `m` (image pixels → device pixels): while a pixel
/// of the halved image still covers at most one device pixel each way, at most down to one pixel.
pub(crate) fn mip_level(m: craft_geom::Affine, w: u32, h: u32) -> u8 {
    let [a, b, c, d, _, _] = m.as_coeffs();
    // The largest stretch of the linear part (its greater singular value).
    let (p, q) = (a * a + b * b + c * c + d * d, a * d - b * c);
    let s = ((p + ((p * p - 4.0 * q * q).max(0.0)).sqrt()) / 2.0).sqrt();
    if !(s.is_finite() && s > 0.0 && s <= 0.5) {
        return 0;
    }
    // Halvings until the longer side is one pixel: ⌈log₂ side⌉.
    let most = (u32::BITS - (w.max(h).max(1) - 1).leading_zeros()) as u8;
    ((-s.log2()).floor().clamp(0.0, 15.0) as u8).min(most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(content: &str) -> ImageKey {
        ImageKey {
            content: content.into(),
            adjust: None,
            grey: false,
            tint: None,
            ink: Ink::Display,
            source: None,
            luts: (0, 0),
            plates: 0,
            mip: 0,
            tile: None,
            stack: 0,
            own_grid: false,
            raw_inks: false,
        }
    }

    #[test]
    fn budget_drops_least_recently_used_unless_held() {
        // 10×10 pixmaps: 400 bytes each; room for two.
        let mut s = ImageStore::new(800);
        let a = s.insert(key("a"), Arc::new(Pixmap::new(10, 10)));
        drop(a);
        let held = s.insert(key("b"), Arc::new(Pixmap::new(10, 10)));
        assert!(s.get(&key("a")).is_some(), "a is now the most recent");
        let _ = s.insert(key("c"), Arc::new(Pixmap::new(10, 10)));
        assert_eq!(s.bytes(), 800);
        assert!(s.peek(&key("b")).is_some(), "b is held outside the store: kept though least recently used");
        assert!(s.peek(&key("a")).is_none(), "a went instead");
        drop(held);
        s.set_budget(400);
        assert!(s.peek(&key("b")).is_none() && s.peek(&key("c")).is_some(), "now b goes first");
        assert_eq!(s.bytes(), 400);
    }

    /// The pixels of files that nothing holds, or that only closed documents hold, go although there is room for them.
    /// Another copy of a file keeps its pixels, and pixels that a draw holds go once it is done.
    #[test]
    fn images_of_closed_documents_are_dropped_within_the_budget() {
        let mut s = ImageStore::new(1 << 20);
        let mut kept = |content: &str| {
            let file = Arc::new(content.as_bytes().to_vec());
            s.remember_id(&file, BlobId { content: content.into(), cmyk: false, size: None });
            drop(s.insert(key(content), Arc::new(Pixmap::new(10, 10))));
            file
        };
        let (open, closed, twice) = (kept("open"), kept("closed"), kept("twice"));
        drop(kept("gone"));
        let _other_copy = kept("twice");
        let drawn = s.get(&key("closed")).unwrap();
        let half = ImageKey { mip: 1, ..key("closed") };
        drop(s.insert(half.clone(), Arc::new(Pixmap::new(5, 5))));

        let files = [closed, twice];
        assert!(s.forget_closed(&files), "a draw holds an image of a closed document");
        assert!(s.peek(&key("gone")).is_none() && s.peek(&half).is_none());
        assert!(s.peek(&key("closed")).is_some());
        assert_eq!(s.bytes(), 1200);

        drop(drawn);
        assert!(!s.forget_closed(&files));
        assert!(s.peek(&key("closed")).is_none());
        assert!(s.peek(&key("open")).is_some() && s.peek(&key("twice")).is_some());
        assert_eq!(s.bytes(), 800);
        drop(open);
    }

    /// An image that [`image_decodable`] has no room to decode is taken to decode, and is neither
    /// counted nor named as one that a draw left out.
    #[test]
    fn asking_whether_an_image_decodes_names_no_failure() {
        let mut png = vec![];
        image::RgbaImage::from_pixel(7, 5, image::Rgba([64, 9, 177, 255]))
            .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
            .unwrap();
        let blob = ImageBlob::new("image/png", png);
        let before = crate::decode_failures();
        assert!(crate::with_decode_room(0, || image_decodable(&blob)));
        assert!(!crate::DecodeFailures::since(before).any());
        crate::paint::add_decode_failures(1);
        let failed = crate::DecodeFailures::since(before);
        assert!(failed.any() && !failed.no_room_for(&blob));
    }

    /// An image refused in a raster drawn inside another: each raster notes the room beside the
    /// images that it doesn't hold itself, so that neither is made again for letting go of its own.
    #[test]
    fn a_raster_does_not_count_its_own_images_as_taking_room() {
        // 10×10 pixmaps: 400 bytes each.
        let pixels = || Arc::new(Pixmap::new(10, 10));
        let mut s = ImageStore::new(usize::MAX);
        let elsewhere = s.insert(key("elsewhere"), pixels());
        let outer = RasterRoom::start();
        let in_outer = [s.insert(key("a"), pixels()), s.get(&key("elsewhere")).unwrap()];
        let inner = RasterRoom::start();
        let in_inner = [s.insert(key("b"), pixels()), s.peek(&key("a")).unwrap()];
        assert_eq!(inner.least(), None, "nothing was refused yet");
        assert_eq!(s.pinned_bytes(), 1200);
        s.note_refused(1200, |pinned| 2000 - pinned);
        assert_eq!(inner.least(), Some(1200), "beside a and elsewhere");
        drop((inner, in_inner));
        assert_eq!(outer.least(), Some(1600), "beside elsewhere");
        drop((outer, in_outer, elsewhere));
        assert_eq!(s.pinned_bytes(), 0);
    }

    /// Pixels kept for a first frame are dropped at once when the budget has no room for them,
    /// since nothing draws them yet.
    #[test]
    fn kept_pixels_larger_than_the_budget_are_not_kept() {
        // 10×10 pixmaps: 400 bytes each.
        let mut s = ImageStore::new(300);
        assert!(!s.keep(key("big"), Arc::new(Pixmap::new(10, 10))));
        assert_eq!(s.bytes(), 0);
        assert!(s.peek(&key("big")).is_none());
        // Room for one: the older one, held by no one, goes.
        let mut s = ImageStore::new(400);
        assert!(s.keep(key("a"), Arc::new(Pixmap::new(10, 10))));
        assert!(s.keep(key("b"), Arc::new(Pixmap::new(10, 10))));
        assert!(s.peek(&key("a")).is_none() && s.peek(&key("b")).is_some());
        assert_eq!(s.bytes(), 400);
        // The one kept is held while drawn: a new one that doesn't fit beside it is dropped.
        let held = s.get(&key("b"));
        assert!(!s.keep(key("c"), Arc::new(Pixmap::new(10, 10))));
        assert!(s.peek(&key("c")).is_none());
        assert_eq!(s.bytes(), 400);
        drop(held);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn default_budget_is_a_quarter_of_installed_memory() {
        assert_eq!(budget_for(16 << 30), 4 << 30);
        assert_eq!(budget_for(64 << 30), 16 << 30, "no fixed ceiling");
        assert_eq!(budget_for(2 << 30), 512 << 20);
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn budget_follows_the_memory_reading() {
        assert_eq!(budget_for_reading(Some(2 << 30)), 512 << 20);
        assert_eq!(budget_for_reading(Some(8 << 30)), 2 << 30);
        assert_eq!(budget_for_reading(Some(64 << 30)), 16 << 30);
        assert_eq!(budget_for_reading(None), IMAGE_CACHE_MAX, "memory that can't be read");
        assert_eq!(budget_for_reading(Some(0)), IMAGE_CACHE_MAX, "memory that reads as 0");
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn images_past_the_budget_drop_the_least_recently_used() {
        // 16 MiB installed (16 GiB scaled down): a 4 MiB budget, room for four 512 × 512 images.
        let mut s = ImageStore::new(budget_for_reading(Some(16 << 20)));
        for k in ["a", "b", "c", "d"] {
            drop(s.insert(key(k), Arc::new(Pixmap::new(512, 512))));
        }
        assert_eq!(s.bytes(), 4 << 20, "four images fill the budget exactly");
        assert!(["a", "b", "c", "d"].iter().all(|k| s.peek(&key(k)).is_some()));
        drop(s.insert(key("e"), Arc::new(Pixmap::new(512, 512))));
        assert_eq!(s.bytes(), 4 << 20);
        assert!(s.peek(&key("a")).is_none(), "the oldest image is dropped");
        assert!(["b", "c", "d", "e"].iter().all(|k| s.peek(&key(k)).is_some()));
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn an_image_larger_than_the_budget_is_kept_only_while_drawn() {
        // 16 MiB installed: a 4 MiB budget. A 1,100 × 1,000 image takes 4.2 MiB.
        let budget = budget_for_reading(Some(16 << 20));
        let mut s = ImageStore::new(budget);
        assert!(!s.keep(key("big"), Arc::new(Pixmap::new(1100, 1000))), "not kept for a later frame");
        assert_eq!(s.bytes(), 0);
        drop(s.insert(key("small"), Arc::new(Pixmap::new(512, 512))));
        let drawn = s.insert(key("big"), Arc::new(Pixmap::new(1100, 1000)));
        assert!(s.peek(&key("big")).is_some(), "kept while drawn");
        assert!(s.peek(&key("small")).is_none(), "the other image is dropped to make room");
        drop(drawn);
        s.set_budget(budget);
        assert!(s.peek(&key("big")).is_none(), "dropped once nothing draws it");
        assert_eq!(s.bytes(), 0);
    }

    #[test]
    #[cfg(any(target_os = "linux", windows, target_os = "macos", target_os = "freebsd"))]
    fn installed_memory_is_read() {
        // A cgroup's limit can be far below the installed memory.
        assert!(physical_memory().is_some_and(|m| m > 0), "{:?}", physical_memory());
    }

    #[test]
    #[cfg(not(target_arch = "wasm32"))]
    fn two_images_of_a_tenth_of_memory_each_stay_cached() {
        // 16 MiB installed (16 GiB scaled down): two images of 1,600 KiB (640 × 640 pixels) take
        // about a fifth of it.
        let mut s = ImageStore::new(budget_for(16 << 20));
        drop(s.insert(key("a"), Arc::new(Pixmap::new(640, 640))));
        drop(s.insert(key("b"), Arc::new(Pixmap::new(640, 640))));
        assert!(s.peek(&key("a")).is_some() && s.peek(&key("b")).is_some(), "neither image is decoded again");
        assert_eq!(s.bytes(), 2 * 640 * 640 * 4);
    }

    #[test]
    fn cgroup_limit_is_the_lowest_limit_of_the_cgroups_and_their_ancestors() {
        let files = |list: &'static [(&'static str, &'static str)]| {
            move |path: &str| list.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned())
        };
        let v2 = files(&[("/sys/fs/cgroup/user.slice/memory.max", "2147483648\n"), ("/sys/fs/cgroup/user.slice/app.scope/memory.max", "max\n")]);
        assert_eq!(cgroup_limit("0::/user.slice/app.scope\n", "", v2), Some(2 << 30), "the parent's limit applies");
        let v1 = files(&[("/sys/fs/cgroup/memory/memory.limit_in_bytes", "1073741824\n")]);
        let v1_mounts = "30 25 0:26 / /sys/fs/cgroup/cpu rw - cgroup cgroup rw,cpu,cpuacct\n\
                         31 25 0:27 /docker/1 /sys/fs/cgroup/memory rw,nosuid master:9 - cgroup cgroup rw,memory\n";
        let cgroups = "4:cpu,cpuacct:/docker/1\n5:memory:/docker/1\n";
        assert_eq!(cgroup_limit(cgroups, v1_mounts, v1), Some(1 << 30), "a container's own mount");
        assert_eq!(cgroup_limit("0::/\n", "", files(&[("/sys/fs/cgroup/memory.max", "max\n")])), None, "no limit");
        assert_eq!(cgroup_limit("", "", files(&[])), None);
    }

    #[test]
    fn cgroup_limit_reads_a_subtree_mount_relative_to_its_root() {
        let mounts = "25 1 0:22 / /proc rw - proc proc rw\n\
                      40 25 0:30 /docker/id /sys/fs/cgroup rw,nosuid - cgroup2 cgroup2 rw,nsdelegate\n";
        let files = [("/sys/fs/cgroup/worker/memory.max", "536870912\n"), ("/sys/fs/cgroup/memory.max", "4294967296\n")];
        let read = |path: &str| files.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned());
        assert_eq!(cgroup_limit("0::/docker/id/worker\n", mounts, read), Some(512 << 20), "the worker's own limit");
        assert_eq!(cgroup_limit("0::/elsewhere\n", mounts, read), None, "no mount holds the cgroup");
    }

    #[test]
    fn cgroup_limit_reads_the_mount_that_holds_the_cgroup() {
        let mounts = "40 25 0:30 /other /mnt/other rw - cgroup2 cgroup2 rw\n\
                      41 25 0:30 /docker/id /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n";
        let files = [("/mnt/other/memory.max", "1048576\n"), ("/sys/fs/cgroup/memory.max", "268435456\n")];
        let read = |path: &str| files.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned());
        assert_eq!(cgroup_limit("0::/docker/id\n", mounts, read), Some(256 << 20), "the unrelated subtree's limit is not read");
        let both = "40 25 0:30 / /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n\
                    41 25 0:30 /parent/child /mnt/child rw - cgroup2 cgroup2 rw\n";
        let files = [("/mnt/child/memory.max", "max\n"), ("/sys/fs/cgroup/parent/memory.max", "1073741824\n")];
        let read = |path: &str| files.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned());
        assert_eq!(cgroup_limit("0::/parent/child\n", both, read), Some(1 << 30), "the ancestor that only the full mount shows");
    }

    #[test]
    fn cgroup_limit_reads_a_mount_above_the_namespace_root() {
        let mounts = "40 25 0:30 /.. /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n";
        let files = [("/sys/fs/cgroup/memory.max", "1073741824\n"), ("/sys/fs/cgroup/worker/memory.max", "4096\n")];
        let read = |path: &str| files.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned());
        assert_eq!(cgroup_limit("0::/\n", mounts, read), Some(1 << 30), "the namespace root's ancestor");
        assert_eq!(cgroup_limit("0::/worker\n", mounts, read), Some(1 << 30), "the cgroup's directory is hidden");
        let v1 = "31 25 0:27 /../.. /sys/fs/cgroup/memory rw - cgroup cgroup rw,memory\n";
        let files = [("/sys/fs/cgroup/memory/memory.limit_in_bytes", "536870912\n")];
        let read = |path: &str| files.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned());
        assert_eq!(cgroup_limit("5:memory:/\n", v1, read), Some(512 << 20));
        let sibling = "40 25 0:30 /../other /sys/fs/cgroup rw - cgroup2 cgroup2 rw\n";
        let files = [("/sys/fs/cgroup/memory.max", "1048576\n")];
        let read = |path: &str| files.iter().find(|(p, _)| *p == path).map(|(_, text)| (*text).to_owned());
        assert_eq!(cgroup_limit("0::/\n", sibling, read), None, "a sibling of the namespace root is not an ancestor");
    }

    #[test]
    fn cgroup_mounts_lists_the_hierarchy_of_the_memory_limit() {
        let mounts = "30 25 0:26 / /sys/fs/cgroup/cpu rw - cgroup cgroup rw,cpu\n\
                      31 25 0:27 /a\\040b /sys/fs/cgroup/memory rw - cgroup cgroup rw,memory\n\
                      32 25 0:28 / /sys/fs/cgroup/unified rw - cgroup2 cgroup2 rw\n";
        assert_eq!(cgroup_mounts(mounts, false), [("/a b".to_owned(), "/sys/fs/cgroup/memory".to_owned())]);
        assert_eq!(cgroup_mounts(mounts, true), [("/".to_owned(), "/sys/fs/cgroup/unified".to_owned())]);
        assert!(cgroup_mounts("", true).is_empty());
    }

    #[test]
    fn mountinfo_paths_have_their_escapes_decoded() {
        assert_eq!(mountinfo_unescape(r"/a\040b\011c\012d\134e"), "/a b\tc\nd\\e");
        assert_eq!(mountinfo_unescape(r"/plain\9x\04"), r"/plain\9x\04", "not an escape");
    }

    #[test]
    fn sysctl_prints_the_memory_size_in_bytes() {
        assert_eq!(sysctl_bytes(b"17179869184\n"), Some(16 << 30));
        assert_eq!(sysctl_bytes(b""), None);
        assert_eq!(sysctl_bytes(b"unknown oid 'hw.memsize'\n"), None);
    }

    #[test]
    fn half_averages_and_rounds_up_odd_sizes() {
        let px = |v: u8| PremulRgba8 { r: v, g: v, b: v, a: 255 };
        let pm = Pixmap::from_parts(vec![px(0), px(100), px(200), px(40), px(60), px(80)], 3, 2);
        let h = half(&pm);
        assert_eq!((h.width(), h.height()), (2, 1));
        assert_eq!(h.data()[0].r, 50);
        assert_eq!(h.data()[1].r, 140, "the last column repeats");
    }

    #[test]
    fn half_keeps_row_order_and_repeats_both_edges_for_each_channel() {
        for (w, h) in [(1usize, 1usize), (1, 7), (9, 1), (4, 6), (7, 11), (9, 12), (8, 9)] {
            let values: Vec<[u8; 4]> = (0..w * h).map(|i| [i as u8, (3 * i + 21) as u8, (2 * i + 15) as u8, (6 * i + 55) as u8]).collect();
            let inks = Inks::new(w as u32, h as u32, values.clone().into_flattened()).unwrap();
            let inks = half_inks(&inks).unwrap();
            assert_eq!((inks.width as usize, inks.height as usize), (w.div_ceil(2), h.div_ceil(2)));
            for (y, row) in inks.data.as_chunks::<4>().0.chunks_exact(w.div_ceil(2)).enumerate() {
                for (x, sample) in row.iter().enumerate() {
                    let expected: [u8; 4] = std::array::from_fn(|channel| {
                        let mut sum = 0u16;
                        for sy in [2 * y, (2 * y + 1).min(h - 1)] {
                            for sx in [2 * x, (2 * x + 1).min(w - 1)] {
                                sum += u16::from(values[sy * w + sx][channel]);
                            }
                        }
                        ((sum + 2) / 4) as u8
                    });
                    assert_eq!(*sample, expected, "image {w}x{h}, output {x},{y}");
                }
            }
        }
    }

    /// The room for an image counts the windows of tiles that a frame holds, until it lets go of them.
    #[test]
    fn a_window_of_tiles_counts_while_a_frame_holds_it() {
        let mut store = ImageStore::new(1 << 20);
        let window = Arc::new(Pixmap::new(10, 10));
        store.note_window(&window);
        assert_eq!(store.pinned_bytes(), 400);
        drop(window);
        assert_eq!(store.pinned_bytes(), 0);
    }

    #[test]
    fn a_raster_does_not_count_its_own_tile_windows_as_taking_room() {
        let mut store = ImageStore::new(1 << 20);
        let elsewhere = Arc::new(Pixmap::new(10, 10));
        store.note_window(&elsewhere);
        let raster = RasterRoom::start();
        let own = Arc::new(Pixmap::new(10, 10));
        store.note_window(&own);
        let released = Arc::new(Pixmap::new(10, 10));
        store.note_window(&released);
        drop(released);

        let room = |pinned| 2000 - pinned;
        store.note_refused(store.pinned_bytes() as u64, room);
        drop(own);
        assert_eq!(raster.least(), Some(room(store.pinned_bytes() as u64)));
    }

    /// Clear white and translucent paper need different filtering even with identical darkness.
    #[test]
    fn bilevel_classification_distinguishes_paper_from_clear_white() {
        // GUARDS: white pixels with partial source alpha incorrectly took binary stack filtering.
        for (gray, alpha, mask, opaque) in
            [(255u8, 96u8, true, false), (255, 255, true, true), (0, 255, true, true), (0, 0, true, true), (127, 255, false, false)]
        {
            let v = ((u16::from(gray) * u16::from(alpha) + 127) / 255) as u8;
            let pm = Pixmap::from_parts(vec![PremulRgba8 { r: v, g: v, b: v, a: alpha }], 1, 1);
            assert_eq!(bilevel(&pm, false), mask, "mask {gray} at alpha {alpha}");
            assert_eq!(bilevel(&pm, true), opaque, "paper {gray} at alpha {alpha}");
        }
    }

    /// Each image of a stack drawn from its [`stacked`] level over the ones below it paints each
    /// pixel of the level as the images' own pixels composited one by one and averaged do, at odd
    /// sizes and with coverages that overlap.
    #[test]
    fn stacked_levels_composite_as_their_pixels_do() {
        let (w, h) = (7u16, 5u16);
        let mut seed = 12345u32;
        let mut gray = || {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
            let v = (seed >> 16) as u8;
            // Half the pixels black or white, the rest gray.
            let v = match v % 4 {
                0 => 0,
                1 => 255,
                _ => v,
            };
            PremulRgba8 { r: v, g: v, b: v, a: 255 }
        };
        let images: Vec<Arc<Pixmap>> = (0..3).map(|_| Arc::new(Pixmap::from_parts((0..w * h).map(|_| gray()).collect(), w, h))).collect();
        let colors = [[255u8, 0, 0], [0, 0, 255], [0, 160, 0]];
        let below = [40.0f64, 200.0, 120.0];
        for level in 1..=3u8 {
            let side = 1usize << level;
            let (ow, oh) = (usize::from(w).div_ceil(side), usize::from(h).div_ceil(side));
            let levels =
                stacked(&images, &colors.map(|rgb| Tint { rgb, conversion: None, direct: false, paper: None, plates: None }), level).unwrap();
            for (oy, ox) in (0..oh).flat_map(|y| (0..ow).map(move |x| (y, x))) {
                // The pixels composited one by one, then averaged.
                let mut want = [0.0f64; 3];
                let mut n = 0.0;
                for y in oy * side..((oy + 1) * side).min(usize::from(h)) {
                    for x in ox * side..((ox + 1) * side).min(usize::from(w)) {
                        let mut out = below;
                        for (im, col) in images.iter().zip(colors) {
                            let c = f64::from(coverage(im.data()[y * usize::from(w) + x])) / 255.0;
                            for k in 0..3 {
                                out[k] = c * f64::from(col[k]) + (1.0 - c) * out[k];
                            }
                        }
                        for k in 0..3 {
                            want[k] += out[k];
                        }
                        n += 1.0;
                    }
                }
                // The level's pixels composited in order.
                let mut got = below;
                for l in &levels {
                    let p = l.data()[oy * ow + ox];
                    let a = f64::from(p.a) / 255.0;
                    for (k, v) in [p.r, p.g, p.b].into_iter().enumerate() {
                        got[k] = f64::from(v) + (1.0 - a) * got[k];
                    }
                }
                for k in 0..3 {
                    assert!((got[k] - want[k] / n).abs() <= 3.0, "level {level} ({ox}, {oy}) channel {k}: {got:?} vs {:?}", want.map(|v| v / n));
                }
            }
        }
    }

    /// Made at a coarse level, a stack keeps no more scratch than at a fine one: none of it grows
    /// with how many source rows a pixel of the level spans.
    #[test]
    fn stacked_scratch_does_not_grow_with_the_level() {
        let (w, h) = (64u16, 4096u16);
        let images: Vec<Arc<Pixmap>> = (0..3)
            .map(|i| {
                Arc::new(Pixmap::from_parts(
                    (0..u32::from(w) * u32::from(h))
                        .map(|p| {
                            let v = if (p + i) % 3 == 0 { 0 } else { 255 };
                            PremulRgba8 { r: v, g: v, b: v, a: 255 }
                        })
                        .collect(),
                    w,
                    h,
                ))
            })
            .collect();
        let colors = [[255u8, 0, 0], [0, 0, 255], [0, 160, 0]];
        let scratch = |level: u8| {
            stacked(&images, &colors.map(|rgb| Tint { rgb, conversion: None, direct: false, paper: None, plates: None }), level).unwrap();
            STACKED_SCRATCH.with(std::cell::Cell::get)
        };
        let (fine, coarse) = (scratch(1), scratch(12));
        assert!(coarse <= fine, "level 12 keeps {coarse} numbers, level 1 keeps {fine}");
    }

    #[test]
    fn mip_level_follows_the_largest_stretch() {
        use craft_geom::Affine;
        assert_eq!(mip_level(Affine::scale(1.0), 1000, 1000), 0);
        assert_eq!(mip_level(Affine::scale(0.6), 1000, 1000), 0);
        assert_eq!(mip_level(Affine::scale(0.5), 1000, 1000), 1);
        assert_eq!(mip_level(Affine::scale(0.2), 1000, 1000), 2);
        assert_eq!(mip_level(Affine::scale_non_uniform(0.1, 0.9), 1000, 1000), 0, "never blurrier than one axis needs");
        assert_eq!(mip_level(Affine::scale(0.001), 8, 8), 3, "down to one pixel at most");
    }
}
